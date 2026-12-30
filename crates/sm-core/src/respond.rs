use crate::{Mailbox, MessageBody, MessageSummary, Original, Respond};
use chrono::{DateTime, Local, TimeZone};
use mail_parser::decoders::html::html_to_text;

// "Name <address>", or the address alone.
pub fn shown(mailbox: &Mailbox) -> String {
    match mailbox.name.is_empty() {
        true => mailbox.address.clone(),
        false => format!("{} <{}>", mailbox.name, mailbox.address),
    }
}

#[derive(Default)]
pub struct Draft {
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub subject: String,
    // Written above the signature; the quote goes below it.
    pub text: String,
    pub quote: String,
    pub original: Option<Original>,
    // The own address it came to, to answer from.
    pub came_to: Option<String>,
    // A saved draft taken up again: its id in Drafts.
    pub draft: Option<String>,
    // A message taken back: what the fields above cannot hold, and its signature is in the text.
    pub bcc: Vec<Mailbox>,
    pub files: Vec<std::path::PathBuf>,
    pub receipt: bool,
    pub signed: bool,
    // The formatting of `text`.
    pub rich: crate::rich::Rich,
    // Its own font; new messages take the last one picked.
    pub font: Option<crate::rich::Font>,
    // An HTML original kept as it looked, below the text: its quote as HTML and as plain text, its sender.
    pub quoted: Option<MessageBody>,
}

// Where the kept original starts in a message written here.
const QUOTE_MARK: &str = "<div id=\"sirona-quote\">";

// Each `<tag>…</tag>` taken out.
fn without(html: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let (mut kept, mut rest) = (String::new(), html);
    while let Some(start) = rest.to_ascii_lowercase().find(&open) {
        kept.push_str(&rest[..start]);
        let end = rest.to_ascii_lowercase()[start..].find(&close).map_or(rest.len(), |end| start + end + close.len());
        rest = &rest[end..];
    }
    kept + rest
}

// Text as read: styles, scripts and the head left out.
pub fn readable(html: &str) -> String {
    html_to_text(&without(&without(&without(html, "head"), "style"), "script"))
}

// What goes inside another message's body: the original's, with the styles of its head.
fn body_of(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<body").and_then(|at| lower[at..].find('>').map(|end| at + end + 1)).unwrap_or(0);
    let end = lower.rfind("</body").filter(|end| *end >= start).unwrap_or(html.len());
    let mut styles = String::new();
    let mut head = &html[..start];
    while let Some(at) = head.to_ascii_lowercase().find("<style") {
        let end = head.to_ascii_lowercase()[at..].find("</style>").map_or(head.len(), |end| at + end + 8);
        styles.push_str(&head[at..end]);
        head = &head[end..];
    }
    styles + &html[start..end]
}

// The original under its header lines; a reply's in a quote bar.
pub fn quote_html(header: &[String], original: &str, cite: bool) -> String {
    let header: Vec<String> = header.iter().map(|line| crate::rich::escape(line)).collect();
    let inner = body_of(original);
    let inner = match cite {
        true => format!(
            "<blockquote type=\"cite\" style=\"margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex\">{inner}</blockquote>"
        ),
        false => inner,
    };
    format!("{QUOTE_MARK}<br><div>{}</div><br>{inner}</div>", header.join("<br>"))
}

// The written message's HTML with the kept original at its end.
pub fn with_quote(own: &str, quote: &str) -> String {
    match own.rfind("</body>") {
        Some(end) => format!("{}{quote}{}", &own[..end], &own[end..]),
        None => format!("{own}{quote}"),
    }
}

// A message written here, split into what was written and the original it keeps.
pub fn split_quote(html: &str) -> (String, Option<String>) {
    let Some(at) = html.find(QUOTE_MARK) else { return (html.to_string(), None) };
    let end = html.rfind("</body>").filter(|end| *end > at).unwrap_or(html.len());
    (format!("{}{}", &html[..at], &html[end..]), Some(html[at..end].to_string()))
}

// Each address once, none in `skip`, which grows with them.
fn unique(list: impl IntoIterator<Item = Mailbox>, skip: &mut Vec<String>) -> Vec<Mailbox> {
    let mut kept = Vec::new();
    for mailbox in list {
        let key = mailbox.address.to_lowercase();
        if !skip.contains(&key) {
            skip.push(key);
            kept.push(mailbox);
        }
    }
    kept
}

fn prefixed(prefix: &str, known: &[&str], subject: &str) -> String {
    let (subject, lower) = (subject.trim(), subject.trim().to_lowercase());
    match known.iter().any(|known| lower.starts_with(known)) {
        true => subject.to_string(),
        false => format!("{prefix} {subject}"),
    }
}

fn quoted(text: &str) -> String {
    let line = |line: &str| match line.starts_with('>') || line.is_empty() {
        true => format!(">{line}"),
        false => format!("> {line}"),
    };
    text.trim_end().lines().map(line).collect::<Vec<_>>().join("\n")
}

// `own` holds the account's addresses, left out of a reply to all.
pub fn draft(respond: Respond, folder: &str, message: &MessageSummary, body: &MessageBody, own: &[String]) -> Draft {
    let headers = &body.headers;
    let mine = |mailbox: &Mailbox| own.iter().any(|own| own.eq_ignore_ascii_case(&mailbox.address));
    let sender = if headers.reply_to.is_empty() { &headers.from } else { &headers.reply_to };
    // A reply to one's own message goes to its recipients.
    let first = match !headers.from.is_empty() && headers.from.iter().all(mine) {
        true => headers.to.clone(),
        false => sender.clone(),
    };
    let (to, cc) = match respond {
        Respond::Reply => (first, Vec::new()),
        Respond::ReplyAll => {
            let mut skip: Vec<String> = own.iter().map(|own| own.to_lowercase()).collect();
            let to = unique(first.iter().cloned().chain(headers.to.clone()), &mut skip);
            let cc = unique(headers.cc.clone(), &mut skip);
            (if to.is_empty() { first } else { to }, cc)
        }
        Respond::Forward => (Vec::new(), Vec::new()),
    };
    let came_to =
        headers.to.iter().chain(&headers.cc).find(|mailbox| mine(mailbox)).map(|mailbox| mailbox.address.clone());
    let text = body.html.as_deref().map_or_else(|| body.text.clone(), readable);
    let from = headers.from.first().map_or_else(|| message.from.clone(), shown);
    let date = DateTime::from_timestamp(message.date, 0)
        .map(|date| date.with_timezone(&Local).format("%a %Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let (subject, quote, header) = match respond {
        Respond::Forward => {
            let list = |list: &[Mailbox]| list.iter().map(shown).collect::<Vec<_>>().join(", ");
            let mut lines = vec![
                "---------- Forwarded message ----------".to_string(),
                format!("From: {from}"),
                format!("Date: {date}"),
                format!("Subject: {}", message.subject),
            ];
            if !headers.to.is_empty() {
                lines.push(format!("To: {}", list(&headers.to)));
            }
            if !headers.cc.is_empty() {
                lines.push(format!("Cc: {}", list(&headers.cc)));
            }
            let quote = format!("\n\n{}\n\n{}", lines.join("\n"), text.trim_end());
            (prefixed("Fwd:", &["fwd:", "fw:"], &message.subject), quote, lines)
        }
        _ => {
            let date = DateTime::from_timestamp(message.date, 0)
                .map(|date| {
                    crate::dates::at(date.with_timezone(&Local).naive_local(), &crate::t!("respond.quote.date"))
                })
                .unwrap_or_default();
            let header = crate::t!("respond.quote.header", date = date, from = from);
            (prefixed("Re:", &["re:"], &message.subject), format!("\n\n{header}\n{}", quoted(&text)), vec![header])
        }
    };
    let original = Original {
        respond,
        folder: folder.to_string(),
        id: message.id.clone(),
        message_id: headers.message_id.clone(),
        references: headers.references.clone(),
        attachments: if respond == Respond::Forward { body.attachments.clone() } else { Vec::new() },
    };
    // An HTML original is kept as it looked; the plain text quote goes with it for the text part.
    let quoted = body.html.as_deref().map(|html| MessageBody {
        html: Some(quote_html(&header, html, respond != Respond::Forward)),
        text: quote.clone(),
        headers: headers.clone(),
        ..MessageBody::default()
    });
    let quote = if quoted.is_some() { String::new() } else { quote };
    Draft { to, cc, subject, quote, quoted, original: Some(original), came_to, ..Draft::default() }
}

// "%C3%A1" → "á"; a malformed escape stays as written.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn people(list: &str) -> Vec<Mailbox> {
    let list = decoded(list);
    let found = list.split(',').map(str::trim).filter(|address| !address.is_empty());
    found.map(|address| Mailbox { name: String::new(), address: address.to_string() }).collect()
}

// A mailto: link (RFC 6068) as a new mail.
pub fn mailto(link: &str) -> Option<Draft> {
    let rest = link.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("mailto:")).map(|_| &link[7..])?;
    let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut draft = Draft { to: people(to), ..Draft::default() };
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        match name.to_ascii_lowercase().as_str() {
            "to" => draft.to.extend(people(value)),
            "cc" => draft.cc.extend(people(value)),
            "subject" => draft.subject = decoded(value),
            "body" => draft.text = decoded(value).replace("\r\n", "\n") + "\n",
            // Bcc and other headers are left out: a link should not send copies unseen.
            _ => {}
        }
    }
    Some(draft)
}

// shortcut: a plain-text receipt, not RFC 8098's multipart/report; most apps read either.
pub fn receipt(message: &MessageSummary, to: &str, me: Mailbox, now: DateTime<Local>) -> crate::Outgoing {
    let sent = Local.timestamp_opt(message.date, 0).single().map(|at| at.format("%Y-%m-%d %H:%M").to_string());
    let text = format!(
        "Your message\n\n  To: {}\n  Subject: {}\n  Sent: {}\n\nwas read on {}.\n",
        me.address,
        message.subject,
        sent.unwrap_or_default(),
        now.format("%Y-%m-%d %H:%M")
    );
    crate::Outgoing {
        to: vec![Mailbox { name: String::new(), address: to.to_string() }],
        subject: format!("Read: {}", message.subject),
        text,
        from: me,
        ..crate::Outgoing::default()
    }
}

#[cfg(test)]
mod tests {
    use crate::{Attachment, Headers, Mailbox, MessageBody, MessageSummary, Respond};

    use super::draft;
    use chrono::{Local, TimeZone};

    fn at(name: &str, address: &str) -> Mailbox {
        Mailbox { name: name.into(), address: address.into() }
    }

    fn sample(from: Mailbox) -> (MessageSummary, MessageBody) {
        let summary = MessageSummary {
            id: "7".into(),
            from: from.name.clone(),
            subject: "Plans".into(),
            date: 0,
            preview: String::new(),
            unread: false,
            flagged: false,
            ..MessageSummary::default()
        };
        let headers = Headers {
            from: vec![from],
            to: vec![at("Me", "me@example.com"), at("Bob", "bob@example.com")],
            cc: vec![at("", "cy@example.com"), at("Bob again", "BOB@example.com")],
            message_id: "m7@example.com".into(),
            references: vec!["m1@example.com".into()],
            ..Headers::default()
        };
        let pdf = Attachment { id: "2".into(), name: "plan.pdf".into(), mime: "application/pdf".into(), size: 9 };
        (
            summary,
            MessageBody {
                text: "Hi\n\n> old\nBye\n".into(),
                attachments: vec![pdf],
                headers,
                ..MessageBody::default()
            },
        )
    }

    #[test]
    fn replies_to_the_sender_and_to_all_but_the_account() {
        let own = ["Me@example.com".to_string()];
        let (message, body) = sample(at("Ada", "ada@example.com"));
        let reply = draft(Respond::Reply, "INBOX", &message, &body, &own);
        assert_eq!(reply.to, [at("Ada", "ada@example.com")]);
        assert!(reply.cc.is_empty());
        assert_eq!(reply.subject, "Re: Plans");
        assert!(reply.quote.ends_with("wrote:\n> Hi\n>\n>> old\n> Bye"), "{}", reply.quote);
        assert_eq!(
            (reply.original.as_ref().unwrap().message_id.as_str(), reply.original.as_ref().unwrap().attachments.len()),
            ("m7@example.com", 0)
        );

        let all = draft(Respond::ReplyAll, "INBOX", &message, &body, &own);
        assert_eq!(all.to, [at("Ada", "ada@example.com"), at("Bob", "bob@example.com")]);
        assert_eq!(all.cc, [at("", "cy@example.com")]);

        let mine = sample(at("Me", "me@example.com"));
        assert_eq!(draft(Respond::Reply, "INBOX", &mine.0, &mine.1, &own).to, mine.1.headers.to);

        let forward = draft(Respond::Forward, "INBOX", &message, &body, &own);
        assert!(forward.to.is_empty());
        assert_eq!(forward.subject, "Fwd: Plans");
        assert!(forward.quote.contains("From: Ada <ada@example.com>\n"), "{}", forward.quote);
        assert_eq!(forward.original.as_ref().unwrap().attachments, body.attachments);
        let again = MessageSummary { subject: "FW: Plans".into(), ..message };
        assert_eq!(draft(Respond::Forward, "INBOX", &again, &body, &own).subject, "FW: Plans");
    }

    #[test]
    fn keeps_an_html_original_and_splits_it_off_again() {
        let (message, mut body) = sample(at("Ada", "ada@example.com"));
        body.html = Some(
            "<html><head><style>p{color:red}</style></head><body><style>.pre{display:none}</style><p>Hi &amp; bye</p></body></html>"
                .into(),
        );
        let reply = draft(Respond::Reply, "INBOX", &message, &body, &[]);
        assert!(reply.quote.is_empty());
        let quoted = reply.quoted.unwrap();
        assert!(quoted.text.contains("> Hi & bye") && !quoted.text.contains("display"), "{}", quoted.text);
        let quote = quoted.html.unwrap();
        assert!(quote.contains("<style>p{color:red}</style>") && quote.contains("<blockquote"), "{quote}");
        assert!(!quote.contains("<html") && !quote.contains("</body>"), "{quote}");
        let sent = super::with_quote("<html><body><p>Thanks</p></body></html>", &quote);
        assert!(sent.ends_with("</div></body></html>"), "{sent}");
        assert_eq!(super::split_quote(&sent), ("<html><body><p>Thanks</p></body></html>".into(), Some(quote)));
        assert_eq!(super::split_quote("<p>x</p>"), ("<p>x</p>".into(), None));
    }

    #[test]
    fn reads_a_mailto_link() {
        let link = "MAILTO:ada@example.com,bob%40example.com?cc=cy@example.com&subject=Hello%20%C3%A1&body=Line%0D%0Atwo&bcc=x@y";
        let written = super::mailto(link).unwrap();
        let to: Vec<&str> = written.to.iter().map(|m| m.address.as_str()).collect();
        assert_eq!(to, ["ada@example.com", "bob@example.com"]);
        assert_eq!(written.cc[0].address, "cy@example.com");
        assert_eq!((written.subject.as_str(), written.text.as_str()), ("Hello á", "Line\ntwo\n"));
        assert!(super::mailto("https://example.com").is_none());
        assert!(super::mailto("mailto:").unwrap().to.is_empty());
    }

    #[test]
    fn writes_a_read_receipt() {
        let message = MessageSummary { subject: "Plan".into(), ..MessageSummary::default() };
        let me = Mailbox { name: "Me".into(), address: "me@example.com".into() };
        let now = Local.with_ymd_and_hms(2026, 12, 22, 9, 30, 0).unwrap();
        let receipt = super::receipt(&message, "ada@example.com", me, now);
        assert_eq!((receipt.subject.as_str(), receipt.to[0].address.as_str()), ("Read: Plan", "ada@example.com"));
        assert!(receipt.text.contains("was read on 2026-12-22 09:30"), "{}", receipt.text);
    }
}
