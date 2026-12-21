// mailto: links (RFC 6068), from the command line or handed over by a later launch.
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui_kit::*;
use sm_core::Mailbox;

use crate::MailWindow;
use crate::respond::Draft;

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

pub fn draft(link: &str) -> Option<Draft> {
    let rest = link.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("mailto:")).map(|_| &link[7..])?;
    let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut draft = Draft {
        to: people(to),
        cc: Vec::new(),
        subject: String::new(),
        text: String::new(),
        quote: String::new(),
        original: None,
        came_to: None,
        draft: None,
    };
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

// Polls what later launches hand over.
pub fn listen(asked: Receiver<String>, window: AnyWindowHandle, mail: WeakEntity<MailWindow>, cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            while let Ok(link) = asked.try_recv() {
                let opened = window.update(cx, |_, window, cx| {
                    window.activate_window();
                    mail.update(cx, |mail, cx| mail.open_link(&link, window, cx))
                });
                if !matches!(opened, Ok(Ok(()))) {
                    return;
                }
            }
        }
    })
    .detach();
}

impl MailWindow {
    pub fn open_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = draft(link) {
            self.compose(Some(draft), window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::draft;

    #[test]
    fn reads_a_mailto_link() {
        let link = "MAILTO:ada@example.com,bob%40example.com?cc=cy@example.com&subject=Hello%20%C3%A1&body=Line%0D%0Atwo&bcc=x@y";
        let written = draft(link).unwrap();
        let to: Vec<&str> = written.to.iter().map(|m| m.address.as_str()).collect();
        assert_eq!(to, ["ada@example.com", "bob@example.com"]);
        assert_eq!(written.cc[0].address, "cy@example.com");
        assert_eq!((written.subject.as_str(), written.text.as_str()), ("Hello á", "Line\ntwo\n"));
        assert!(draft("https://example.com").is_none());
        assert!(draft("mailto:").unwrap().to.is_empty());
    }
}
