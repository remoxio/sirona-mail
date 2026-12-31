use sm_core::{AutoReply, Error};
use sm_gmail::GmailSettings;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

// Replies in order; returns the requests.
async fn gmail(replies: Vec<(u16, &'static str)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/gmail/v1/users/me/settings", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        let mut asked = Vec::new();
        for (status, body) in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 8192];
            loop {
                let read = stream.read(&mut chunk).await.unwrap();
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string())
                        })
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            asked.push(String::from_utf8_lossy(&request).to_string());
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
        asked
    });
    (base, serving)
}

#[tokio::test]
async fn saves_the_automatic_reply_and_asks_for_a_new_sign_in_when_the_old_one_cannot() {
    let refused = r#"{"error":{"code":403,"message":"Request had insufficient authentication scopes.","status":"PERMISSION_DENIED"}}"#;
    let saved = r#"{"enableAutoReply":true,"responseSubject":"Away","responseBodyPlainText":"Back on Monday","endTime":"1796203800000"}"#;
    let (base, serving) = gmail(vec![(403, refused), (200, saved)]).await;
    let mut settings = GmailSettings::at(base);
    let reply = AutoReply {
        on: true,
        subject: "Away".into(),
        text: "Back on Monday".into(),
        end: Some(1_796_203_800_000),
        ..AutoReply::default()
    };
    assert!(matches!(settings.set_auto_reply(&reply).await, Err(Error::Auth(None))));
    settings.set_secret("tok".into());
    assert!(
        matches!(settings.set_auto_reply(&reply).await, Err(Error::Auth(Some(why))) if why.contains("Sign in with Google again"))
    );
    assert_eq!(settings.set_auto_reply(&reply).await, Ok(reply));
    let asked = serving.await.unwrap();
    assert!(
        asked[1].starts_with("PUT /gmail/v1/users/me/settings/vacation ")
            && asked[1].contains("authorization: Bearer tok"),
        "{}",
        asked[1]
    );
    assert!(asked[1].contains(r#""responseBodyPlainText":"Back on Monday""#) && !asked[1].contains("responseBodyHtml"));
    assert!(asked[1].contains(r#""endTime":"1796203800000""#) && !asked[1].contains("startTime"));
}

#[tokio::test]
async fn writes_the_signature_of_one_address() {
    let (base, serving) = gmail(vec![(200, r#"{"sendAsEmail":"me@x.example"}"#)]).await;
    let mut settings = GmailSettings::at(base);
    settings.set_secret("tok".into());
    assert_eq!(settings.set_signature("me@x.example", "<b>Me</b>").await, Ok(()));
    let asked = serving.await.unwrap();
    assert!(asked[0].starts_with("PATCH /gmail/v1/users/me/settings/sendAs/me@x.example "), "{}", asked[0]);
    assert!(asked[0].contains(r#"{"signature":"<b>Me</b>"}"#), "{}", asked[0]);
}
