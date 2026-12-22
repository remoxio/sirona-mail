// Reading whole messages and their headers, for backends that get raw MIME.
use mail_parser::{MessageParser, MimeHeaders, PartType};

use crate::{Headers, Mailbox, MessageBody, Result};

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
pub fn read(raw: &[u8]) -> Result<MessageBody> {
    let message = MessageParser::default().parse(raw).ok_or_else(|| crate::other("the message could not be read"))?;
    let html = message.html_part(0).and_then(|part| match &part.body {
        PartType::Html(html) => Some(html.to_string()),
        _ => None,
    });
    let text = message.body_text(0).map(|text| text.into_owned()).unwrap_or_default();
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
pub fn headers(message: &mail_parser::Message) -> Headers {
    let references = message.references().as_text_list().unwrap_or_default();
    Headers {
        from: mailboxes(message.from()),
        reply_to: mailboxes(message.reply_to()),
        to: mailboxes(message.to()),
        cc: mailboxes(message.cc()),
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
