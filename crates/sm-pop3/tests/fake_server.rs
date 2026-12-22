use std::sync::{Arc, Mutex};

use sm_core::MailBackend;
use sm_pop3::{INBOX, Pop3Backend, Pop3Settings};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const ONE: &str = "From: Ada <ada@example.com>\r\nSubject: First\r\nDate: Mon, 21 Dec 2026 10:00:00 +0000\r\n\r\nHello\r\n. dotted line\r\n";
const TWO: &str =
    "From: Bob <bob@example.com>\r\nSubject: Second\r\nDate: Tue, 22 Dec 2026 10:00:00 +0000\r\n\r\nBye\r\n";

// One mailbox; every connection sees the same messages and deletions stick at QUIT.
async fn fake_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::new(Mutex::new(vec![("u1", ONE), ("u2", TWO)]));
    let seen = log.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (log, kept) = (seen.clone(), kept.clone());
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"+OK ready\r\n").await.unwrap();
                let mut deleted = Vec::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    log.lock().unwrap().push(line.clone());
                    let mailbox = kept.lock().unwrap().clone();
                    let stuffed = |text: &str| text.replace("\r\n.", "\r\n..");
                    let reply = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
                        ["USER", _] => "+OK\r\n".to_string(),
                        ["PASS", "secret"] => "+OK signed in\r\n".into(),
                        ["PASS", _] => "-ERR wrong password\r\n".into(),
                        ["UIDL"] => {
                            let listed: String = mailbox
                                .iter()
                                .enumerate()
                                .map(|(at, (uid, _))| format!("{} {uid}\r\n", at + 1))
                                .collect();
                            format!("+OK\r\n{listed}.\r\n")
                        }
                        ["TOP", number, _] | ["RETR", number] => {
                            let (_, text) = mailbox[number.parse::<usize>().unwrap() - 1];
                            format!("+OK\r\n{}.\r\n", stuffed(text))
                        }
                        ["DELE", number] => {
                            deleted.push(number.parse::<usize>().unwrap() - 1);
                            "+OK\r\n".into()
                        }
                        ["QUIT"] => {
                            let left = mailbox.iter().enumerate().filter(|(at, _)| !deleted.contains(at));
                            *kept.lock().unwrap() = left.map(|(_, message)| *message).collect();
                            write.write_all(b"+OK bye\r\n").await.unwrap();
                            return;
                        }
                        _ => "-ERR unknown\r\n".into(),
                    };
                    write.write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    });
    (port, log)
}

fn settings(port: u16) -> Pop3Settings {
    Pop3Settings { host: "127.0.0.1".into(), port, tls: false, username: "ada".into() }
}

#[tokio::test]
async fn lists_reads_marks_and_deletes() {
    let (port, log) = fake_server().await;
    let marks = std::env::temp_dir().join(format!("sm-pop3-test-{port}.json"));
    let mut backend = Pop3Backend::new(settings(port), None, Some(marks.clone()));
    backend.set_secret("wrong".into());
    assert!(matches!(backend.messages(INBOX, 50).await, Err(sm_core::Error::Auth(Some(_)))));
    backend.set_secret("secret".into());

    let rows = backend.messages(INBOX, 50).await.unwrap();
    let subjects: Vec<&str> = rows.iter().map(|row| row.subject.as_str()).collect();
    assert_eq!(subjects, ["Second", "First"]);
    assert!(rows.iter().all(|row| row.unread));
    let body = backend.body(INBOX, "u1").await.unwrap();
    assert_eq!(body.text.replace("\r\n", "\n"), "Hello\n. dotted line\n");

    backend.set_read(INBOX, "u1", true).await.unwrap();
    let mut again = Pop3Backend::new(settings(port), None, Some(marks.clone()));
    again.set_secret("secret".into());
    let rows = again.messages(INBOX, 50).await.unwrap();
    assert_eq!(rows.iter().map(|row| row.unread).collect::<Vec<_>>(), [true, false]);

    again.delete(INBOX, &["u2".into()]).await.unwrap();
    let rows = again.messages(INBOX, 50).await.unwrap();
    assert_eq!(rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), ["u1"]);
    assert!(log.lock().unwrap().iter().any(|line| line == "DELE 2"));
    let _ = std::fs::remove_file(marks);
}
