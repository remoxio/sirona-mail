// Reading whole messages and their headers, for backends that get raw MIME.
use base64::Engine as _;
use mail_parser::{MessageParser, MimeHeaders, PartType};

use crate::{Attachment, Headers, Mailbox, MessageBody, MessageSummary, Result};

fn calendar_mime(subtype: &str) -> bool {
    subtype.eq_ignore_ascii_case("calendar")
}

// The conversation's first message id; a reply without one goes by its subject.
pub fn thread(header: &mail_parser::Message) -> String {
    let first = |value: &mail_parser::HeaderValue| {
        value
            .as_text_list()
            .and_then(|list| list.first())
            .map(|id| id.to_string())
            .or(value.as_text().map(str::to_string))
    };
    let subject = header.subject().unwrap_or_default();
    let replied = first(header.references()).or_else(|| first(header.in_reply_to()));
    match replied {
        Some(id) => id,
        None if crate::topic(subject) != subject.trim() => {
            format!("subject:{}", crate::topic(subject).to_lowercase())
        }
        None => header.message_id().unwrap_or_default().to_string(),
    }
}
// An invitation's iCalendar text in a whole message.
pub fn calendar_text(message: &mail_parser::Message) -> Option<String> {
    message.parts.iter().find_map(|part| {
        let kind = part.content_type()?;
        let calendar = kind.ctype().eq_ignore_ascii_case("text") && kind.subtype().is_some_and(calendar_mime);
        calendar.then(|| String::from_utf8_lossy(part.contents()).into_owned())
    })
}
// The plain part, or the HTML one as text where there is none.
fn text_of(message: &mail_parser::Message) -> String {
    match message.text_part(0).map(|part| &part.body) {
        Some(PartType::Text(text)) => text.to_string(),
        Some(PartType::Html(html)) => text_of_html(html),
        _ => message.body_text(0).map(|text| text.into_owned()).unwrap_or_default(),
    }
}

pub fn read(raw: &[u8]) -> Result<MessageBody> {
    let message = MessageParser::default().parse(raw).ok_or_else(|| crate::other("the message could not be read"))?;
    let html = message.html_part(0).and_then(|part| match &part.body {
        PartType::Html(html) => Some(html.to_string()),
        _ => None,
    });
    let text = text_of(&message);
    let invitation = calendar_text(&message);
    Ok(MessageBody { text, html, attachments: Vec::new(), headers: headers(&message), invitation })
}
pub fn mailboxes(list: Option<&mail_parser::Address>) -> Vec<Mailbox> {
    let entries = list.into_iter().flat_map(|list| list.iter());
    entries
        .filter_map(|entry| {
            Some(Mailbox { name: entry.name().unwrap_or_default().to_string(), address: entry.address()?.to_string() })
        })
        .collect()
}

// The people in one header's raw value.
pub fn people(value: &str) -> Vec<Mailbox> {
    let raw = format!("To: {}\r\n\r\n", value.replace(['\r', '\n'], " "));
    MessageParser::default().parse(raw.as_bytes()).map(|message| mailboxes(message.to())).unwrap_or_default()
}

pub fn headers(message: &mail_parser::Message) -> Headers {
    let references = message.references().as_text_list().unwrap_or_default();
    Headers {
        from: mailboxes(message.from()),
        reply_to: mailboxes(message.reply_to()),
        to: mailboxes(message.to()),
        cc: mailboxes(message.cc()),
        written_to: Vec::new(),
        written_cc: Vec::new(),
        message_id: message.message_id().unwrap_or_default().to_string(),
        references: references.iter().map(|id| id.to_string()).collect(),
        unsubscribe: message.header_raw("List-Unsubscribe").unwrap_or_default().trim().to_string(),
        receipt_to: mailboxes(message.header("Disposition-Notification-To").and_then(|value| value.as_address()))
            .first()
            .map(|mailbox| mailbox.address.clone())
            .unwrap_or_default(),
        one_click: message
            .header_raw("List-Unsubscribe-Post")
            .is_some_and(|post| post.trim().eq_ignore_ascii_case("List-Unsubscribe=One-Click")),
    }
}

// A whole message's list row; `date` stands in when it has no Date header.
pub fn summary(id: &str, raw: &[u8], date: i64) -> Option<MessageSummary> {
    let message = MessageParser::default().parse(raw)?;
    let from = message.from().and_then(|address| address.first());
    let preview = text_of(&message);
    Some(MessageSummary {
        id: id.to_string(),
        from: from.and_then(|from| from.name().or(from.address())).unwrap_or_default().to_string(),
        from_address: from.and_then(|from| from.address()).unwrap_or_default().to_lowercase(),
        subject: message.subject().unwrap_or_default().to_string(),
        date: message.date().map_or(date, |date| date.to_timestamp()),
        preview: preview.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect(),
        attachments: message.attachment_count() > 0,
        to: [message.to(), message.cc()]
            .into_iter()
            .flatten()
            .flat_map(|list| list.iter())
            .filter_map(|address| address.address())
            .map(str::to_lowercase)
            .collect(),
        thread: thread(&message),
        ..MessageSummary::default()
    })
}

fn mime_of(part: &mail_parser::MessagePart) -> String {
    part.content_type()
        .map(|kind| format!("{}/{}", kind.ctype(), kind.subtype().unwrap_or("octet-stream")))
        .unwrap_or_else(|| "application/octet-stream".into())
}

// Its body with the pictures it shows put in, and the other attachments listed, each by its place among all.
pub fn read_whole(raw: &[u8]) -> Result<MessageBody> {
    let mut body = read(raw)?;
    let message = MessageParser::default().parse(raw).ok_or_else(|| crate::other("the message could not be read"))?;
    let mut shown = Vec::new();
    if let Some(page) = body.html.as_mut().filter(|page| page.contains("cid:")) {
        let named =
            |(at, part)| Some((at, part, format!("cid:{}", MimeHeaders::content_id(part)?.trim_matches(['<', '>']))));
        let mut pictures: Vec<(usize, &mail_parser::MessagePart, String)> =
            message.attachments().enumerate().filter_map(named).collect();
        // Longest first: "cid:a" is also how "cid:a1" starts.
        pictures.sort_by_key(|(_, _, cid)| std::cmp::Reverse(cid.len()));
        for (at, part, cid) in pictures.into_iter().filter(|(_, _, cid)| cid.len() > 4) {
            if page.contains(&cid) {
                let data = base64::engine::general_purpose::STANDARD.encode(part.contents());
                *page = page.replace(&cid, &format!("data:{};base64,{data}", mime_of(part)));
                shown.push(at);
            }
        }
    }
    body.attachments = message
        .attachments()
        .enumerate()
        .filter(|(at, _)| !shown.contains(at))
        .map(|(at, part)| Attachment {
            id: at.to_string(),
            name: part.attachment_name().unwrap_or("attachment").to_string(),
            mime: mime_of(part),
            size: part.contents().len() as u64,
        })
        .collect();
    Ok(body)
}

pub fn attachment(raw: &[u8], id: &str) -> Option<Vec<u8>> {
    let message = MessageParser::default().parse(raw)?;
    Some(message.attachment(id.parse().ok()?)?.contents().to_vec())
}

pub fn text_of_html(html: &str) -> String {
    mail_parser::decoders::html::html_to_text(&inline_spaces(html)).trim().to_string()
}

// mail-parser drops the space after a closing tag ("<b>Bold</b> and" reads "Boldand"); kept as an entity.
fn inline_spaces(html: &str) -> String {
    const INLINE: [&str; 12] = ["b", "i", "u", "s", "a", "em", "strong", "span", "font", "code", "small", "strike"];
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("</") {
        let (before, tag) = rest.split_at(at);
        out.push_str(before);
        let Some(end) = tag.find('>') else { break };
        let name = tag[2..end].trim().to_ascii_lowercase();
        out.push_str(&tag[..=end]);
        rest = &tag[end + 1..];
        if INLINE.contains(&name.as_str()) && rest.starts_with([' ', '\t', '\n', '\r']) {
            out.push_str("&#32;");
            rest = rest.trim_start();
        }
    }
    out.push_str(rest);
    out
}

pub fn html_of_text(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    escaped.lines().collect::<Vec<_>>().join("<br>")
}

// A plain mail as a page in the app's font and colours.
pub fn page_of_text(text: &str, font: &str, color: &str, background: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<html style=\"background:{background}\"><body style=\"margin:12px 24px;color:{color};font:14px/20px '{font}',sans-serif;white-space:pre-wrap;overflow-wrap:anywhere\">{text}</body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_html_only_part_as_text_with_its_spaces() {
        let raw = b"Content-Type: text/html; charset=utf-8\r\n\r\n<p><b>Bold</b> and <i>italic</i></p>";
        assert_eq!(read(raw).unwrap().text, "Bold and italic");
    }

    #[test]
    fn keeps_the_space_after_formatting() {
        assert_eq!(text_of_html("<p><b>Bold</b> and <i>italic</i> text</p>"), "Bold and italic text");
        assert_eq!(text_of_html("<p>One</p><p>Two&nbsp;&amp; three</p>"), "One\nTwo\u{a0}& three");
    }

    #[test]
    fn text_and_html_round_trip() {
        let html = html_of_text("Away <until> Monday\nBack & well");
        assert_eq!(html, "Away &lt;until&gt; Monday<br>Back &amp; well");
        assert_eq!(text_of_html(&html), "Away <until> Monday\nBack & well");
    }

    const MAIL: &[u8] = b"From: Ada Weber <Ada@Example.com>\r\nTo: me@example.com\r\nSubject: Plan\r\nDate: Tue, 22 Dec 2026 10:00:00 +0000\r\nMessage-ID: <m1@example.com>\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nHi,\r\nthe plan.\r\n--b\r\nContent-Type: application/pdf; name=plan.pdf\r\nContent-Disposition: attachment; filename=plan.pdf\r\n\r\n%PDF\r\n--b--\r\n";

    #[test]
    fn reads_a_whole_message() {
        let row = summary("7", MAIL, 0).unwrap();
        assert_eq!(
            (row.from.as_str(), row.from_address.as_str(), row.subject.as_str()),
            ("Ada Weber", "ada@example.com", "Plan")
        );
        assert_eq!(
            (row.preview.as_str(), row.attachments, row.thread.as_str()),
            ("Hi, the plan.", true, "m1@example.com")
        );
        let body = read_whole(MAIL).unwrap();
        assert_eq!(
            (body.attachments[0].name.as_str(), body.attachments[0].mime.as_str()),
            ("plan.pdf", "application/pdf")
        );
        assert_eq!(attachment(MAIL, "0").as_deref(), Some(&b"%PDF"[..]));
    }

    #[test]
    fn puts_the_pictures_a_mail_shows_into_it() {
        let part =
            |id: &str, data: &str| format!("--b\r\nContent-Type: image/png\r\nContent-ID: <{id}>\r\n\r\n{data}\r\n");
        let raw = format!(
            "Content-Type: multipart/related; boundary=b\r\n\r\n--b\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:p1\"><img src=\"cid:p10\">\r\n{}{}{}--b--\r\n",
            part("p1", "one"),
            part("p10", "ten"),
            part("other", "x")
        );
        let body = read_whole(raw.as_bytes()).unwrap();
        let html = body.html.unwrap();
        assert!(
            html.contains("data:image/png;base64,b25l\"") && html.contains("data:image/png;base64,dGVu\""),
            "{html}"
        );
        assert_eq!((body.attachments.len(), body.attachments[0].id.as_str()), (1, "2"));
    }
}
