use std::time::{SystemTime, UNIX_EPOCH};

use sm_core::{Error, FolderRole, MailBackend};
use sm_imap::{ImapBackend, ImapSettings};
use tokio::net::TcpStream;

fn settings() -> ImapSettings {
    let address = std::env::var("SIRONAMAIL_TEST_IMAP").unwrap_or_else(|_| "localhost:3143".into());
    let (host, port) = address.rsplit_once(':').expect("SIRONAMAIL_TEST_IMAP is host:port");
    ImapSettings {
        host: host.into(),
        port: port.parse().unwrap(),
        tls: false,
        username: "test".into(),
        oauth: false,
        root: None,
    }
}

async fn deliver(settings: &ImapSettings, subject: &str) {
    let tcp = TcpStream::connect((settings.host.as_str(), settings.port)).await.unwrap();
    let mut client = async_imap::Client::new(tcp);
    client.read_response().await.unwrap();
    let mut session = client.login("test", "pass").await.map_err(|(error, _)| error).unwrap();
    let message = format!(
        "From: Ada Weber <ada@example.com>\r\nTo: test@localhost\r\nSubject: {subject}\r\n\
         Date: Wed, 26 Nov 2026 10:24:00 +0100\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
         Hi, the draft is attached.\r\n"
    );
    session.append("INBOX", None, None, message).await.unwrap();
    session.logout().await.unwrap();
}

#[tokio::test]
#[ignore = "needs GreenMail: docker run --rm -p 3143:3143 -e GREENMAIL_OPTS='-Dgreenmail.setup.test.imap -Dgreenmail.hostname=0.0.0.0 -Dgreenmail.users=test:pass@localhost' greenmail/standalone"]
async fn reads_folders_messages_and_bodies_without_marking_read() {
    let settings = settings();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    deliver(&settings, &format!("=?UTF-8?Q?Q4_roadmap_r=C3=A9view_{stamp}?=")).await;
    let subject = format!("Q4 roadmap réview {stamp}");

    let mut backend = ImapBackend::new(settings.clone());
    assert_eq!(backend.folders().await, Err(Error::Auth(None)));
    backend.set_secret("wrong".into());
    assert!(matches!(backend.folders().await, Err(Error::Auth(Some(_)))));
    backend.set_secret("pass".into());

    let folders = backend.folders().await.unwrap();
    let inbox = folders.iter().find(|folder| folder.role == Some(FolderRole::Inbox)).expect("an inbox");
    assert_eq!((inbox.id.as_str(), inbox.name.as_str()), ("INBOX", "Inbox"));
    assert!(inbox.unread >= 1);

    for _ in 0..2 {
        let messages = backend.messages("INBOX", 50).await.unwrap();
        let message = messages.iter().find(|message| message.subject == subject).expect("the delivered message");
        assert_eq!(message.from, "Ada Weber");
        assert!(message.unread);
        assert!(message.date > 0);
        let body = backend.body("INBOX", &message.id).await.unwrap();
        assert_eq!(body.text.trim(), "Hi, the draft is attached.");
    }
}
