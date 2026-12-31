// JMAP mail (RFC 8620, 8621): one JSON API over HTTPS for folders, mail and sending.
use std::collections::HashMap;
use std::time::Duration;

use chrono::DateTime;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sm_core::wide_search::{Finds, Found};
use sm_core::{
    AutoReply, Error, Folder, FolderChange, FolderRole, Identity, MailBackend, MessageBody, MessageSummary,
    NewAttachment, Outgoing, Respond, Result, SharedMailbox, Storage, mime, other, search,
};

const USING: [&str; 3] = ["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:submission"];
// Push needs an event stream; looking this often is enough.
const POLL: Duration = Duration::from_secs(120);
const MAIL: &str = "urn:ietf:params:jmap:mail";
// Asked for only when needed: a server without it refuses the whole request.
const VACATION: [&str; 3] =
    ["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:vacationresponse"];
// Every server hands out this many at once (RFC 8620).
const MOST_FOUND: u32 = 500;
const SUMMARY: [&str; 10] =
    ["id", "threadId", "from", "to", "cc", "subject", "receivedAt", "preview", "keywords", "hasAttachment"];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct JmapSettings {
    // The session resource, e.g. https://api.fastmail.com/jmap/session.
    pub url: String,
    // Empty signs in with the password as a bearer token (Fastmail API tokens).
    #[serde(default)]
    pub username: String,
    // Another account this login opens, shared with it, by its id.
    #[serde(skip)]
    pub account: Option<String>,
}

impl JmapSettings {
    // A typed server name or address as its session resource (RFC 8620 2.2).
    pub fn session_url(server: &str) -> String {
        let server = server.trim().trim_end_matches('/');
        let host = server.trim_start_matches("https://").trim_start_matches("http://");
        match host {
            "fastmail.com" | "api.fastmail.com" | "www.fastmail.com" => "https://api.fastmail.com/jmap/session".into(),
            _ if host.contains('/') => format!("https://{host}"),
            _ => format!("https://{host}/.well-known/jmap"),
        }
    }
}

#[derive(Clone)]
struct Session {
    api: String,
    download: String,
    upload: String,
    account: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionJson {
    api_url: String,
    download_url: String,
    upload_url: String,
    primary_accounts: HashMap<String, String>,
    #[serde(default)]
    accounts: HashMap<String, JmapAccount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JmapAccount {
    name: String,
    #[serde(default)]
    account_capabilities: HashMap<String, Value>,
}

// The other accounts with mail this login reaches (RFC 9670's sharing), by name.
fn others(found: &SessionJson) -> Vec<SharedMailbox> {
    let primary = found.primary_accounts.get(MAIL);
    let mut others: Vec<SharedMailbox> = found
        .accounts
        .iter()
        .filter(|(id, account)| Some(*id) != primary && account.account_capabilities.contains_key(MAIL))
        .map(|(id, account)| SharedMailbox {
            name: account.name.clone(),
            address: if account.name.contains('@') { account.name.clone() } else { String::new() },
            place: id.clone(),
        })
        .collect();
    others.sort_by(|first, second| first.name.cmp(&second.name));
    others
}

pub struct JmapBackend {
    settings: JmapSettings,
    client: Client,
    secret: Option<String>,
    session: Option<Session>,
    // Mailbox ids by role, from the last listing.
    roles: HashMap<FolderRole, String>,
    // The mail's state at the last look for changes.
    state: Option<String>,
}

fn role(name: &str) -> Option<FolderRole> {
    Some(match name {
        "inbox" => FolderRole::Inbox,
        "drafts" => FolderRole::Drafts,
        "sent" => FolderRole::Sent,
        "archive" => FolderRole::Archive,
        "junk" => FolderRole::Junk,
        "trash" => FolderRole::Trash,
        "all" => FolderRole::All,
        "flagged" => FolderRole::Flagged,
        "important" => FolderRole::Important,
        _ => return None,
    })
}

const ORDER: [FolderRole; 6] =
    [FolderRole::Inbox, FolderRole::Drafts, FolderRole::Sent, FolderRole::Archive, FolderRole::Junk, FolderRole::Trash];

fn tree(boxes: &[Value], parent: Option<&str>) -> Vec<Folder> {
    let mut found: Vec<(usize, i64, Folder)> = boxes
        .iter()
        .filter(|mailbox| mailbox["parentId"].as_str() == parent)
        .filter_map(|mailbox| {
            let id = mailbox["id"].as_str()?;
            let role = mailbox["role"].as_str().and_then(role);
            let rank = role.and_then(|role| ORDER.iter().position(|first| *first == role)).unwrap_or(ORDER.len());
            let folder = Folder {
                id: id.to_string(),
                name: mailbox["name"].as_str().unwrap_or(id).to_string(),
                role,
                unread: mailbox["unreadEmails"].as_u64().unwrap_or(0) as u32,
                total: mailbox["totalEmails"].as_u64().unwrap_or(0) as u32,
                children: tree(boxes, Some(id)),
            };
            Some((rank, mailbox["sortOrder"].as_i64().unwrap_or(0), folder))
        })
        .collect();
    found.sort_by_key(|(rank, order, folder)| (*rank, *order, folder.name.to_lowercase()));
    found.into_iter().map(|(.., folder)| folder).collect()
}

fn addresses(value: &Value) -> impl Iterator<Item = (&str, &str)> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|address| Some((address["name"].as_str().unwrap_or_default(), address["email"].as_str()?)))
}

fn summary(email: &Value) -> Option<MessageSummary> {
    let from = addresses(&email["from"]).next();
    let keyword = |name: &str| email["keywords"][name].as_bool().unwrap_or(false);
    Some(MessageSummary {
        id: email["id"].as_str()?.to_string(),
        from: from.map(|(name, address)| if name.is_empty() { address } else { name }).unwrap_or_default().to_string(),
        from_address: from.map(|(_, address)| address.to_lowercase()).unwrap_or_default(),
        subject: email["subject"].as_str().unwrap_or_default().to_string(),
        date: email["receivedAt"]
            .as_str()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .map_or(0, |at| at.timestamp()),
        preview: email["preview"].as_str().unwrap_or_default().to_string(),
        unread: !keyword("$seen"),
        flagged: keyword("$flagged"),
        categories: email["keywords"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, on)| on.as_bool() == Some(true))
            .filter_map(|(name, _)| sm_core::category(name))
            .collect(),
        attachments: email["hasAttachment"].as_bool().unwrap_or(false),
        to: addresses(&email["to"]).chain(addresses(&email["cc"])).map(|(_, address)| address.to_lowercase()).collect(),
        thread: email["threadId"].as_str().unwrap_or_default().to_string(),
    })
}

// The search words as a JMAP filter, within `folders`.
fn filter(folders: &[String], query: &search::Query) -> Value {
    let places: Vec<Value> = folders.iter().map(|folder| json!({ "inMailbox": folder })).collect();
    let mut all = vec![json!({ "operator": "OR", "conditions": places })];
    let day = |date: chrono::NaiveDate| format!("{date}T00:00:00Z");
    all.extend(query.words.iter().map(|word| json!({ "text": word })));
    all.extend(query.from.iter().map(|from| json!({ "from": from })));
    all.extend(query.to.iter().map(|to| json!({ "to": to })));
    all.extend(query.subject.iter().map(|subject| json!({ "subject": subject })));
    match query.unread {
        Some(true) => all.push(json!({ "notKeyword": "$seen" })),
        Some(false) => all.push(json!({ "hasKeyword": "$seen" })),
        None => {}
    }
    if query.flagged {
        all.push(json!({ "hasKeyword": "$flagged" }));
    }
    if query.attachment {
        all.push(json!({ "hasAttachment": true }));
    }
    all.extend(query.after.map(|date| json!({ "after": day(date) })));
    all.extend(query.before.map(|date| json!({ "before": day(date) })));
    json!({ "operator": "AND", "conditions": all })
}

fn failed(error: reqwest::Error) -> Error {
    match error.is_connect() || error.is_timeout() {
        true => Error::Offline(error.to_string()),
        false => other(error),
    }
}

// A /set answer's refusals, e.g. notUpdated, as one error.
fn refused(answer: &Value) -> Result<()> {
    let refusals = ["notCreated", "notUpdated", "notDestroyed"].iter().filter_map(|key| answer[key].as_object());
    let reasons: Vec<String> = refusals
        .flat_map(|refusals| refusals.values())
        .map(|error| error["description"].as_str().or(error["type"].as_str()).unwrap_or("refused").to_string())
        .collect();
    match reasons.is_empty() {
        true => Ok(()),
        false => Err(other(reasons.join("; "))),
    }
}

impl JmapBackend {
    pub fn new(settings: JmapSettings) -> Self {
        let client = Client::builder().timeout(Duration::from_secs(60)).build().unwrap_or_default();
        Self { settings, client, secret: None, session: None, roles: HashMap::new(), state: None }
    }

    fn signed(&self, request: RequestBuilder) -> Result<RequestBuilder> {
        let secret = self.secret.as_deref().ok_or(Error::Auth(None))?;
        Ok(match self.settings.username.is_empty() {
            true => request.bearer_auth(secret),
            false => request.basic_auth(&self.settings.username, Some(secret)),
        })
    }

    async fn sent(&self, request: RequestBuilder) -> Result<reqwest::Response> {
        let response = self.signed(request)?.send().await.map_err(failed)?;
        match response.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Auth(None)),
            status if !status.is_success() => {
                let text = response.text().await.unwrap_or_default();
                Err(other(format!("{status}: {}", text.chars().take(300).collect::<String>())))
            }
            _ => Ok(response),
        }
    }

    async fn session_json(&mut self) -> Result<SessionJson> {
        self.sent(self.client.get(&self.settings.url)).await?.json().await.map_err(other)
    }

    async fn session(&mut self) -> Result<Session> {
        if let Some(session) = &self.session {
            return Ok(session.clone());
        }
        let found = self.session_json().await?;
        let primary = found.primary_accounts.get(MAIL).cloned();
        let account =
            self.settings.account.clone().or(primary).ok_or_else(|| other("this JMAP server offers no mail"))?;
        let session = Session { api: found.api_url, download: found.download_url, upload: found.upload_url, account };
        self.session = Some(session.clone());
        Ok(session)
    }

    async fn call(&mut self, calls: Vec<(&str, Value)>) -> Result<Vec<Value>> {
        self.call_using(&USING, calls).await
    }

    // Each call's answer, in order; `accountId` is filled in.
    async fn call_using(&mut self, using: &[&str], calls: Vec<(&str, Value)>) -> Result<Vec<Value>> {
        let session = self.session().await?;
        let calls: Vec<Value> = calls
            .into_iter()
            .enumerate()
            .map(|(at, (name, mut arguments))| {
                arguments["accountId"] = json!(session.account);
                json!([name, arguments, at.to_string()])
            })
            .collect();
        let body = json!({ "using": using, "methodCalls": calls });
        let answer: Value = self.sent(self.client.post(&session.api).json(&body)).await?.json().await.map_err(other)?;
        let answers = answer["methodResponses"].as_array().cloned().unwrap_or_default();
        answers
            .into_iter()
            .map(|answer| match answer[0].as_str() {
                Some("error") => {
                    let error = &answer[1];
                    Err(other(
                        error["description"].as_str().or(error["type"].as_str()).unwrap_or("refused").to_string(),
                    ))
                }
                _ => Ok(answer[1].clone()),
            })
            .collect()
    }

    async fn one(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.call(vec![(name, arguments)]).await?.pop().ok_or_else(|| other("the server did not answer"))
    }

    async fn set(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let answer = self.one(name, arguments).await?;
        refused(&answer)?;
        Ok(answer)
    }

    async fn role_box(&mut self, role: FolderRole) -> Result<String> {
        if !self.roles.contains_key(&role) {
            self.folders().await?;
        }
        self.roles.get(&role).cloned().ok_or_else(|| other(format!("this account has no {role:?} folder")))
    }

    async fn upload(&mut self, data: &[u8]) -> Result<String> {
        let session = self.session().await?;
        let url = session.upload.replace("{accountId}", &session.account);
        let request = self.client.post(url).header("Content-Type", "message/rfc822").body(data.to_vec());
        let answer: Value = self.sent(request).await?.json().await.map_err(other)?;
        answer["blobId"].as_str().map(str::to_string).ok_or_else(|| other("the server kept no upload"))
    }

    async fn raw(&mut self, id: &str) -> Result<Vec<u8>> {
        let found = self.one("Email/get", json!({ "ids": [id], "properties": ["blobId"] })).await?;
        let blob = found["list"][0]["blobId"].as_str().ok_or_else(|| other("the message is gone"))?.to_string();
        let session = self.session().await?;
        let url = session
            .download
            .replace("{accountId}", &session.account)
            .replace("{blobId}", &blob)
            .replace("{type}", "message/rfc822")
            .replace("{name}", "message.eml");
        Ok(self.sent(self.client.get(url)).await?.bytes().await.map_err(other)?.to_vec())
    }

    async fn listed(&mut self, filter: Value, limit: u32) -> Result<Vec<MessageSummary>> {
        Ok(self.emails(filter, limit, &SUMMARY).await?.iter().filter_map(summary).collect())
    }

    async fn emails(&mut self, filter: Value, limit: u32, properties: &[&str]) -> Result<Vec<Value>> {
        let query =
            json!({ "filter": filter, "sort": [{ "property": "receivedAt", "isAscending": false }], "limit": limit });
        let get = json!({
            "#ids": { "resultOf": "0", "name": "Email/query", "path": "/ids" },
            "properties": properties,
        });
        let answers = self.call(vec![("Email/query", query), ("Email/get", get)]).await?;
        Ok(answers.get(1).and_then(|answer| answer["list"].as_array()).cloned().unwrap_or_default())
    }

    async fn size_of(&mut self, folder: &str) -> Result<u64> {
        const PAGE: usize = 500;
        let (mut sum, mut position) = (0, 0);
        loop {
            let query = json!({
                "filter": { "inMailbox": folder },
                "sort": [{ "property": "receivedAt", "isAscending": false }],
                "position": position,
                "calculateTotal": true,
                "limit": PAGE,
            });
            let get = json!({
                "#ids": { "resultOf": "0", "name": "Email/query", "path": "/ids" },
                "properties": ["size"],
            });
            let answers = self.call(vec![("Email/query", query), ("Email/get", get)]).await?;
            let list = answers.get(1).and_then(|answer| answer["list"].as_array());
            sum += list.into_iter().flatten().filter_map(|email| email["size"].as_u64()).sum::<u64>();
            // The server may answer fewer than asked for.
            let ids = answers.first().and_then(|answer| answer["ids"].as_array()).map_or(0, Vec::len);
            let total = answers.first().and_then(|answer| answer["total"].as_u64());
            position += ids;
            if ids == 0 || total.map_or(ids < PAGE, |total| position as u64 >= total) {
                return Ok(sum);
            }
        }
    }

    async fn keywords(&mut self, ids: &[String], keyword: &str, on: bool) -> Result<()> {
        let patch: Map<String, Value> =
            ids.iter().map(|id| (id.clone(), json!({ format!("keywords/{keyword}"): on.then_some(true) }))).collect();
        self.set("Email/set", json!({ "update": patch })).await.map(drop)
    }

    // Into `mailbox` as its own message; the new id.
    async fn import_one(&mut self, mailbox: &str, data: &[u8], keywords: Value) -> Result<String> {
        let blob = self.upload(data).await?;
        let email = json!({ "blobId": blob, "mailboxIds": { mailbox: true }, "keywords": keywords });
        let answer = self.set("Email/import", json!({ "emails": { "m": email } })).await?;
        answer["created"]["m"]["id"].as_str().map(str::to_string).ok_or_else(|| other("the server kept no message"))
    }

    async fn descendants(&mut self, id: &str) -> Result<Vec<String>> {
        fn walk(folders: &[Folder], id: &str, inside: bool, out: &mut Vec<String>) {
            for folder in folders {
                let here = inside || folder.id == id;
                walk(&folder.children, id, here, out);
                if here {
                    out.push(folder.id.clone());
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.folders().await?, id, false, &mut out);
        Ok(out)
    }
}

// "*@example.com" is any address there, none to pick.
fn identities(answer: &Value, username: &str) -> Vec<Identity> {
    let text = |found: &Value, field: &str| found[field].as_str().unwrap_or_default().to_string();
    let mut found: Vec<Identity> = answer["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|found| found["email"].as_str().is_some_and(|email| !email.starts_with('*')))
        .map(|found| Identity {
            address: text(found, "email"),
            name: text(found, "name"),
            signature: Some(match text(found, "htmlSignature") {
                html if html.is_empty() => mime::html_of_text(&text(found, "textSignature")),
                html => html,
            }),
            default: found["email"].as_str().is_some_and(|email| email.eq_ignore_ascii_case(username)),
        })
        .collect();
    if !found.iter().any(|identity| identity.default)
        && let Some(first) = found.first_mut()
    {
        first.default = true;
    }
    found
}

fn auto_reply(found: &Value) -> AutoReply {
    let time = |key: &str| {
        found[key].as_str().and_then(|at| DateTime::parse_from_rfc3339(at).ok()).map(|at| at.timestamp_millis())
    };
    AutoReply {
        on: found["isEnabled"].as_bool().unwrap_or_default(),
        subject: found["subject"].as_str().unwrap_or_default().to_string(),
        text: match (found["textBody"].as_str(), found["htmlBody"].as_str()) {
            (None | Some(""), Some(html)) => mime::text_of_html(html),
            (text, _) => text.unwrap_or_default().to_string(),
        },
        html: found["htmlBody"].as_str().unwrap_or_default().to_string(),
        start: time("fromDate"),
        end: time("toDate"),
        ..AutoReply::default()
    }
}

fn vacation(reply: &AutoReply) -> Value {
    let time = |ms: Option<i64>| {
        ms.and_then(DateTime::from_timestamp_millis).map(|at| at.format("%Y-%m-%dT%H:%M:%SZ").to_string())
    };
    let subject = Some(reply.subject.trim()).filter(|subject| !subject.is_empty());
    json!({
        "isEnabled": reply.on,
        "fromDate": time(reply.start),
        "toDate": time(reply.end),
        "subject": subject,
        "textBody": reply.text,
        "htmlBody": Some(&reply.html).filter(|html| !html.is_empty()),
    })
}

impl MailBackend for JmapBackend {
    fn set_secret(&mut self, secret: String) {
        self.secret = Some(secret);
    }

    async fn identities(&mut self) -> Result<Vec<Identity>> {
        let answer = self.one("Identity/get", json!({ "ids": null })).await?;
        Ok(identities(&answer, &self.settings.username))
    }

    async fn set_signature(&mut self, address: &str, html: &str) -> Result<()> {
        let answer = self.one("Identity/get", json!({ "ids": null })).await?;
        let known = answer["list"].as_array().into_iter().flatten();
        let mut known =
            known.filter(|known| known["email"].as_str().is_some_and(|it| it.eq_ignore_ascii_case(address)));
        let id = known.next().and_then(|known| known["id"].as_str());
        let id = id.ok_or_else(|| other("the server knows no such address to send from"))?;
        let signature = json!({ "htmlSignature": html, "textSignature": mime::text_of_html(html) });
        self.set("Identity/set", json!({ "update": { id: signature } })).await.map(drop)
    }

    async fn shared_mailboxes(&mut self) -> Result<Vec<SharedMailbox>> {
        Ok(others(&self.session_json().await?))
    }

    async fn storage(&mut self, folders: &[String]) -> Result<Storage> {
        let mut storage = Storage::default();
        // Quotas (RFC 9425) are an extra not every server has.
        let using = [USING[0], "urn:ietf:params:jmap:quota"];
        match self.call_using(&using, vec![("Quota/get", json!({ "ids": null }))]).await {
            Ok(answers) => {
                let kept = answers.first().and_then(|answer| answer["list"].as_array()).into_iter().flatten();
                let octets = kept.filter(|quota| quota["resourceType"] == "octets");
                // The person's own before the domain's.
                if let Some(quota) = octets.min_by_key(|quota| quota["scope"] != "account") {
                    storage.used = quota["used"].as_u64();
                    storage.limit = quota["hardLimit"].as_u64();
                }
            }
            Err(Error::Other(_)) => {}
            Err(error) => return Err(error),
        }
        for folder in folders {
            storage.folders.push((folder.clone(), self.size_of(folder).await?));
        }
        Ok(storage)
    }

    async fn auto_reply(&mut self) -> Result<AutoReply> {
        let got = json!({ "ids": ["singleton"] });
        let answers = self.call_using(&VACATION, vec![("VacationResponse/get", got)]).await?;
        Ok(answers.first().map(|answer| auto_reply(&answer["list"][0])).unwrap_or_default())
    }

    async fn set_auto_reply(&mut self, reply: &AutoReply) -> Result<AutoReply> {
        let update = json!({ "update": { "singleton": vacation(reply) } });
        let answers = self.call_using(&VACATION, vec![("VacationResponse/set", update)]).await?;
        match answers.first().and_then(|answer| answer["notUpdated"]["singleton"]["type"].as_str()) {
            Some(reason) => Err(other(format!("not saved: {reason}"))),
            None => Ok(reply.clone()),
        }
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        let properties = ["id", "name", "parentId", "role", "sortOrder", "totalEmails", "unreadEmails"];
        let answer = self.one("Mailbox/get", json!({ "ids": null, "properties": properties })).await?;
        let boxes = answer["list"].as_array().cloned().unwrap_or_default();
        self.roles = boxes
            .iter()
            .filter_map(|mailbox| Some((role(mailbox["role"].as_str()?)?, mailbox["id"].as_str()?.to_string())))
            .collect();
        Ok(tree(&boxes, None))
    }

    async fn messages(&mut self, folder: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        self.listed(json!({ "inMailbox": folder }), limit).await
    }

    async fn body(&mut self, _: &str, id: &str) -> Result<MessageBody> {
        mime::read_whole(&self.raw(id).await?)
    }

    async fn set_read(&mut self, _: &str, id: &str, read: bool) -> Result<()> {
        self.keywords(&[id.to_string()], "$seen", read).await
    }

    async fn set_flagged(&mut self, _: &str, ids: &[String], flagged: bool) -> Result<()> {
        self.keywords(ids, "$flagged", flagged).await
    }

    async fn categorize(&mut self, _: &str, ids: &[String], name: &str, add: bool) -> Result<()> {
        let keyword =
            sm_core::keyword(name).ok_or_else(|| other(sm_core::t!("mail.categories.bad_name", name = name)))?;
        self.keywords(ids, &keyword, add).await
    }

    async fn move_to(&mut self, folder: &str, ids: &[String], to: &str) -> Result<()> {
        let patch: Map<String, Value> = ids
            .iter()
            .map(|id| (id.clone(), json!({ format!("mailboxIds/{folder}"): null, format!("mailboxIds/{to}"): true })))
            .collect();
        self.set("Email/set", json!({ "update": patch })).await.map(drop)
    }

    async fn delete(&mut self, _: &str, ids: &[String]) -> Result<()> {
        self.set("Email/set", json!({ "destroy": ids })).await.map(drop)
    }

    async fn attachment(&mut self, _: &str, id: &str, part: &str) -> Result<Vec<u8>> {
        let raw = self.raw(id).await?;
        match part == sm_core::SOURCE {
            true => Ok(raw),
            false => mime::attachment(&raw, part).ok_or_else(|| other("the attachment is gone")),
        }
    }

    async fn save_draft(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<String> {
        let drafts = self.role_box(FolderRole::Drafts).await?;
        let (data, _) = sm_smtp::compose(message, files);
        let id = self.import_one(&drafts, &data, json!({ "$draft": true, "$seen": true })).await?;
        if let Some(old) = &message.draft {
            self.delete_draft(old).await?;
        }
        Ok(id)
    }

    async fn delete_draft(&mut self, id: &str) -> Result<()> {
        self.delete("", &[id.to_string()]).await
    }

    async fn change_folder(&mut self, change: &FolderChange) -> Result<()> {
        match change {
            FolderChange::Create { parent, name } => {
                let mailbox = json!({ "name": name, "parentId": parent });
                self.set("Mailbox/set", json!({ "create": { "f": mailbox } })).await.map(drop)
            }
            FolderChange::Rename { id, name } => {
                self.set("Mailbox/set", json!({ "update": { id: { "name": name } } })).await.map(drop)
            }
            FolderChange::Move { id, parent } => {
                self.set("Mailbox/set", json!({ "update": { id: { "parentId": parent } } })).await.map(drop)
            }
            // Innermost first: a mailbox with children cannot go.
            FolderChange::Delete { id } => {
                for gone in self.descendants(id).await? {
                    let destroy = json!({ "destroy": [gone], "onDestroyRemoveEmails": true });
                    self.set("Mailbox/set", destroy).await?;
                }
                Ok(())
            }
            FolderChange::Empty { id } => loop {
                let found = self.one("Email/query", json!({ "filter": { "inMailbox": id }, "limit": 500 })).await?;
                let ids: Vec<String> = serde_json::from_value(found["ids"].clone()).unwrap_or_default();
                if ids.is_empty() {
                    return Ok(());
                }
                self.delete(id, &ids).await?;
            },
        }
    }

    async fn send(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<Option<String>> {
        let mut files = files.to_vec();
        if let Some(original) = message.original.as_ref().filter(|original| original.respond == Respond::Forward) {
            let raw = self.raw(&original.id).await?;
            for kept in &original.attachments {
                let data = mime::attachment(&raw, &kept.id).ok_or_else(|| other("a forwarded file is gone"))?;
                files.push(NewAttachment { name: kept.name.clone(), mime: kept.mime.clone(), data });
            }
        }
        let (drafts, sent) = (self.role_box(FolderRole::Drafts).await?, self.role_box(FolderRole::Sent).await?);
        let identities = self.one("Identity/get", json!({ "ids": null })).await?;
        let identities = identities["list"].as_array().cloned().unwrap_or_default();
        let from = message.from.address.to_lowercase();
        let identity = identities
            .iter()
            .find(|identity| identity["email"].as_str().is_some_and(|email| email.to_lowercase() == from))
            .or(identities.first())
            .and_then(|identity| identity["id"].as_str())
            .ok_or_else(|| other("the server knows no identity to send from"))?
            .to_string();
        let (data, _) = sm_smtp::compose(message, &files);
        let email = self.import_one(&drafts, &data, json!({ "$draft": true, "$seen": true })).await?;
        let rcpt: Vec<Value> = message.recipients().map(|to| json!({ "email": to.address })).collect();
        let submission = json!({
            "identityId": identity,
            "emailId": email,
            "envelope": { "mailFrom": { "email": message.from.address }, "rcptTo": rcpt },
        });
        let moved = json!({ format!("mailboxIds/{drafts}"): null, format!("mailboxIds/{sent}"): true, "keywords/$draft": null });
        let arguments = json!({ "create": { "s": submission }, "onSuccessUpdateEmail": { "#s": moved } });
        self.set("EmailSubmission/set", arguments).await?;
        if let Some(old) = &message.draft {
            self.delete_draft(old).await?;
        }
        if let Some(original) = &message.original {
            let keyword = if original.respond == Respond::Forward { "$forwarded" } else { "$answered" };
            // Sent is what counts.
            let _ = self.keywords(std::slice::from_ref(&original.id), keyword, true).await;
        }
        Ok(None)
    }

    async fn search(&mut self, folder: &str, query: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        self.listed(filter(&[folder.to_string()], &search::parse(query)), limit).await
    }

    // One request for all of them.
    async fn search_folders(&mut self, folders: &[String], query: &str, _: u32, found: &mut Finds<'_>) -> Result<()> {
        let properties = [&SUMMARY[..], &["mailboxIds"]].concat();
        let emails = self.emails(filter(folders, &search::parse(query)), MOST_FOUND, &properties).await?;
        let mut by: Found = folders.iter().map(|folder| (folder.clone(), Vec::new())).collect();
        for email in &emails {
            let place = by.iter_mut().find(|(folder, _)| email["mailboxIds"][folder].as_bool() == Some(true));
            if let (Some((_, list)), Some(message)) = (place, summary(email)) {
                list.push(message);
            }
        }
        found(by);
        Ok(())
    }

    async fn import(&mut self, folder: &str, messages: &[Vec<u8>]) -> Result<()> {
        for message in messages {
            self.import_one(folder, message, json!({ "$seen": true })).await?;
        }
        Ok(())
    }

    async fn changes(&mut self, most: Duration) -> Result<bool> {
        if self.state.is_some() {
            tokio::time::sleep(POLL.min(most)).await;
        }
        let answer = self.one("Email/get", json!({ "ids": [] })).await?;
        let now = answer["state"].as_str().map(str::to_string);
        let changed = self.state.is_some() && self.state != now;
        self.state = now;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_shared_accounts_with_mail() {
        let found: SessionJson = serde_json::from_value(json!({
            "apiUrl": "a", "downloadUrl": "d", "uploadUrl": "u",
            "primaryAccounts": { MAIL: "me" },
            "accounts": {
                "me": { "name": "me@example.com", "accountCapabilities": { MAIL: {} } },
                "s1": { "name": "support@example.com", "accountCapabilities": { MAIL: {} } },
                "c1": { "name": "Shared contacts", "accountCapabilities": { "urn:ietf:params:jmap:contacts": {} } }
            }
        }))
        .unwrap();
        assert_eq!(
            others(&found),
            [SharedMailbox {
                name: "support@example.com".into(),
                address: "support@example.com".into(),
                place: "s1".into()
            }]
        );
    }

    #[test]
    fn reads_the_addresses_with_their_signatures() {
        let answer = json!({ "list": [
            { "email": "*@x.com" },
            { "email": "help@x.com", "name": "Help", "textSignature": "Help\n<desk>" },
            { "email": "Ada@x.com", "htmlSignature": "<b>Ada</b>" },
        ] });
        let found = identities(&answer, "ada@x.com");
        let shown: Vec<_> = found.iter().map(|it| (it.address.as_str(), it.signature.as_deref(), it.default)).collect();
        let help = Some("Help<br>&lt;desk&gt;");
        assert_eq!(shown, [("help@x.com", help, false), ("Ada@x.com", Some("<b>Ada</b>"), true)]);
        assert!(identities(&answer, "other")[0].default);
    }

    #[test]
    fn vacation_goes_both_ways() {
        let reply = AutoReply {
            on: true,
            subject: "Away".into(),
            text: "Back Monday".into(),
            start: Some(1_796_203_800_000),
            ..AutoReply::default()
        };
        let sent = vacation(&reply);
        assert_eq!((sent["fromDate"].as_str(), &sent["toDate"]), (Some("2026-12-02T09:30:00Z"), &Value::Null));
        assert_eq!(auto_reply(&sent), reply);
    }

    #[test]
    fn builds_the_folder_tree_with_special_folders_first() {
        let boxes = json!([
            { "id": "w", "name": "Work", "sortOrder": 10 },
            { "id": "s", "name": "Sent", "role": "sent" },
            { "id": "i", "name": "Inbox", "role": "inbox", "unreadEmails": 2, "totalEmails": 5 },
            { "id": "p", "name": "Plans", "parentId": "w" },
        ]);
        let folders = tree(boxes.as_array().unwrap(), None);
        let names: Vec<&str> = folders.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(names, ["Inbox", "Sent", "Work"]);
        assert_eq!((folders[0].unread, folders[0].total), (2, 5));
        assert_eq!(folders[2].children[0].id, "p");
    }

    #[test]
    fn finds_the_session_from_a_typed_server() {
        assert_eq!(JmapSettings::session_url("fastmail.com"), "https://api.fastmail.com/jmap/session");
        assert_eq!(JmapSettings::session_url("mail.example.com"), "https://mail.example.com/.well-known/jmap");
        assert_eq!(
            JmapSettings::session_url("https://mail.example.com/jmap/session/"),
            "https://mail.example.com/jmap/session"
        );
    }

    #[test]
    fn turns_search_words_into_a_filter() {
        let found =
            filter(&["i".to_string()], &search::parse("plan from:ada is:unread has:attachment after:2026-12-01"));
        let conditions = found["conditions"].as_array().unwrap();
        assert_eq!(conditions[0], json!({ "operator": "OR", "conditions": [{ "inMailbox": "i" }] }));
        assert!(conditions.contains(&json!({ "text": "plan" })));
        assert!(conditions.contains(&json!({ "from": "ada" })));
        assert!(conditions.contains(&json!({ "notKeyword": "$seen" })));
        assert!(conditions.contains(&json!({ "hasAttachment": true })));
        assert!(conditions.contains(&json!({ "after": "2026-12-01T00:00:00Z" })));
    }
}
