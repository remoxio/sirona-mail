// A message as a page to print: by Chromium in the app, or by the browser.
use crate::mime::html_of_text;
use crate::respond::shown;
use crate::{MessageBody, MessageSummary};
use chrono::{DateTime, Local};

// With a nonce for the browser: the message's own scripts and remote pictures stay off there, only ours runs,
// which prints. The app's page has its own policy.
pub fn page(message: &MessageSummary, body: &MessageBody, nonce: Option<u64>) -> String {
    let people = |list: &[crate::Mailbox]| html_of_text(&list.iter().map(shown).collect::<Vec<_>>().join(", "));
    let date = DateTime::from_timestamp(message.date, 0)
        .map(|date| crate::dates::at(date.with_timezone(&Local).naive_local(), &crate::t!("print.date")))
        .unwrap_or_default();
    let rows = [
        (crate::t!("print.from"), people(&body.headers.from)),
        (crate::t!("print.to"), people(body.headers.written().0)),
        (crate::t!("print.cc"), people(body.headers.written().1)),
        (crate::t!("print.date_label"), html_of_text(&date)),
    ];
    let rows: String = rows
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(label, value)| format!("<tr><th>{}</th><td>{value}</td></tr>", html_of_text(label)))
        .collect();
    let content = match &body.html {
        Some(html) => without_meta(html),
        None => format!("<div style=\"white-space: pre-wrap\">{}</div>", html_of_text(&body.text)),
    };
    let policy = nonce.map(|nonce| {
        format!("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; script-src 'nonce-{nonce:x}'; base-uri 'none'; form-action 'none'\">")
    });
    let script = nonce.map(|nonce| format!("<script nonce=\"{nonce:x}\">window.print()</script>"));
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">{policy}\
<title>{subject}</title><style>body {{ font-family: sans-serif; }} .head th {{ text-align: left; padding-right: 1em; color: #555; }} \
.head {{ margin-bottom: 1em; border-bottom: 1px solid #ccc; padding-bottom: .5em; }}</style></head><body>\
<h2>{subject}</h2><table class=\"head\">{rows}</table>{content}{script}</body></html>",
        policy = policy.unwrap_or_default(),
        script = script.unwrap_or_default(),
        subject = html_of_text(&message.subject),
    )
}

// A meta refresh would leave the page, which the policy does not stop.
fn without_meta(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut kept = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find("<meta") {
        kept.push_str(&html[at..at + found]);
        kept.push_str("<x-meta");
        at += found + "<meta".len();
    }
    kept.push_str(&html[at..]);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mailbox;

    #[test]
    fn shuts_out_the_message_and_prints_it() {
        let message = MessageSummary { subject: "Plans <draft>".into(), ..MessageSummary::default() };
        let mut body = MessageBody::plain("a < b");
        body.headers.from = vec![Mailbox { name: "Ada".into(), address: "ada@x.com".into() }];
        let page = page(&message, &body, Some(255));
        assert!(page.find("Content-Security-Policy").unwrap() < page.find("Plans &lt;draft&gt;").unwrap(), "{page}");
        assert!(page.contains("script-src 'nonce-ff'") && page.contains("<script nonce=\"ff\">"), "{page}");
        assert!(page.contains("a &lt; b") && page.contains("Ada &lt;ada@x.com&gt;"), "{page}");
        assert!(!page.contains("<th>Cc</th>"), "{page}");
        body.html = Some("<META http-equiv=refresh content=\"0;url=https://x.com\"><p>hi</p>".into());
        let page = super::page(&message, &body, None);
        assert!(page.contains("<x-meta http-equiv=refresh") && !page.contains("<META"), "{page}");
        assert!(!page.contains("<script") && !page.contains("Content-Security-Policy"), "{page}");
    }
}
