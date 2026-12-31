use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sm_core::{Error, FolderRole, MailBackend, Mailbox, Outgoing};
use sm_jmap::{JmapBackend, JmapSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const RAW: &str = "From: Ada <ada@example.com>\r\nSubject: Plan\r\n\r\nThe plan.\r\n";

async fn request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let (mut bytes, mut chunk) = (Vec::new(), [0; 65536]);
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&bytes[..end]).to_string();
        let length = head
            .lines()
            .find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|value| value.trim().to_string()))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        if bytes.len() >= end + 4 + length {
            let target = head.split_whitespace().nth(1)?.to_string();
            return Some((head, target, String::from_utf8_lossy(&bytes[end + 4..]).to_string()));
        }
    }
}

fn answer(call: &Value) -> Value {
    let (name, tag) = (call[0].as_str().unwrap(), call[2].clone());
    let arguments = match name {
        "Mailbox/get" => json!({ "list": [
            { "id": "i", "name": "Inbox", "role": "inbox", "unreadEmails": 1, "totalEmails": 1 },
            { "id": "d", "name": "Drafts", "role": "drafts" },
            { "id": "s", "name": "Sent", "role": "sent" },
        ] }),
        "Email/query" => json!({ "ids": ["e1"] }),
        "Email/get" if call[1]["properties"] == json!(["blobId"]) => {
            json!({ "list": [{ "id": "e1", "blobId": "b1" }] })
        }
        "Quota/get" => json!({ "list": [
            { "resourceType": "count", "used": 1, "hardLimit": 9, "scope": "account" },
            { "resourceType": "octets", "used": 700, "hardLimit": 1000, "scope": "account" },
        ] }),
        "Email/get" if call[1]["properties"] == json!(["size"]) => json!({ "list": [{ "id": "e1", "size": 640 }] }),
        "Email/get" => json!({ "list": [{
            "id": "e1", "threadId": "t1", "mailboxIds": { "i": true }, "subject": "Plan", "receivedAt": "2026-12-22T10:00:00Z",
            "from": [{ "name": "Ada", "email": "Ada@example.com" }], "keywords": { "$flagged": true },
            "preview": "The plan.", "hasAttachment": false,
        }] }),
        "Email/set" => json!({ "updated": { "e1": null } }),
        "Email/import" => json!({ "created": { "m": { "id": "new" } } }),
        "Identity/get" => json!({ "list": [
            { "id": "id0", "email": "*@example.com" },
            { "id": "id1", "email": "me@example.com", "name": "Me", "textSignature": "Me\nHere" },
        ] }),
        "Identity/set" => json!({ "updated": { "id1": null } }),
        "EmailSubmission/set" => json!({ "created": { "s": { "id": "sub" } } }),
        _ => return json!(["error", { "type": "unknownMethod" }, tag]),
    };
    json!([name, arguments, tag])
}

async fn fake_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (seen, here) = (log.clone(), base.clone());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (seen, here) = (seen.clone(), here.clone());
            tokio::spawn(async move {
                while let Some((head, target, body)) = request(&mut stream).await {
                    let (status, reply) = match target.as_str() {
                        _ if !head.contains("Bearer token") => ("401 Unauthorized", String::new()),
                        "/session" => (
                            "200 OK",
                            json!({
                                "apiUrl": format!("{here}/api"),
                                "downloadUrl": format!("{here}/download/{{accountId}}/{{blobId}}?type={{type}}"),
                                "uploadUrl": format!("{here}/upload/{{accountId}}"),
                                "primaryAccounts": { "urn:ietf:params:jmap:mail": "acc" },
                            })
                            .to_string(),
                        ),
                        "/api" => {
                            let calls: Value = serde_json::from_str(&body).unwrap();
                            let calls = calls["methodCalls"].as_array().unwrap();
                            for call in calls {
                                assert_eq!(call[1]["accountId"], "acc");
                                seen.lock().unwrap().push(format!("{} {}", call[0].as_str().unwrap(), call[1]));
                            }
                            let answers: Vec<Value> = calls.iter().map(answer).collect();
                            ("200 OK", json!({ "methodResponses": answers }).to_string())
                        }
                        "/upload/acc" => {
                            seen.lock().unwrap().push(format!("upload {body}"));
                            ("200 OK", json!({ "blobId": "up" }).to_string())
                        }
                        "/download/acc/b1?type=message/rfc822" => ("200 OK", RAW.to_string()),
                        _ => ("404 Not Found", String::new()),
                    };
                    let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{reply}", reply.len());
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    });
    (base, log)
}

#[tokio::test]
async fn reads_marks_and_sends() {
    let (base, log) = fake_server().await;
    let mut backend =
        JmapBackend::new(JmapSettings { url: format!("{base}/session"), username: String::new(), account: None });
    backend.set_secret("wrong".into());
    assert!(matches!(backend.folders().await, Err(Error::Auth(None))));
    backend.set_secret("token".into());

    let folders = backend.folders().await.unwrap();
    assert_eq!(
        folders.iter().map(|folder| folder.role).collect::<Vec<_>>(),
        [Some(FolderRole::Inbox), Some(FolderRole::Drafts), Some(FolderRole::Sent)]
    );
    let rows = backend.messages("i", 50).await.unwrap();
    assert_eq!((rows[0].from_address.as_str(), rows[0].unread, rows[0].flagged), ("ada@example.com", true, true));
    let mut found = Vec::new();
    let mut take = |some| {
        found.extend(some);
        true
    };
    backend.search_folders(&["s".to_string(), "i".into()], "plan", 200, &mut take).await.unwrap();
    assert_eq!(found, [("s".to_string(), Vec::new()), ("i".into(), vec![rows[0].clone()])]);
    assert_eq!(backend.body("i", "e1").await.unwrap().text.trim(), "The plan.");

    let known = backend.identities().await.unwrap();
    assert_eq!((known.len(), known[0].signature.as_deref()), (1, Some("Me<br>Here")));
    backend.set_signature("ME@example.com", "<b>Me</b>").await.unwrap();
    let written = log
        .lock()
        .unwrap()
        .iter()
        .any(|asked| asked.contains(r#""id1":{"htmlSignature":"<b>Me</b>","textSignature":"Me"}"#));
    assert!(written);
    assert!(backend.set_signature("who@example.com", "").await.is_err());
    let storage = backend.storage(&["i".to_string()]).await.unwrap();
    assert_eq!((storage.used, storage.limit), (Some(700), Some(1000)));
    assert_eq!(storage.folders, [("i".to_string(), 640)]);

    backend.set_read("i", "e1", true).await.unwrap();
    let message = Outgoing {
        from: Mailbox { name: "Me".into(), address: "me@example.com".into() },
        to: vec![Mailbox { name: String::new(), address: "ada@example.com".into() }],
        subject: "Re: Plan".into(),
        text: "Yes.".into(),
        ..Outgoing::default()
    };
    assert_eq!(backend.send(&message, &[]).await.unwrap(), None);

    let log = log.lock().unwrap();
    assert!(log.iter().any(|line| line.starts_with("Email/set") && line.contains(r#""keywords/$seen":true"#)));
    assert!(log.iter().any(|line| line.starts_with("upload ") && line.contains("Subject: Re: Plan")));
    let submission = log.iter().find(|line| line.starts_with("EmailSubmission/set")).unwrap();
    assert!(submission.contains(r#""emailId":"new""#) && submission.contains(r#""identityId":"id1""#));
    assert!(submission.contains(r#""mailboxIds/s":true"#) && submission.contains(r#""mailboxIds/d":null"#));
}
