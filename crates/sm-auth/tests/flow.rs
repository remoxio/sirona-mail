use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Url;
use sm_auth::{Client, Provider, authorize, challenge, refresh};
use sm_core::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type Seen = Arc<Mutex<Vec<String>>>;

async fn body(stream: &mut TcpStream) -> String {
    let (mut request, mut chunk) = (Vec::new(), [0; 4096]);
    loop {
        let read = stream.read(&mut chunk).await.unwrap();
        request.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&request).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let length: usize = text
                .to_lowercase()
                .split("content-length: ")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next()?.parse().ok())
                .unwrap_or(0);
            if request.len() >= end + 4 + length || read == 0 {
                return text[end + 4..].to_string();
            }
        }
        if read == 0 {
            return String::new();
        }
    }
}

async fn token_server(replies: Vec<(&'static str, &'static str)>) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}/token", listener.local_addr().unwrap().port());
    let seen = Seen::default();
    let log = seen.clone();
    tokio::spawn(async move {
        for (status, json) in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = body(&mut stream).await;
            log.lock().unwrap().push(request);
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                json.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (url, seen)
}

async fn visit(url: String) -> String {
    let url = Url::parse(&url).unwrap();
    let mut stream = TcpStream::connect((url.host_str().unwrap(), url.port().unwrap())).await.unwrap();
    let target = format!("{}?{}", url.path(), url.query().unwrap_or_default());
    stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

fn pairs(text: &str) -> HashMap<String, String> {
    let query = text.split_once('?').map_or(text, |(_, query)| query);
    Url::parse(&format!("http://x/?{query}")).unwrap().query_pairs().into_owned().collect()
}

fn client(token: String) -> Client {
    Client {
        provider: Provider::Google,
        authorize: "https://accounts.example/auth".into(),
        token,
        scope: "mail calendar".into(),
        id: "app".into(),
        secret: Some("shh".into()),
    }
}

#[tokio::test]
async fn signs_in_through_the_browser_with_pkce() {
    let (token, seen) =
        token_server(vec![("200 OK", r#"{"access_token":"a1","refresh_token":"r1","expires_in":3599}"#)]).await;
    let opened = Arc::new(Mutex::new((String::new(), None)));
    let browser = opened.clone();
    let tokens = tokio::time::timeout(
        Duration::from_secs(10),
        authorize(&client(token), "ada@example.com", move |url| {
            let query = pairs(&url);
            let (redirect, state) = (query["redirect_uri"].clone(), query["state"].clone());
            let visits = tokio::spawn(async move {
                [
                    visit(format!("{redirect}favicon.ico")).await,
                    visit(format!("{redirect}?code=evil&state=forged")).await,
                    visit(format!("{redirect}?code=c1&state={state}&scope=mail")).await,
                ]
            });
            *browser.lock().unwrap() = (url, Some(visits));
        }),
    )
    .await
    .expect("the sign-in finished")
    .unwrap();
    assert_eq!((tokens.access.as_str(), tokens.refresh.as_deref()), ("a1", Some("r1")));
    assert!(tokens.expires > Instant::now() + Duration::from_secs(3000));

    let (url, visits) = std::mem::take(&mut *opened.lock().unwrap());
    let [stray, forged, done] = visits.unwrap().await.unwrap();
    assert!(stray.starts_with("HTTP/1.1 404") && forged.starts_with("HTTP/1.1 404"));
    assert!(done.starts_with("HTTP/1.1 200") && done.contains("Sirona Mail is signed in"));

    let asked = pairs(&url);
    assert!(url.starts_with("https://accounts.example/auth?"));
    assert_eq!(
        [&asked["client_id"], &asked["login_hint"], &asked["scope"], &asked["code_challenge_method"]],
        ["app", "ada@example.com", "mail calendar", "S256"]
    );
    let sent = pairs(&seen.lock().unwrap()[0]);
    assert_eq!(
        [&sent["grant_type"], &sent["code"], &sent["client_id"], &sent["client_secret"]],
        ["authorization_code", "c1", "app", "shh"]
    );
    assert_eq!(sent["redirect_uri"], asked["redirect_uri"]);
    assert_eq!(challenge(&sent["code_verifier"]), asked["code_challenge"]);
}

#[tokio::test]
async fn returns_from_microsoft_to_localhost() {
    let (token, seen) =
        token_server(vec![("200 OK", r#"{"access_token":"a1","refresh_token":"r1","expires_in":3599}"#)]).await;
    let client = Client { provider: Provider::Microsoft, secret: None, ..client(token) };
    let opened = Arc::new(Mutex::new(String::new()));
    let browser = opened.clone();
    let tokens = tokio::time::timeout(
        Duration::from_secs(10),
        authorize(&client, "ada@example.com", move |url| {
            let query = pairs(&url);
            let (redirect, state) = (query["redirect_uri"].clone(), query["state"].clone());
            tokio::spawn(async move { visit(format!("{redirect}/?code=c1&state={state}")).await });
            *browser.lock().unwrap() = url;
        }),
    )
    .await
    .expect("the sign-in finished")
    .unwrap();
    assert_eq!(tokens.refresh.as_deref(), Some("r1"));
    let asked = pairs(&opened.lock().unwrap());
    assert!(asked["redirect_uri"].starts_with("http://localhost:"), "{}", asked["redirect_uri"]);
    assert_eq!(pairs(&seen.lock().unwrap()[0])["redirect_uri"], asked["redirect_uri"]);
}

#[tokio::test]
async fn refreshes_and_reports_a_revoked_sign_in() {
    let (token, seen) = token_server(vec![
        ("200 OK", r#"{"access_token":"a2","expires_in":3599}"#),
        ("400 Bad Request", r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#),
        ("401 Unauthorized", r#"{"error":"invalid_client","error_description":"The OAuth client was not found."}"#),
    ])
    .await;
    let client = client(token);
    let tokens = refresh(&client, "r1").await.unwrap();
    assert_eq!((tokens.access.as_str(), tokens.refresh), ("a2", None));
    assert_eq!(pairs(&seen.lock().unwrap()[0])["refresh_token"], "r1");
    assert_eq!(
        refresh(&client, "r1").await.unwrap_err(),
        Error::Auth(Some("invalid_grant: Token has been expired or revoked.".into()))
    );
    assert_eq!(
        refresh(&client, "r1").await.unwrap_err(),
        Error::Other("invalid_client: The OAuth client was not found.".into())
    );
}
