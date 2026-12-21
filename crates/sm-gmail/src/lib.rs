use std::fmt::Display;
use std::time::Duration;

use mail_parser::decoders::html::html_to_text;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sm_core::{AutoReply, Error, Identity, Result, timed};

pub const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me/settings";

// Settings only; mail stays on IMAP (no API quota).
pub struct GmailSettings {
    base: String,
    token: Option<String>,
    client: std::result::Result<Client, String>,
}

impl Default for GmailSettings {
    fn default() -> Self {
        Self::at(GMAIL)
    }
}

fn other(error: impl Display) -> Error {
    Error::Other(error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendAs {
    send_as_email: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    signature: String,
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    is_default: bool,
    verification_status: Option<String>,
}

#[derive(Deserialize)]
struct SendAsList {
    #[serde(default, rename = "sendAs")]
    send_as: Vec<SendAs>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Vacation {
    #[serde(default)]
    enable_auto_reply: bool,
    #[serde(default)]
    response_subject: String,
    #[serde(default)]
    response_body_plain_text: String,
    // Saved as plain text; Gmail uses it without HTML.
    #[serde(default, skip_serializing)]
    response_body_html: String,
    #[serde(default)]
    restrict_to_contacts: bool,
    #[serde(default)]
    restrict_to_domain: bool,
    // Google's 64-bit numbers come as strings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_time: Option<String>,
}

fn text(html: &str) -> String {
    html_to_text(html).trim().to_string()
}

// Primary first; its accounts.toml name beats Gmail's.
fn identities(list: SendAsList, sender: Option<&str>, fallback: &str) -> Vec<Identity> {
    let mut usable: Vec<SendAs> = list
        .send_as
        .into_iter()
        .filter(|found| found.is_primary || found.verification_status.as_deref() == Some("accepted"))
        .collect();
    usable.sort_by_key(|found| !found.is_primary);
    usable
        .into_iter()
        .map(|found| {
            let gmail = Some(found.display_name.trim()).filter(|name| !name.is_empty());
            let name = match found.is_primary {
                true => sender.or(gmail),
                false => gmail.or(sender),
            };
            Identity {
                name: name.unwrap_or(fallback).to_string(),
                signature: text(&found.signature),
                default: found.is_default,
                address: found.send_as_email,
            }
        })
        .collect()
}

fn auto_reply(found: Vacation) -> AutoReply {
    let time = |time: Option<String>| time.and_then(|time| time.parse().ok());
    AutoReply {
        on: found.enable_auto_reply,
        subject: found.response_subject,
        text: match found.response_body_plain_text.is_empty() {
            true => text(&found.response_body_html),
            false => found.response_body_plain_text,
        },
        contacts_only: found.restrict_to_contacts,
        domain_only: found.restrict_to_domain,
        start: time(found.start_time),
        end: time(found.end_time),
    }
}

impl GmailSettings {
    pub fn at(base: impl Into<String>) -> Self {
        let client = Client::builder().timeout(Duration::from_secs(30)).build().map_err(|error| error.to_string());
        Self { base: base.into(), token: None, client }
    }

    pub fn set_secret(&mut self, token: String) {
        self.token = Some(token);
    }

    async fn call<T: DeserializeOwned>(&self, method: Method, path: &str, body: Option<String>) -> Result<T> {
        let client = self.client.as_ref().map_err(other)?;
        let token = self.token.as_deref().ok_or(Error::Auth(None))?;
        let mut request = client.request(method.clone(), format!("{}/{path}", self.base));
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body);
        }
        let response = timed(|| format!("gmail {method} {path}"), request.send()).await.map_err(other)?;
        let status = response.status();
        let text = response.text().await.map_err(other)?;
        if status.is_success() {
            return serde_json::from_str(&text)
                .map_err(|error| other(format!("Gmail sent what it should not: {error}")));
        }
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|reply| reply["error"]["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| status.to_string());
        Err(match status {
            StatusCode::UNAUTHORIZED => Error::Auth(None),
            // Token lacks the settings scope.
            StatusCode::FORBIDDEN if message.contains("insufficient") => Error::Auth(Some(
                "Sign in with Google again to let Sirona Mail change Gmail's automatic replies".into(),
            )),
            _ => other(format!("Gmail: {message}")),
        })
    }

    // `sender`: accounts.toml name; `fallback`: OS user name.
    pub async fn identities(&self, sender: Option<&str>, fallback: &str) -> Result<Vec<Identity>> {
        Ok(identities(self.call(Method::GET, "sendAs", None).await?, sender, fallback))
    }

    pub async fn auto_reply(&self) -> Result<AutoReply> {
        Ok(auto_reply(self.call(Method::GET, "vacation", None).await?))
    }

    pub async fn set_auto_reply(&self, reply: &AutoReply) -> Result<AutoReply> {
        let time = |time: Option<i64>| time.map(|time| time.to_string());
        let vacation = Vacation {
            enable_auto_reply: reply.on,
            response_subject: reply.subject.clone(),
            response_body_plain_text: reply.text.clone(),
            response_body_html: String::new(),
            restrict_to_contacts: reply.contacts_only,
            restrict_to_domain: reply.domain_only,
            start_time: time(reply.start),
            end_time: time(reply.end),
        };
        let body = serde_json::to_string(&vacation).map_err(other)?;
        Ok(auto_reply(self.call(Method::PUT, "vacation", Some(body)).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_each_address_and_leaves_out_the_unverified() {
        let list: SendAsList = serde_json::from_str(
            r#"{"sendAs":[
                {"sendAsEmail":"help@shop.example","displayName":"Shop help","verificationStatus":"accepted","isDefault":true,
                 "signature":"<div>Shop <b>team</b><br>+36 1 234</div>"},
                {"sendAsEmail":"me@gmail.com","displayName":"","isPrimary":true},
                {"sendAsEmail":"old@work.example","verificationStatus":"pending"},
                {"sendAsEmail":"me@home.example","verificationStatus":"accepted"}]}"#,
        )
        .unwrap();
        let found = identities(list, Some("Ada"), "ada");
        let shown: Vec<_> = found.iter().map(|id| (id.address.as_str(), id.name.as_str(), id.default)).collect();
        assert_eq!(
            shown,
            [
                ("me@gmail.com", "Ada", false),
                ("help@shop.example", "Shop help", true),
                ("me@home.example", "Ada", false)
            ]
        );
        assert!(found[1].signature.starts_with("Shop team"), "{:?}", found[1].signature);
        assert!(found[1].signature.contains("+36 1 234") && !found[1].signature.contains('<'));
    }

    #[test]
    fn reads_the_html_reply_as_text_and_writes_plain_text_back() {
        let found: Vacation = serde_json::from_str(
            r#"{"enableAutoReply":true,"responseSubject":"Away","responseBodyHtml":"<p>Back on <b>Monday</b></p>",
                "restrictToDomain":true,"startTime":"1796203800000"}"#,
        )
        .unwrap();
        let reply = auto_reply(found);
        assert_eq!(
            (reply.on, reply.subject.as_str(), reply.text.as_str(), reply.domain_only),
            (true, "Away", "Back on Monday", true)
        );
        assert_eq!((reply.start, reply.end), (Some(1_796_203_800_000), None));
    }
}
