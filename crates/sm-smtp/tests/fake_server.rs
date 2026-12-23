use std::sync::{Arc, Mutex};

use mail_parser::{MessageParser, MimeHeaders};
use sm_core::{Error, Mailbox, NewAttachment, Original, Outgoing, Respond};
use sm_smtp::{Security, SmtpSettings};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Default)]
struct Received {
    recipients: Vec<String>,
    data: String,
}

async fn serve(stream: TcpStream, received: Arc<Mutex<Received>>) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer.write_all(b"220 fake ESMTP\r\n").await.unwrap();
    while let Ok(Some(line)) = lines.next_line().await {
        let reply = match line.as_str() {
            ehlo if ehlo.starts_with("EHLO") => "250-fake\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n".to_string(),
            // "\0ada@example.com\0pass"
            "AUTH PLAIN AGFkYUBleGFtcGxlLmNvbQBwYXNz" => "235 2.7.0 accepted\r\n".into(),
            auth if auth.starts_with("AUTH") => "535 5.7.8 wrong password\r\n".into(),
            mail if mail.starts_with("MAIL FROM:<ada@example.com>") => "250 ok\r\n".into(),
            rcpt if rcpt.starts_with("RCPT TO:") => {
                received.lock().unwrap().recipients.push(rcpt.trim_start_matches("RCPT TO:").to_string());
                "250 ok\r\n".into()
            }
            "DATA" => {
                writer.write_all(b"354 go on\r\n").await.unwrap();
                while let Ok(Some(line)) = lines.next_line().await {
                    if line == "." {
                        break;
                    }
                    // Dot-stuffing.
                    let line = line.strip_prefix('.').unwrap_or(&line);
                    received.lock().unwrap().data += &format!("{line}\r\n");
                }
                "250 queued\r\n".into()
            }
            "QUIT" => {
                writer.write_all(b"221 bye\r\n").await.unwrap();
                return;
            }
            _ => "500 unexpected\r\n".into(),
        };
        writer.write_all(reply.as_bytes()).await.unwrap();
    }
}

fn mailbox(name: &str, address: &str) -> Mailbox {
    Mailbox { name: name.into(), address: address.into() }
}

#[tokio::test]
async fn sends_to_every_recipient_but_shows_none_of_bcc() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = Arc::new(Mutex::new(Received::default()));
    let server = received.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(stream, server.clone()));
        }
    });
    let message = Outgoing {
        from: mailbox("Ada Weber", "ada@example.com"),
        to: vec![mailbox("Bob", "bob@example.org")],
        cc: vec![mailbox("", "cy@example.org")],
        bcc: vec![mailbox("Dee", "dee@example.org")],
        subject: "Árlista for Lisbon".into(),
        text: "Hi Bob,\n\nthe prices are attached.\n.\nAda".into(),
        html: Some(
            "<html><body><div>Hi <b>Bob</b>,<img src=\"cid:logo.png\" alt=\"logo.png\"></div></body></html>".into(),
        ),
        files: Vec::new(),
        calendar: None,
        draft: None,
        receipt: true,
        original: Some(Original {
            respond: Respond::Reply,
            folder: "INBOX".into(),
            id: "7".into(),
            message_id: "asked@example.org".into(),
            references: vec!["first@example.org".into()],
            attachments: Vec::new(),
        }),
    };
    let pdf = NewAttachment { name: "árlista.pdf".into(), mime: "application/pdf".into(), data: b"%PDF-1.4".to_vec() };
    let logo = NewAttachment { name: "logo.png".into(), mime: "image/png".into(), data: b"\x89PNG".to_vec() };
    let (mime, id) = sm_smtp::compose(&message, &[pdf, logo]);
    assert!(id.starts_with('<') && id.ends_with("@example.com>"), "{id}");
    let text = String::from_utf8_lossy(&mime);
    assert!(text.contains("In-Reply-To: <asked@example.org>"), "{text}");
    assert!(text.contains("References: <first@example.org> <asked@example.org>"), "{text}");
    assert!(text.contains("Content-ID: <logo.png>") && text.contains("Content-Disposition: inline"), "{text}");
    assert!(text.contains("Disposition-Notification-To: \"Ada Weber\" <ada@example.com>"), "{text}");
    let settings = SmtpSettings { host: "127.0.0.1".into(), port, security: Security::None, username: None };

    let refused = sm_smtp::send(&settings, "ada@example.com", "wrong", false, &message, &mime).await;
    assert!(matches!(refused, Err(Error::Auth(Some(_)))), "{refused:?}");
    sm_smtp::send(&settings, "ada@example.com", "pass", false, &message, &mime).await.unwrap();

    let received = received.lock().unwrap();
    assert_eq!(received.recipients, ["<bob@example.org>", "<cy@example.org>", "<dee@example.org>"]);
    let parsed = MessageParser::new().parse(received.data.as_bytes()).unwrap();
    assert_eq!(parsed.subject(), Some("Árlista for Lisbon"));
    assert_eq!(parsed.message_id(), id.trim_matches(['<', '>']).into());
    assert_eq!(parsed.to().and_then(|to| to.first()).and_then(|to| to.address()), Some("bob@example.org"));
    assert_eq!(parsed.cc().and_then(|cc| cc.first()).and_then(|cc| cc.address()), Some("cy@example.org"));
    assert!(parsed.bcc().is_none() && !received.data.contains("dee@"));
    assert_eq!(parsed.body_text(0).map(|text| text.replace("\r\n", "\n")), Some(message.text.clone()));
    assert!(parsed.body_html(0).is_some_and(|html| html.contains("<b>Bob</b>")));
    let attachment = parsed.attachment(0).unwrap();
    assert_eq!((attachment.attachment_name(), attachment.contents()), (Some("árlista.pdf"), &b"%PDF-1.4"[..]));
}

#[test]
fn knows_gmail_and_icloud() {
    let gmail = sm_smtp::known("imap.gmail.com", "ada@gmail.com").unwrap();
    assert_eq!(
        (gmail.host.as_str(), gmail.port, gmail.security, gmail.username),
        ("smtp.gmail.com", 465, Security::Tls, None)
    );
    let icloud = sm_smtp::known("imap.mail.me.com", "ada@icloud.com").unwrap();
    assert_eq!(
        (icloud.port, icloud.security, icloud.username.as_deref()),
        (587, Security::Starttls, Some("ada@icloud.com"))
    );
    assert_eq!(sm_smtp::known("mail.example.com", "ada@example.com"), None);
}
