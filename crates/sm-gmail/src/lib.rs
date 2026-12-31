use std::time::Duration;

use mail_parser::decoders::html::html_to_text;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sm_core::{AutoReply, Error, Identity, Result, Rule, other, timed};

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
    // Gmail takes this before the text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
                signature: Some(found.signature),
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
        html: found.response_body_html,
        inside: None,
        contacts_only: found.restrict_to_contacts,
        domain_only: found.restrict_to_domain,
        start: time(found.start_time),
        end: time(found.end_time),
    }
}

#[derive(Deserialize)]
struct Label {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Labels {
    #[serde(default)]
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct Filters {
    #[serde(default)]
    filter: Vec<Value>,
}

// A filter moves mail by adding the label and taking it out of the Inbox.
fn rule(filter: &Value, labels: &[Label]) -> Rule {
    let (criteria, action) = (&filter["criteria"], &filter["action"]);
    let ids = |key: &str| -> Vec<&str> {
        action[key].as_array().map(|ids| ids.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
    };
    let (added, removed) = (ids("addLabelIds"), ids("removeLabelIds"));
    // Own labels only; system ones (STARRED, SPAM, CATEGORY_…) are not folders here.
    let label =
        added.iter().find_map(|id| labels.iter().find(|label| label.id == *id && label.id.starts_with("Label_")));
    let text = |key: &str| criteria[key].as_str().unwrap_or_default().to_string();
    let shown_criteria = ["from", "to", "subject", "hasAttachment"];
    let more_criteria = criteria.as_object().is_some_and(|fields| {
        fields.iter().any(|(key, value)| {
            !shown_criteria.contains(&key.as_str())
                && !matches!(value, Value::Null | Value::Bool(false))
                && value != "unspecified"
        })
    });
    let moved = label.is_some() && removed.contains(&"INBOX");
    let known_added =
        added.iter().all(|id| ["TRASH", "STARRED"].contains(id) || label.is_some_and(|label| label.id == *id));
    let known_removed = removed.iter().all(|id| *id == "UNREAD" || (*id == "INBOX" && label.is_some()));
    Rule {
        id: filter["id"].as_str().unwrap_or_default().into(),
        from: text("from"),
        to: text("to"),
        subject: text("subject"),
        move_to: label.filter(|_| moved).map(|label| label.name.clone()).unwrap_or_default(),
        read: removed.contains(&"UNREAD"),
        delete: added.contains(&"TRASH"),
        attachment: criteria["hasAttachment"] == true,
        flag: added.contains(&"STARRED"),
        forward: action["forward"].as_str().unwrap_or_default().into(),
        on: true,
        locked: more_criteria || !known_added || !known_removed || added.len() > 3,
        ..Rule::default()
    }
}

fn filter(rule: &Rule, labels: &[Label]) -> Result<Value> {
    let mut criteria = serde_json::Map::new();
    for (key, text) in [("from", &rule.from), ("to", &rule.to), ("subject", &rule.subject)] {
        if !text.trim().is_empty() {
            criteria.insert(key.into(), text.trim().into());
        }
    }
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    if !rule.move_to.is_empty() {
        let label = labels.iter().find(|label| label.name == rule.move_to && label.id.starts_with("Label_"));
        let label = label.ok_or_else(|| other("Gmail filters can only move mail to your own labels"))?;
        added.push(label.id.clone());
        removed.push("INBOX".to_string());
    }
    if rule.delete {
        added.push("TRASH".into());
    }
    if rule.read {
        removed.push("UNREAD".into());
    }
    if rule.flag {
        added.push("STARRED".into());
    }
    if rule.attachment {
        criteria.insert("hasAttachment".into(), true.into());
    }
    let mut action = serde_json::json!({ "addLabelIds": added, "removeLabelIds": removed });
    // Gmail forwards only to an address confirmed in its settings, and says so otherwise.
    if !rule.forward.trim().is_empty() {
        action["forward"] = rule.forward.trim().into();
    }
    Ok(serde_json::json!({ "criteria": criteria, "action": action }))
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
        // "/labels" is beside settings, not in it.
        let url = match path.strip_prefix('/') {
            Some(path) => format!("{}/{path}", self.base.trim_end_matches("/settings")),
            None => format!("{}/{path}", self.base),
        };
        let mut request = client.request(method.clone(), url);
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body);
        }
        let response = timed(|| format!("gmail {method} {path}"), request.send()).await.map_err(other)?;
        let status = response.status();
        let text = response.text().await.map_err(other)?;
        if status.is_success() {
            // DELETE answers with nothing.
            let text = if text.trim().is_empty() { "null" } else { &text };
            return serde_json::from_str(text)
                .map_err(|error| other(format!("Gmail sent what it should not: {error}")));
        }
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|reply| reply["error"]["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| status.to_string());
        Err(match status {
            StatusCode::UNAUTHORIZED => Error::Auth(None),
            // Token lacks the settings scope.
            StatusCode::FORBIDDEN if message.contains("insufficient") => {
                Error::Auth(Some("Sign in with Google again to let Sirona Mail change Gmail's settings".into()))
            }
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

    async fn labels(&self) -> Result<Vec<Label>> {
        Ok(self.call::<Labels>(Method::GET, "/labels", None).await?.labels)
    }

    pub async fn rules(&self) -> Result<Vec<Rule>> {
        let labels = self.labels().await?;
        let filters: Option<Filters> = self.call(Method::GET, "filters", None).await?;
        Ok(filters.map(|found| found.filter.iter().map(|filter| rule(filter, &labels)).collect()).unwrap_or_default())
    }

    // Gmail cannot change a filter: the new one comes first, then the old one goes.
    pub async fn save_rule(&self, before: Option<&Rule>, rule: &Rule) -> Result<()> {
        let body = filter(rule, &self.labels().await?)?.to_string();
        let _: Value = self.call(Method::POST, "filters", Some(body)).await?;
        match before {
            Some(before) => self.delete_rule(before).await,
            None => Ok(()),
        }
    }

    pub async fn delete_rule(&self, rule: &Rule) -> Result<()> {
        self.call::<Value>(Method::DELETE, &format!("filters/{}", rule.id), None).await.map(drop)
    }

    pub async fn set_signature(&self, address: &str, html: &str) -> Result<()> {
        let body = serde_json::json!({ "signature": html }).to_string();
        self.call::<Value>(Method::PATCH, &format!("sendAs/{address}"), Some(body)).await.map(drop)
    }

    pub async fn set_auto_reply(&self, reply: &AutoReply) -> Result<AutoReply> {
        let time = |time: Option<i64>| time.map(|time| time.to_string());
        let vacation = Vacation {
            enable_auto_reply: reply.on,
            response_subject: reply.subject.clone(),
            response_body_plain_text: reply.text.clone(),
            response_body_html: reply.html.clone(),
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
        assert_eq!(found[1].signature.as_deref(), Some("<div>Shop <b>team</b><br>+36 1 234</div>"));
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

    #[test]
    fn turns_filters_into_rules_and_back() {
        let labels = vec![
            Label { id: "Label_7".into(), name: "Work/News".into() },
            Label { id: "STARRED".into(), name: "STARRED".into() },
        ];
        let moves: Value = serde_json::from_str(
            r#"{"id":"f1","criteria":{"from":"news@x.com","sizeComparison":"unspecified"},
                "action":{"addLabelIds":["Label_7"],"removeLabelIds":["INBOX","UNREAD"]}}"#,
        )
        .unwrap();
        let read = rule(&moves, &labels);
        let expected = Rule {
            id: "f1".into(),
            from: "news@x.com".into(),
            move_to: "Work/News".into(),
            read: true,
            on: true,
            ..Rule::default()
        };
        assert_eq!(read, expected);
        assert_eq!(filter(&read, &labels).unwrap()["action"], moves["action"]);
        let stars: Value =
            serde_json::from_str(r#"{"id":"f2","criteria":{"query":"big"},"action":{"addLabelIds":["STARRED"]}}"#)
                .unwrap();
        assert!(rule(&stars, &labels).locked);
        let starred: Value = serde_json::from_str(
            r#"{"id":"f3","criteria":{"hasAttachment":true},"action":{"addLabelIds":["STARRED"],"removeLabelIds":[],"forward":"a@x.org"}}"#,
        )
        .unwrap();
        let read = rule(&starred, &labels);
        assert_eq!((read.flag, read.attachment, read.forward.as_str(), read.locked), (true, true, "a@x.org", false));
        let written = filter(&read, &labels).unwrap();
        assert_eq!((&written["criteria"], &written["action"]), (&starred["criteria"], &starred["action"]));
        let to_starred = Rule { move_to: "STARRED".into(), ..Rule::default() };
        assert!(filter(&to_starred, &labels).is_err());
    }
}
