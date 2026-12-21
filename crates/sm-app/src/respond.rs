use chrono::{DateTime, Local};
use mail_parser::decoders::html::html_to_text;
use sm_core::{Mailbox, MessageBody, MessageSummary, Original, Respond};

use crate::composer::shown;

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
    let text = body.html.as_deref().map_or_else(|| body.text.clone(), html_to_text);
    let from = headers.from.first().map_or_else(|| message.from.clone(), shown);
    let date = DateTime::from_timestamp(message.date, 0)
        .map(|date| date.with_timezone(&Local).format("%a %Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let (subject, quote) = match respond {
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
            (prefixed("Fwd:", &["fwd:", "fw:"], &message.subject), quote)
        }
        _ => (prefixed("Re:", &["re:"], &message.subject), format!("\n\nOn {date}, {from} wrote:\n{}", quoted(&text))),
    };
    let original = Original {
        respond,
        folder: folder.to_string(),
        id: message.id.clone(),
        message_id: headers.message_id.clone(),
        references: headers.references.clone(),
        attachments: if respond == Respond::Forward { body.attachments.clone() } else { Vec::new() },
    };
    Draft { to, cc, subject, text: String::new(), quote, original: Some(original), came_to, draft: None }
}

#[cfg(test)]
mod tests {
    use sm_core::{Attachment, Headers, Mailbox, MessageBody, MessageSummary, Respond};

    use super::draft;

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
}
