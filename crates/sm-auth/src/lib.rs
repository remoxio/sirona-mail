use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use reqwest::redirect::Policy;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use sm_core::{Error, Result, other};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const GOOGLE_AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_SCOPES: &str = "https://mail.google.com/ https://www.googleapis.com/auth/calendar https://www.googleapis.com/auth/carddav \
     https://www.googleapis.com/auth/gmail.settings.basic https://www.googleapis.com/auth/tasks profile";
// "common": personal and work accounts.
const MICROSOFT_AUTHORIZE: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
const MICROSOFT_TOKEN: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
const MICROSOFT_SCOPES: &str = "offline_access User.Read Mail.ReadWrite Mail.Send Calendars.ReadWrite Contacts.ReadWrite MailboxSettings.ReadWrite Tasks.ReadWrite People.Read";
// Asked for only once a shared mailbox is opened: a work account's admin may have to allow them.
const MICROSOFT_SHARED: &str =
    " Mail.ReadWrite.Shared Mail.Send.Shared Calendars.ReadWrite.Shared Contacts.ReadWrite.Shared";
const WAIT: Duration = Duration::from_secs(600);
const IDLE: Duration = Duration::from_secs(5);
const MARGIN: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Google,
    Microsoft,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Google => "Google",
            Provider::Microsoft => "Microsoft",
        }
    }

    // Google takes any loopback address; Entra wants `http://localhost`.
    fn redirect(self, port: u16) -> String {
        match self {
            Provider::Google => format!("http://127.0.0.1:{port}/"),
            Provider::Microsoft => format!("http://localhost:{port}"),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OAuthSettings {
    pub provider: Provider,
    pub client_id: String,
    pub client_secret: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Client {
    pub provider: Provider,
    pub authorize: String,
    pub token: String,
    pub scope: String,
    pub id: String,
    pub secret: Option<String>,
}

impl OAuthSettings {
    // With others' mailboxes too, where the provider has them.
    pub fn shared_client(&self) -> Client {
        let mut client = self.client();
        if self.provider == Provider::Microsoft {
            client.scope.push_str(MICROSOFT_SHARED);
        }
        client
    }

    pub fn client(&self) -> Client {
        let (authorize, token, scope) = match self.provider {
            Provider::Google => (GOOGLE_AUTHORIZE, GOOGLE_TOKEN, GOOGLE_SCOPES),
            Provider::Microsoft => (MICROSOFT_AUTHORIZE, MICROSOFT_TOKEN, MICROSOFT_SCOPES),
        };
        Client {
            provider: self.provider,
            authorize: authorize.into(),
            token: token.into(),
            scope: scope.into(),
            id: self.client_id.clone(),
            secret: self.client_secret.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Instant,
}

fn random(bytes: usize) -> Result<String> {
    let mut buffer = vec![0; bytes];
    SystemRandom::new().fill(&mut buffer).map_err(|_| other("the system has no secure random numbers"))?;
    Ok(URL_SAFE_NO_PAD.encode(buffer))
}

pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()))
}

pub async fn authorize(client: &Client, hint: &str, open: impl FnOnce(String)) -> Result<Tokens> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(other)?;
    let redirect = client.provider.redirect(listener.local_addr().map_err(other)?.port());
    let (verifier, state) = (random(32)?, random(16)?);
    let url = Url::parse_with_params(
        &client.authorize,
        [
            ("client_id", client.id.as_str()),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", &client.scope),
            ("code_challenge", &challenge(&verifier)),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("login_hint", hint),
        ],
    )
    .map_err(other)?;
    open(url.to_string());
    let code = timeout(WAIT, receive(&listener, &state))
        .await
        .map_err(|_| Error::Auth(Some("the sign-in took too long, please start it again".into())))??;
    exchange(
        client,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ],
    )
    .await
}

pub async fn refresh(client: &Client, refresh_token: &str) -> Result<Tokens> {
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token)];
    // Microsoft wants the scopes again; Google none.
    if client.provider == Provider::Microsoft {
        form.push(("scope", &client.scope));
    }
    exchange(client, &form).await
}

async fn target(stream: &mut TcpStream) -> Option<String> {
    let (mut request, mut chunk) = (Vec::new(), [0; 2048]);
    while !request.windows(4).any(|window| window == b"\r\n\r\n") && request.len() < 16_384 {
        let read = timeout(IDLE, stream.read(&mut chunk)).await.ok()?.ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8_lossy(&request).split_whitespace().nth(1).map(str::to_string)
}

async fn reply(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn page(done: bool) -> String {
    let text = if done {
        "Sirona Mail is signed in. You can close this tab."
    } else {
        "The sign-in was not completed. You can close this tab and try again in Sirona Mail."
    };
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Sirona Mail</title><p style=\"font:16px system-ui,sans-serif;margin:3em\">{text}</p>"
    )
}

async fn receive(listener: &TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(other)?;
        let Some(target) = target(&mut stream).await else { continue };
        let query: HashMap<String, String> = Url::parse("http://127.0.0.1/")
            .and_then(|base| base.join(&target))
            .map(|url| url.query_pairs().into_owned().collect())
            .unwrap_or_default();
        if query.get("state").map(String::as_str) != Some(state) {
            reply(&mut stream, "404 Not Found", "").await;
            continue;
        }
        let outcome = match (query.get("code"), query.get("error")) {
            (Some(code), _) => Ok(code.clone()),
            (None, error) => Err(Error::Auth(Some(format!(
                "the sign-in was not completed ({})",
                error.map_or("no code", String::as_str)
            )))),
        };
        reply(&mut stream, "200 OK", &page(outcome.is_ok())).await;
        return outcome;
    }
}

#[derive(Deserialize)]
struct Reply {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn exchange(client: &Client, form: &[(&str, &str)]) -> Result<Tokens> {
    let mut form = form.to_vec();
    form.push(("client_id", &client.id));
    if let Some(secret) = &client.secret {
        form.push(("client_secret", secret));
    }
    let http =
        reqwest::Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(30)).build().map_err(other)?;
    let response = http.post(&client.token).form(&form).send().await.map_err(|error| match error.is_connect() {
        true => Error::Offline(error.to_string()),
        false => other(error),
    })?;
    let status = response.status();
    let text = response.text().await.map_err(other)?;
    let reply: Reply = serde_json::from_str(&text).map_err(|_| other(format!("{}: {status}", client.token)))?;
    match (reply.access_token, reply.error) {
        (Some(access), None) if status.is_success() => Ok(Tokens {
            access,
            refresh: reply.refresh_token,
            expires: Instant::now() + Duration::from_secs(reply.expires_in.unwrap_or(3600)).saturating_sub(MARGIN),
        }),
        (_, error) => {
            let error = error.unwrap_or_else(|| status.to_string());
            let reason = match reply.error_description {
                Some(description) => format!("{error}: {description}"),
                None => error.clone(),
            };
            Err(if error == "invalid_grant" { Error::Auth(Some(reason)) } else { other(reason) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_in_to_microsoft_for_personal_and_work_accounts() {
        let settings = OAuthSettings { provider: Provider::Microsoft, client_id: "app".into(), client_secret: None };
        let client = settings.client();
        assert!(client.authorize.contains("/common/") && client.token.contains("/common/"));
        assert!(client.scope.split(' ').any(|scope| scope == "offline_access"));
        assert_eq!(Provider::Microsoft.redirect(5000), "http://localhost:5000");
        assert_eq!(Provider::Google.redirect(5000), "http://127.0.0.1:5000/");
    }
}
