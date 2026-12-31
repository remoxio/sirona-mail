// Exchange Web Services: one SOAP API for mail, calendar and contacts on Exchange servers and grommunio.
mod kerberos;
mod ntlm;

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Utc};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use reqwest::tls::TlsInfo;
use reqwest::{Client, Response, StatusCode, Url};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use sm_core::categories::{self, Category};
use sm_core::{
    Attendee, AutoReply, Busy, Calendar, CalendarBackend, CalendarEvent, Contact, ContactBackend, Error, Folder,
    FolderChange, FolderRole, Identity, MailBackend, Mailbox, MessageBody, MessageSummary, NewAttachment, Note,
    Outgoing, Repeat, Reply, Respond, Result, Rule, ShowAs, Standing, Storage, Task, TaskList, changed_elsewhere,
    meeting_link, mime, other, search, timed,
};

const NTLM: &str = "the server wants a sign-in other than Basic or NTLM, which Sirona Mail doesn't speak";
// The first is the tree's root; a missing one answers with its own error.
const WELL_KNOWN: [(&str, Option<FolderRole>); 7] = [
    ("msgfolderroot", None),
    ("inbox", Some(FolderRole::Inbox)),
    ("drafts", Some(FolderRole::Drafts)),
    ("sentitems", Some(FolderRole::Sent)),
    ("deleteditems", Some(FolderRole::Trash)),
    ("junkemail", Some(FolderRole::Junk)),
    ("archive", Some(FolderRole::Archive)),
];
const ORDER: [FolderRole; 6] =
    [FolderRole::Inbox, FolderRole::Drafts, FolderRole::Sent, FolderRole::Archive, FolderRole::Junk, FolderRole::Trash];
const SUMMARY: [&str; 9] = [
    "item:Subject",
    "item:DateTimeReceived",
    "message:From",
    "message:IsRead",
    "item:HasAttachments",
    "item:Preview",
    "item:Categories",
    "item:Flag",
    "item:ConversationId",
];
const EVENT: [&str; 16] = [
    "calendar:UID",
    "item:Subject",
    "item:Body",
    "item:Sensitivity",
    "item:ReminderIsSet",
    "item:ReminderMinutesBeforeStart",
    "calendar:Start",
    "calendar:End",
    "calendar:IsAllDayEvent",
    "calendar:LegacyFreeBusyStatus",
    "calendar:Location",
    "calendar:CalendarItemType",
    "calendar:IsCancelled",
    "calendar:Organizer",
    "calendar:RequiredAttendees",
    "calendar:OptionalAttendees",
];
// shortcut: one page of events and contacts; page with Offset when a mailbox holds more.
const MOST: u32 = 1000;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct EwsSettings {
    // e.g. https://mail.example.com/EWS/Exchange.asmx
    pub url: String,
    #[serde(default)]
    pub username: String,
    // Another's mailbox this sign-in opens, by its address.
    #[serde(skip)]
    pub mailbox: Option<String>,
}

#[derive(Clone)]
pub struct EwsBackend {
    settings: EwsSettings,
    client: Client,
    secret: Option<String>,
    // Folder ids by role, from the last listing.
    roles: HashMap<FolderRole, String>,
    // The server turned Basic down for Windows' sign-in: Kerberos when it works, else NTLM.
    ntlm: std::sync::Arc<std::sync::atomic::AtomicBool>,
    kerberos: std::sync::Arc<kerberos::Kerberos>,
}

impl EwsSettings {
    // A bare host gets Exchange's usual path.
    pub fn service_url(server: &str) -> String {
        let server = server.trim().trim_end_matches('/');
        let host = server.trim_start_matches("https://").trim_start_matches("http://");
        if host.contains('/') { format!("https://{host}") } else { format!("https://{host}/EWS/Exchange.asmx") }
    }
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn envelope(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><soap:Envelope xmlns:soap="http://schemas.xmlsoap.org/soap/envelope/" xmlns:t="http://schemas.microsoft.com/exchange/services/2006/types" xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages"><soap:Header><t:RequestServerVersion Version="Exchange2013_SP1"/></soap:Header><soap:Body>{body}</soap:Body></soap:Envelope>"#
    )
}

// In another's mailbox, its address after the name.
fn distinguished_in(name: &str, mailbox: Option<&str>) -> String {
    match mailbox {
        Some(mailbox) => format!(
            r#"<t:DistinguishedFolderId Id="{name}"><t:Mailbox><t:EmailAddress>{}</t:EmailAddress></t:Mailbox></t:DistinguishedFolderId>"#,
            escape(mailbox)
        ),
        None => format!(r#"<t:DistinguishedFolderId Id="{name}"/>"#),
    }
}

fn folder(id: &str) -> String {
    format!(r#"<t:FolderId Id="{}"/>"#, escape(id))
}

// Without a version any change goes through.
fn item(id: &str, version: &str) -> String {
    match version.is_empty() {
        true => format!(r#"<t:ItemId Id="{}"/>"#, escape(id)),
        false => format!(r#"<t:ItemId Id="{}" ChangeKey="{}"/>"#, escape(id), escape(version)),
    }
}

fn items(ids: &[String]) -> String {
    ids.iter().map(|id| item(id, "")).collect()
}

fn shape(base: &str, fields: &[&str]) -> String {
    let fields: String = fields.iter().map(|uri| format!(r#"<t:FieldURI FieldURI="{uri}"/>"#)).collect();
    format!("<t:BaseShape>{base}</t:BaseShape><t:AdditionalProperties>{fields}</t:AdditionalProperties>")
}

fn set_field(uri: &str, kind: &str, element: &str) -> String {
    format!(r#"<t:SetItemField><t:FieldURI FieldURI="{uri}"/><t:{kind}>{element}</t:{kind}></t:SetItemField>"#)
}

fn update(target: &str, sets: &str) -> String {
    format!("<m:ItemChanges><t:ItemChange>{target}<t:Updates>{sets}</t:Updates></t:ItemChange></m:ItemChanges>")
}

fn mime_content(data: &[u8]) -> String {
    format!(r#"<t:MimeContent CharacterSet="UTF-8">{}</t:MimeContent>"#, STANDARD.encode(data))
}

// The MIME leaves Bcc out, as SMTP has it only in the envelope.
fn bcc(message: &Outgoing) -> String {
    if message.bcc.is_empty() {
        return String::new();
    }
    let boxes: String = message
        .bcc
        .iter()
        .map(|to| format!("<t:Mailbox><t:EmailAddress>{}</t:EmailAddress></t:Mailbox>", escape(&to.address)))
        .collect();
    format!("<t:BccRecipients>{boxes}</t:BccRecipients>")
}

fn parse(text: &str) -> Result<Document<'_>> {
    Document::parse(text).map_err(|error| other(format!("the Exchange server's answer could not be read: {error}")))
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|found| found.tag_name().name() == name)
}

fn path<'a, 'i>(node: Node<'a, 'i>, names: &[&str]) -> Option<Node<'a, 'i>> {
    names.iter().try_fold(node, |node, name| child(node, name))
}

fn text(node: Node, name: &str) -> String {
    child(node, name).and_then(|found| found.text()).unwrap_or_default().to_string()
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

fn found<'a, 'i>(doc: &'a Document<'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> {
    doc.descendants().filter(move |node| node.tag_name().name() == name)
}

// The items of a FindItem or GetItem answer.
fn listed<'a, 'i>(doc: &'a Document<'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    found(doc, "Items").flat_map(elements)
}

fn item_id(node: Node) -> Option<(String, String)> {
    let id = child(node, "ItemId")?;
    Some((id.attribute("Id")?.to_string(), id.attribute("ChangeKey").unwrap_or_default().to_string()))
}

// shortcut: senders inside the organization may come as Exchange (EX) addresses; resolve them when replies need SMTP.
fn mailbox(node: Node) -> Option<Mailbox> {
    let address = text(node, "EmailAddress");
    (!address.is_empty()).then(|| Mailbox { name: text(node, "Name"), address })
}

fn fault(doc: &Document) -> Result<()> {
    match found(doc, "faultstring").next() {
        Some(fault) => Err(other(format!("Exchange: {}", fault.text().unwrap_or("refused")))),
        None => Ok(()),
    }
}

// The first refused part of an answer as one error.
fn refused(doc: &Document) -> Result<()> {
    fault(doc)?;
    let Some(error) = doc.descendants().find(|node| node.attribute("ResponseClass") == Some("Error")) else {
        return Ok(());
    };
    match text(error, "ResponseCode").as_str() {
        "ErrorIrresolvableConflict" => Err(changed_elsewhere()),
        code => Err(other(format!(
            "Exchange: {}",
            Some(text(error, "MessageText")).filter(|m| !m.is_empty()).unwrap_or(code.into())
        ))),
    }
}

fn failed(error: reqwest::Error) -> Error {
    match error.is_connect() || error.is_timeout() {
        true => Error::Offline(error.to_string()),
        false => other(error),
    }
}

// NTLM and Negotiate need a handshake over one connection; only Basic is spoken here.
fn offers_raw(response: &Response) -> Vec<String> {
    let values = response.headers().get_all(WWW_AUTHENTICATE).iter();
    values.filter_map(|value| value.to_str().ok()).map(|value| value.trim().to_string()).collect()
}

fn offers(response: &Response) -> Vec<String> {
    offers_raw(response).into_iter().map(|offer| offer.to_ascii_lowercase()).collect()
}

fn peer_certificate(response: &Response) -> Option<Vec<u8>> {
    response.extensions().get::<TlsInfo>().and_then(|tls| tls.peer_certificate()).map(<[u8]>::to_vec)
}

fn sign_in_refused(response: &Response) -> Error {
    let offers = offers(response);
    match offers.is_empty() || offers.iter().any(|offer| offer.starts_with("basic")) {
        true => Error::Auth(None),
        false => Error::Auth(Some(NTLM.into())),
    }
}

fn instant(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text).map(|time| time.timestamp()).ok()
}

// All-day: local midnight, rounded across zones.
fn day(text: &str) -> Option<i64> {
    let date: NaiveDate = DateTime::<Utc>::from_timestamp(instant(text)? + 12 * 3600, 0)?.date_naive();
    Some(Local.from_local_datetime(&date.and_hms_opt(0, 0, 0)?).earliest()?.timestamp())
}

// shortcut: all-day events are written as UTC dates; send a TimeZoneContext if Outlook shows them a day off.
fn ews_time(time: i64, all_day: bool) -> String {
    match all_day {
        true => Local.timestamp_opt(time, 0).earliest().map(|time| time.format("%Y-%m-%dT00:00:00Z").to_string()),
        false => DateTime::from_timestamp(time, 0).map(|time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
    }
    .unwrap_or_default()
}

fn summary(item: Node) -> Option<MessageSummary> {
    let from = path(item, &["From", "Mailbox"]).and_then(mailbox);
    let categories = child(item, "Categories").into_iter().flat_map(elements);
    Some(MessageSummary {
        id: item_id(item)?.0,
        from: from
            .as_ref()
            .map(|from| if from.name.is_empty() { &from.address } else { &from.name })
            .cloned()
            .unwrap_or_default(),
        from_address: from.map(|from| from.address.to_lowercase()).unwrap_or_default(),
        subject: text(item, "Subject"),
        date: instant(&text(item, "DateTimeReceived")).unwrap_or_default(),
        preview: text(item, "Preview").split_whitespace().collect::<Vec<_>>().join(" "),
        unread: text(item, "IsRead") == "false",
        flagged: path(item, &["Flag", "FlagStatus"]).and_then(|status| status.text()) == Some("Flagged"),
        attachments: text(item, "HasAttachments") == "true",
        categories: categories.filter_map(|name| name.text()).map(str::to_string).collect(),
        // shortcut: FindItem tells no recipients' addresses; GetItem ToRecipients if rules on `to` need them.
        to: Vec::new(),
        thread: child(item, "ConversationId").and_then(|id| id.attribute("Id")).unwrap_or_default().to_string(),
    })
}

struct Row {
    id: String,
    parent: String,
    name: String,
    class: String,
    unread: u32,
    total: u32,
}

fn rows(doc: &Document) -> Vec<Row> {
    let hidden = |node: Node| {
        elements(node).any(|field| field.tag_name().name() == "ExtendedProperty" && text(field, "Value") == "true")
    };
    found(doc, "Folders")
        .flat_map(elements)
        .filter(|node| !hidden(*node))
        .filter_map(|node| {
            Some(Row {
                id: child(node, "FolderId")?.attribute("Id")?.to_string(),
                parent: child(node, "ParentFolderId").and_then(|id| id.attribute("Id")).unwrap_or_default().to_string(),
                name: text(node, "DisplayName"),
                class: text(node, "FolderClass"),
                unread: text(node, "UnreadCount").parse().unwrap_or(0),
                total: text(node, "TotalCount").parse().unwrap_or(0),
            })
        })
        .collect()
}

fn mail(row: &Row) -> bool {
    row.class.is_empty() || row.class == "IPF.Note" || row.class.starts_with("IPF.Note.")
}

fn tree(rows: &[Row], parent: &str, roles: &HashMap<FolderRole, String>) -> Vec<Folder> {
    let mut folders: Vec<Folder> = rows
        .iter()
        .filter(|row| row.parent == parent && mail(row))
        .map(|row| Folder {
            id: row.id.clone(),
            name: row.name.clone(),
            role: roles.iter().find(|(_, id)| **id == row.id).map(|(role, _)| *role),
            unread: row.unread,
            total: row.total,
            children: tree(rows, &row.id, roles),
        })
        .collect();
    let rank = |folder: &Folder| folder.role.and_then(|role| ORDER.iter().position(|first| *first == role));
    folders.sort_by_cached_key(|folder| (rank(folder).unwrap_or(ORDER.len()), folder.name.to_lowercase()));
    folders
}

// The search words as Exchange's AQS; a quote would end a phrase.
// AQS has no read or flag terms; the engine checks those on the results.
fn aqs(query: &str) -> String {
    let query = search::parse(query);
    let quoted = |text: &str| format!("\"{}\"", text.replace(['"', '\\'], " ").trim());
    let mut parts: Vec<String> = query.words.iter().map(|word| quoted(word)).collect();
    for (name, list) in [("from", &query.from), ("to", &query.to), ("subject", &query.subject)] {
        parts.extend(list.iter().map(|value| format!("{name}:{}", quoted(value))));
    }
    parts.extend(query.attachment.then(|| "hasattachment:true".to_string()));
    parts.extend(query.after.map(|day| format!("received:>={day}")));
    parts.extend(query.before.map(|day| format!("received:<{day}")));
    parts.join(" AND ")
}

fn event(calendar: &str, item: Node) -> Option<CalendarEvent> {
    if text(item, "IsCancelled") == "true" {
        return None;
    }
    let all_day = text(item, "IsAllDayEvent") == "true";
    let time = |name: &str| if all_day { day(&text(item, name)) } else { instant(&text(item, name)) };
    let attendees = ["RequiredAttendees", "OptionalAttendees"]
        .into_iter()
        .flat_map(|list| child(item, list).into_iter().flat_map(elements))
        .filter_map(|attendee| {
            let reply = match text(attendee, "ResponseType").as_str() {
                "Accept" | "Organizer" => Reply::Accepted,
                "Tentative" => Reply::Tentative,
                "Decline" => Reply::Declined,
                _ => Reply::Waiting,
            };
            Some(Attendee { mailbox: child(attendee, "Mailbox").and_then(mailbox)?, reply })
        });
    let (location, notes) = (text(item, "Location"), text(item, "Body").trim().to_string());
    let (id, version) = item_id(item)?;
    let reminder = text(item, "ReminderMinutesBeforeStart").parse().ok();
    // Exchange is told UTC times; the zone stays as Outlook keeps it.
    Some(CalendarEvent {
        id,
        calendar: calendar.into(),
        zone: None,
        title: text(item, "Subject"),
        start: time("Start")?,
        end: time("End")?,
        all_day,
        // CalendarView tells no rule; `events` reads it from the series' master.
        repeat: match text(item, "CalendarItemType").as_str() {
            "Occurrence" | "Exception" => Repeat::Other,
            _ => Repeat::Never,
        },
        organizer: path(item, &["Organizer", "Mailbox"]).and_then(mailbox),
        attendees: attendees.collect(),
        join: meeting_link([location.as_str(), notes.as_str()]),
        reminder: reminder.filter(|_| text(item, "ReminderIsSet") == "true"),
        show_as: match text(item, "LegacyFreeBusyStatus").as_str() {
            "Free" => ShowAs::Free,
            "Tentative" => ShowAs::Tentative,
            "OOF" => ShowAs::Away,
            _ => ShowAs::Busy,
        },
        private: matches!(text(item, "Sensitivity").as_str(), "Private" | "Confidential"),
        location,
        notes,
        version,
        every: 1,
        until: None,
    })
}

const TASK: [&str; 4] = ["item:Subject", "item:Body", "task:DueDate", "task:Status"];

fn task(list: &str, item: Node) -> Option<Task> {
    let (id, version) = item_id(item)?;
    let due = DateTime::parse_from_rfc3339(&text(item, "DueDate")).ok();
    Some(Task {
        id,
        list: list.into(),
        title: text(item, "Subject"),
        notes: text(item, "Body").trim().to_string(),
        due: due.map(|due| due.with_timezone(&Local).format("%Y-%m-%d").to_string()),
        done: text(item, "Status") == "Completed",
        version,
    })
}

// What differs, in the schema's order; None takes the field off.
fn task_fields(before: Option<&Task>, task: &Task) -> Vec<(&'static str, Option<String>)> {
    let before = before.cloned().unwrap_or_default();
    let element = |name: &str, value: &str| format!("<t:{name}>{}</t:{name}>", escape(value));
    let mut fields = Vec::new();
    if before.title != task.title {
        fields.push(("item:Subject", Some(element("Subject", &task.title))));
    }
    if before.notes != task.notes {
        fields.push(("item:Body", Some(format!(r#"<t:Body BodyType="Text">{}</t:Body>"#, escape(&task.notes)))));
    }
    if before.due != task.due {
        // Noon UTC stays on the same day in every zone.
        fields.push(("task:DueDate", task.due.as_ref().map(|day| element("DueDate", &format!("{day}T12:00:00Z")))));
    }
    if before.done != task.done || before.id.is_empty() {
        fields.push(("task:Status", Some(element("Status", if task.done { "Completed" } else { "NotStarted" }))));
    }
    fields
}

// A mailbox or server without the folder refuses: the module goes off.
fn unoffered(error: Error) -> Error {
    match error {
        Error::Other(reason) => Error::Unoffered(reason),
        error => error,
    }
}

const NOTE: [&str; 3] = ["item:ItemClass", "item:Body", "item:LastModifiedTime"];

fn note(item: Node) -> Option<Note> {
    let (id, version) = item_id(item)?;
    if !text(item, "ItemClass").starts_with("IPM.StickyNote") {
        return None;
    }
    let text_of = text(item, "Body").replace("\r\n", "\n");
    Some(Note {
        id,
        text: text_of.trim_end().to_string(),
        modified: instant(&text(item, "LastModifiedTime")).unwrap_or(0),
        version,
    })
}

// Outlook's own: its first line as the subject, the whole as the body.
fn note_fields(note: &Note) -> [(&'static str, String); 2] {
    [
        ("item:Subject", format!("<t:Subject>{}</t:Subject>", escape(note.title()))),
        ("item:Body", format!(r#"<t:Body BodyType="Text">{}</t:Body>"#, escape(&note.text))),
    ]
}

// The rule of a new or single event; series read from EWS show Other and keep theirs.
// Exchange finds a meeting by its clean global object ID: Outlook's UIDs are one, others' are wrapped in one.
fn clean_goid(uid: &str) -> Vec<u8> {
    const HEADER: [u8; 16] = [4, 0, 0, 0, 0x82, 0, 0xE0, 0, 0x74, 0xC5, 0xB7, 0x10, 0x1A, 0x82, 0xE0, 0x08];
    let hex: Option<Vec<u8>> = uid
        .len()
        .is_multiple_of(2)
        .then(|| (0..uid.len()).step_by(2).map(|at| u8::from_str_radix(uid.get(at..at + 2)?, 16).ok()).collect())
        .flatten();
    if let Some(mut bytes) = hex.filter(|bytes| bytes.len() >= 40 && bytes[..16] == HEADER) {
        // Its instance date is left out.
        bytes[16..20].fill(0);
        return bytes;
    }
    let data = [b"vCal-Uid".as_slice(), &[1, 0, 0, 0], uid.as_bytes(), &[0]].concat();
    [&HEADER[..], &[0; 20], &(data.len() as u32).to_le_bytes(), &data].concat()
}

// A series' rule as the editor shows it; Other for one it can't (by count, "second Tuesday", several days).
fn rule_of(recurrence: Node) -> (Repeat, u16, Option<NaiveDate>) {
    let interval = |pattern: Node| text(pattern, "Interval").parse().unwrap_or(1);
    let pattern = |name: &str| child(recurrence, name);
    let (repeat, every) = if let Some(daily) = pattern("DailyRecurrence") {
        (Repeat::Daily, interval(daily))
    } else if let Some(weekly) = pattern("WeeklyRecurrence") {
        let days = text(weekly, "DaysOfWeek");
        match days.split_whitespace().count() {
            _ if days == "Monday Tuesday Wednesday Thursday Friday" && interval(weekly) == 1 => (Repeat::Weekdays, 1),
            1 => (Repeat::Weekly, interval(weekly)),
            _ => (Repeat::Other, 1),
        }
    } else if let Some(monthly) = pattern("AbsoluteMonthlyRecurrence") {
        (Repeat::Monthly, interval(monthly))
    } else if pattern("AbsoluteYearlyRecurrence").is_some() {
        (Repeat::Yearly, 1)
    } else {
        (Repeat::Other, 1)
    };
    let until = child(recurrence, "EndDateRecurrence")
        .and_then(|range| NaiveDate::parse_from_str(text(range, "EndDate").get(..10)?, "%Y-%m-%d").ok());
    match child(recurrence, "NumberedRecurrence") {
        Some(_) => (Repeat::Other, 1, None),
        None => (repeat, every, until),
    }
}

// A whole series changed through one of its events: the master moved by as much, and its rule written
// again when it changed or the days moved; none when its rule is one the editor can't write.
fn series_fields(
    before: &CalendarEvent,
    event: &CalendarEvent,
    master: (i64, i64),
) -> Option<Vec<(&'static str, String)>> {
    let moved = (before.start, before.end, before.all_day) != (event.start, event.end, event.all_day);
    if event.repeat == Repeat::Other || (!moved && before.same_rule(event)) {
        return None;
    }
    let start = master.0 + event.start - before.start;
    let shifted = CalendarEvent { start, end: start + event.end - event.start, ..event.clone() };
    let element = |name: &str, value: String| format!("<t:{name}>{value}</t:{name}>");
    let mut fields = vec![
        ("calendar:Start", element("Start", ews_time(shifted.start, shifted.all_day))),
        ("calendar:End", element("End", ews_time(shifted.end, shifted.all_day))),
        ("calendar:IsAllDayEvent", element("IsAllDayEvent", shifted.all_day.to_string())),
    ];
    fields.extend(recurrence(&shifted).map(|rule| ("calendar:Recurrence", rule)));
    Some(fields)
}

fn recurrence(event: &CalendarEvent) -> Option<String> {
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    // Read in the item's zone, UTC as none is sent; an all-day event is written on its local date.
    let day = match event.all_day {
        true => Local.timestamp_opt(event.start, 0).earliest()?.date_naive(),
        false => DateTime::from_timestamp(event.start, 0)?.date_naive(),
    };
    let every = event.every.max(1);
    let weekly = |days: &str| {
        format!(
            "<t:WeeklyRecurrence><t:Interval>{every}</t:Interval><t:DaysOfWeek>{days}</t:DaysOfWeek></t:WeeklyRecurrence>"
        )
    };
    let pattern = match event.repeat {
        Repeat::Never | Repeat::Other => return None,
        Repeat::Daily => format!("<t:DailyRecurrence><t:Interval>{every}</t:Interval></t:DailyRecurrence>"),
        Repeat::Weekdays => weekly(&DAYS[..5].join(" ")),
        Repeat::Weekly => weekly(DAYS[day.weekday().num_days_from_monday() as usize]),
        Repeat::Monthly => format!(
            "<t:AbsoluteMonthlyRecurrence><t:Interval>{every}</t:Interval><t:DayOfMonth>{}</t:DayOfMonth></t:AbsoluteMonthlyRecurrence>",
            day.day()
        ),
        // shortcut: EWS yearly rules have no interval, so every n years is written as every year.
        Repeat::Yearly => format!(
            "<t:AbsoluteYearlyRecurrence><t:DayOfMonth>{}</t:DayOfMonth><t:Month>{}</t:Month></t:AbsoluteYearlyRecurrence>",
            day.day(),
            MONTHS[day.month0() as usize]
        ),
    };
    let start = day.format("%Y-%m-%d");
    let range = match event.until {
        Some(last) => format!(
            "<t:EndDateRecurrence><t:StartDate>{start}</t:StartDate><t:EndDate>{}</t:EndDate></t:EndDateRecurrence>",
            last.format("%Y-%m-%d")
        ),
        None => format!("<t:NoEndRecurrence><t:StartDate>{start}</t:StartDate></t:NoEndRecurrence>"),
    };
    Some(format!("<t:Recurrence>{pattern}{range}</t:Recurrence>"))
}

// What differs from `before` (all for a new one), in the schema's order, by field URI.
fn event_fields(before: Option<&CalendarEvent>, event: &CalendarEvent, times: bool) -> Vec<(&'static str, String)> {
    let before = before.cloned().unwrap_or_default();
    let mut fields = Vec::new();
    let element = |name: &str, value: &str| format!("<t:{name}>{}</t:{name}>", escape(value));
    if before.title != event.title {
        fields.push(("item:Subject", element("Subject", &event.title)));
    }
    if before.private != event.private {
        fields.push(("item:Sensitivity", element("Sensitivity", if event.private { "Private" } else { "Normal" })));
    }
    if before.notes != event.notes {
        fields.push(("item:Body", format!(r#"<t:Body BodyType="Text">{}</t:Body>"#, escape(&event.notes))));
    }
    if before.reminder != event.reminder {
        fields.push(("item:ReminderIsSet", element("ReminderIsSet", &event.reminder.is_some().to_string())));
        if let Some(minutes) = event.reminder {
            fields
                .push(("item:ReminderMinutesBeforeStart", element("ReminderMinutesBeforeStart", &minutes.to_string())));
        }
    }
    if times && (before.start, before.end, before.all_day) != (event.start, event.end, event.all_day) {
        fields.push(("calendar:Start", element("Start", &ews_time(event.start, event.all_day))));
        fields.push(("calendar:End", element("End", &ews_time(event.end, event.all_day))));
        fields.push(("calendar:IsAllDayEvent", element("IsAllDayEvent", &event.all_day.to_string())));
    }
    if before.show_as != event.show_as {
        let shown = match event.show_as {
            ShowAs::Busy => "Busy",
            ShowAs::Free => "Free",
            ShowAs::Tentative => "Tentative",
            ShowAs::Away => "OOF",
        };
        fields.push(("calendar:LegacyFreeBusyStatus", element("LegacyFreeBusyStatus", shown)));
    }
    if before.location != event.location {
        fields.push(("calendar:Location", element("Location", &event.location)));
    }
    // shortcut: everyone goes in as required, and removing the last attendee is not written.
    if before.attendees != event.attendees && !event.attendees.is_empty() {
        let people: String = event
            .attendees
            .iter()
            .map(|attendee| {
                let (name, address) = (escape(&attendee.mailbox.name), escape(&attendee.mailbox.address));
                format!("<t:Attendee><t:Mailbox><t:Name>{name}</t:Name><t:EmailAddress>{address}</t:EmailAddress></t:Mailbox></t:Attendee>")
            })
            .collect();
        fields.push(("calendar:RequiredAttendees", format!("<t:RequiredAttendees>{people}</t:RequiredAttendees>")));
    }
    if !before.repeats()
        && !before.same_rule(event)
        && let Some(rule) = recurrence(event)
    {
        fields.push(("calendar:Recurrence", rule));
    }
    fields
}

// Exchange keeps three addresses and these phone slots.
const EMAIL_KEYS: [&str; 3] = ["EmailAddress1", "EmailAddress2", "EmailAddress3"];
const PHONE_KEYS: [&str; 3] = ["MobilePhone", "BusinessPhone", "HomePhone"];

fn entries(values: &[String], keys: &[&str]) -> String {
    let pairs = keys.iter().zip(values);
    pairs.map(|(key, value)| format!(r#"<t:Entry Key="{key}">{}</t:Entry>"#, escape(value))).collect()
}

// A contact group: Exchange's distribution list of one-off addresses.
fn members_xml(members: &[Mailbox]) -> String {
    let member = |mailbox: &Mailbox| {
        format!(
            "<t:Member><t:Mailbox><t:Name>{}</t:Name><t:EmailAddress>{}</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox></t:Member>",
            escape(&mailbox.name),
            escape(&mailbox.address)
        )
    };
    format!("<t:Members>{}</t:Members>", members.iter().map(member).collect::<String>())
}

fn group(item: Node) -> Option<Contact> {
    let (id, version) = item_id(item)?;
    let members = path(item, &["Members"]).into_iter().flat_map(elements);
    let members = members.filter_map(|member| child(member, "Mailbox").and_then(mailbox)).collect();
    Some(Contact { id, version, name: text(item, "DisplayName"), members, ..Contact::default() })
}

fn new_contact(contact: &Contact) -> String {
    let name = escape(&contact.name);
    let company = match contact.organization.trim() {
        "" => String::new(),
        company => format!("<t:CompanyName>{}</t:CompanyName>", escape(company)),
    };
    let emails = entries(&contact.emails, &EMAIL_KEYS);
    let phones = entries(&contact.phones, &PHONE_KEYS);
    let emails = if emails.is_empty() { emails } else { format!("<t:EmailAddresses>{emails}</t:EmailAddresses>") };
    let phones = if phones.is_empty() { phones } else { format!("<t:PhoneNumbers>{phones}</t:PhoneNumbers>") };
    // The schema wants this order.
    format!(
        "<t:Contact><t:FileAs>{name}</t:FileAs><t:DisplayName>{name}</t:DisplayName>{company}{emails}{phones}</t:Contact>"
    )
}

// Only what differs from `before`: a slot set anew, or emptied.
fn contact_changes(before: &Contact, contact: &Contact) -> String {
    let mut sets = String::new();
    if before.name != contact.name {
        for uri in ["contacts:FileAs", "contacts:DisplayName"] {
            let tag = uri.trim_start_matches("contacts:");
            sets += &set_field(uri, "Contact", &format!("<t:{tag}>{}</t:{tag}>", escape(&contact.name)));
        }
    }
    if before.organization != contact.organization {
        sets += &match contact.organization.trim() {
            "" => r#"<t:DeleteItemField><t:FieldURI FieldURI="contacts:CompanyName"/></t:DeleteItemField>"#.to_string(),
            company => set_field(
                "contacts:CompanyName",
                "Contact",
                &format!("<t:CompanyName>{}</t:CompanyName>", escape(company)),
            ),
        };
    }
    for (field, list, keys, values, old) in [
        ("contacts:EmailAddress", "EmailAddresses", &EMAIL_KEYS, &contact.emails, &before.emails),
        ("contacts:PhoneNumber", "PhoneNumbers", &PHONE_KEYS, &contact.phones, &before.phones),
    ] {
        for (at, key) in keys.iter().enumerate() {
            let index = format!(r#"<t:IndexedFieldURI FieldURI="{field}" FieldIndex="{key}"/>"#);
            sets += &match (values.get(at), old.get(at)) {
                (Some(value), was) if was != Some(value) => format!(
                    r#"<t:SetItemField>{index}<t:Contact><t:{list}><t:Entry Key="{key}">{}</t:Entry></t:{list}></t:Contact></t:SetItemField>"#,
                    escape(value)
                ),
                (None, Some(_)) => format!("<t:DeleteItemField>{index}</t:DeleteItemField>"),
                _ => String::new(),
            };
        }
    }
    sets
}

fn contact(item: Node) -> Option<Contact> {
    let entries = |name: &str| -> Vec<String> {
        let entries = child(item, name).into_iter().flat_map(elements).filter_map(|entry| entry.text());
        let entries = entries.map(|entry| entry.trim().trim_start_matches("SMTP:").trim_start_matches("smtp:"));
        entries.filter(|entry| !entry.is_empty()).map(str::to_string).collect()
    };
    let (id, version) = item_id(item)?;
    Some(Contact {
        id,
        version,
        name: text(item, "DisplayName"),
        organization: text(item, "CompanyName"),
        emails: entries("EmailAddresses"),
        phones: entries("PhoneNumbers"),
        birthday: sm_core::birthdays::from_utc(&text(item, "Birthday")),
        ..Contact::default()
    })
}

impl EwsBackend {
    fn options_name(&self, prefix: &str) -> String {
        let root = self.distinguished("root");
        format!(r#"<{prefix}:UserConfigurationName Name="OWA.UserOptions">{root}</{prefix}:UserConfigurationName>"#)
    }

    fn categories_name(&self, prefix: &str) -> String {
        let calendar = self.distinguished("calendar");
        format!(r#"<{prefix}:UserConfigurationName Name="CategoryList">{calendar}</{prefix}:UserConfigurationName>"#)
    }

    // Outlook's own list of them, as its XML; empty before their first use, None where there is none.
    async fn category_list(&self) -> Result<Option<String>> {
        let body = format!(
            "<m:GetUserConfiguration>{}<m:UserConfigurationProperties>XmlData</m:UserConfigurationProperties></m:GetUserConfiguration>",
            self.categories_name("m")
        );
        let answer = self.soap("GetUserConfiguration", &body).await?;
        let doc = parse(&answer)?;
        if found(&doc, "ResponseCode").next().and_then(|code| code.text()) == Some("ErrorItemNotFound") {
            return Ok(Some(String::new()));
        }
        let data = found(&doc, "XmlData").next().and_then(|data| data.text());
        let Some(data) = data.filter(|_| refused(&doc).is_ok()) else { return Ok(None) };
        let bytes = STANDARD.decode(data.split_whitespace().collect::<String>()).map_err(other)?;
        Ok(Some(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string()))
    }

    async fn change_categories(&self, change: impl FnOnce(&str) -> Result<String>) -> Result<()> {
        let known = self.category_list().await?.ok_or_else(|| other("this server keeps no categories"))?;
        let operation = if known.is_empty() { "CreateUserConfiguration" } else { "UpdateUserConfiguration" };
        let body = format!(
            "<m:{operation}><m:UserConfiguration>{}<t:XmlData>{}</t:XmlData></m:UserConfiguration></m:{operation}>",
            self.categories_name("t"),
            STANDARD.encode(change(&known)?)
        );
        self.call(operation, &body).await.map(drop)
    }

    // Outlook on the web's settings: name, value and the whole entry; empty before their first use, None where there are none.
    async fn web_options(&self) -> Result<Option<Vec<(String, String, String)>>> {
        let body = format!(
            "<m:GetUserConfiguration>{}<m:UserConfigurationProperties>Dictionary</m:UserConfigurationProperties></m:GetUserConfiguration>",
            self.options_name("m")
        );
        let answer = self.soap("GetUserConfiguration", &body).await?;
        let doc = parse(&answer)?;
        if found(&doc, "ResponseCode").next().and_then(|code| code.text()) == Some("ErrorItemNotFound") {
            return Ok(Some(Vec::new()));
        }
        // grommunio takes them, keeps nothing, and answers without a dictionary.
        if refused(&doc).is_err() || found(&doc, "Dictionary").next().is_none() {
            return Ok(None);
        }
        let part = |entry: Node, name: &str| child(entry, name).map(|part| text(part, "Value")).unwrap_or_default();
        let options = found(&doc, "DictionaryEntry");
        let options =
            options.map(|entry| (part(entry, "DictionaryKey"), part(entry, "DictionaryValue"), reprinted(entry, 0)));
        Ok(Some(options.collect()))
    }

    fn distinguished(&self, name: &str) -> String {
        distinguished_in(name, self.settings.mailbox.as_deref())
    }

    pub fn new(settings: EwsSettings) -> Self {
        let client = Client::builder().timeout(Duration::from_secs(60)).tls_info(true).build().unwrap_or_default();
        let (ntlm, kerberos) = Default::default();
        Self { settings, client, secret: None, roles: HashMap::new(), ntlm, kerberos }
    }

    // The password goes along with every request, so only encrypted; plain http is for tests on this computer.
    fn url(&self) -> Result<Url> {
        let url = Url::parse(self.settings.url.trim()).map_err(|_| other("the Exchange address is not valid"))?;
        let here = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        match url.scheme() == "https" || (url.scheme() == "http" && here) {
            true => Ok(url),
            false => Err(other("the Exchange address must start with https://")),
        }
    }

    // The answer's text, refused only for a failed request or a SOAP fault.
    async fn soap(&self, operation: &str, body: &str) -> Result<String> {
        let secret = self.secret.as_deref().ok_or(Error::Auth(None))?;
        let post = |authorization: String| {
            let request = self.client.post(self.url()?).header(AUTHORIZATION, authorization);
            Ok::<_, Error>(request.header(CONTENT_TYPE, "text/xml; charset=utf-8").body(envelope(body)))
        };
        let ntlm = &self.ntlm;
        let mut response = match ntlm.load(Ordering::Relaxed) {
            true => None,
            false => {
                let basic = format!("Basic {}", STANDARD.encode(format!("{}:{secret}", self.settings.username)));
                let response = timed(|| format!("ews {operation}"), post(basic)?.send()).await.map_err(failed)?;
                let offered = offers(&response);
                if response.status() == StatusCode::UNAUTHORIZED && offered.iter().any(|offer| offer == "ntlm") {
                    ntlm.store(true, Ordering::Relaxed);
                    if !offered.iter().any(|offer| offer == "negotiate") {
                        self.kerberos.turn_off("the server offers no Negotiate");
                    }
                    self.kerberos.saw(peer_certificate(&response).as_deref());
                    // Read out, so the connection is free for the handshake.
                    let _ = response.bytes().await;
                    None
                } else {
                    Some(response)
                }
            }
        };
        if response.is_none() && self.kerberos.on() {
            response = self.kerberos_sign_in(operation, secret, &post).await?;
        }
        // shortcut: NTLM signs in each request anew (two round trips); keep an authenticated connection if slow.
        if response.is_none() {
            let negotiate = format!("NTLM {}", STANDARD.encode(ntlm::negotiate()));
            let asked = timed(|| format!("ews {operation} NTLM"), post(negotiate)?.send()).await.map_err(failed)?;
            let challenge = offers_raw(&asked)
                .into_iter()
                .find_map(|offer| STANDARD.decode(offer.strip_prefix("NTLM ")?.trim()).ok())
                .ok_or_else(|| Error::Auth(Some(NTLM.into())))?;
            // Bound to the TLS channel, for Extended Protection.
            let certificate = peer_certificate(&asked);
            let _ = asked.bytes().await;
            let client = getrandom::u64().map_err(other)?.to_le_bytes();
            let (user, time) = (&self.settings.username, ntlm::now());
            let answer = ntlm::authenticate(user, secret, &challenge, client, time, certificate.as_deref())
                .ok_or_else(|| Error::Auth(Some(NTLM.into())))?;
            let answer = format!("NTLM {}", STANDARD.encode(answer));
            response = Some(timed(|| format!("ews {operation}"), post(answer)?.send()).await.map_err(failed)?);
        }
        let response = response.expect("sent above");
        match response.status() {
            StatusCode::UNAUTHORIZED if self.ntlm.load(Ordering::Relaxed) => return Err(Error::Auth(None)),
            StatusCode::UNAUTHORIZED => return Err(sign_in_refused(&response)),
            StatusCode::FORBIDDEN => return Err(Error::Auth(None)),
            _ => {}
        }
        let status = response.status();
        let text = response.text().await.map_err(failed)?;
        // Faults come with 500.
        if !status.is_success() && !text.contains("Envelope") {
            return Err(other(format!("{status}: {}", text.chars().take(300).collect::<String>())));
        }
        fault(&parse(&text)?)?;
        Ok(text)
    }

    // None when Kerberos can't sign in here, which then stays off for NTLM.
    async fn kerberos_sign_in(
        &self,
        operation: &str,
        secret: &str,
        post: &impl Fn(String) -> Result<reqwest::RequestBuilder>,
    ) -> Result<Option<Response>> {
        let host = self.url()?.host_str().unwrap_or_default().to_string();
        if host.parse::<std::net::IpAddr>().is_ok() {
            self.kerberos.turn_off("the server is named by its IP address");
            return Ok(None);
        }
        let (kerberos, username, secret) = (self.kerberos.clone(), self.settings.username.clone(), secret.to_string());
        let token = tokio::task::spawn_blocking(move || kerberos.token(&host, &username, &secret)).await;
        let token = match token.map_err(|why| why.to_string()).and_then(|token| token) {
            Ok(token) => token,
            Err(why) => {
                self.kerberos.turn_off(&why);
                return Ok(None);
            }
        };
        let negotiate = format!("Negotiate {}", STANDARD.encode(token));
        let response = timed(|| format!("ews {operation} Kerberos"), post(negotiate)?.send()).await.map_err(failed)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.kerberos.turn_off("the server refused the ticket");
            let _ = response.bytes().await;
            return Ok(None);
        }
        Ok(Some(response))
    }

    async fn call(&self, operation: &str, body: &str) -> Result<String> {
        let text = self.soap(operation, body).await?;
        refused(&parse(&text)?)?;
        Ok(text)
    }

    async fn well_known(&self, names: &[(&str, Option<FolderRole>)]) -> Result<String> {
        let ids: String = names.iter().map(|(name, _)| self.distinguished(name)).collect();
        let body = format!(
            "<m:GetFolder><m:FolderShape><t:BaseShape>IdOnly</t:BaseShape></m:FolderShape><m:FolderIds>{ids}</m:FolderIds></m:GetFolder>"
        );
        self.soap("GetFolder", &body).await
    }

    // The root's id, with the roles' ids kept.
    async fn roles(&mut self) -> Result<String> {
        let (text, names) = match self.well_known(&WELL_KNOWN).await {
            Ok(text) => (text, &WELL_KNOWN[..]),
            // Before Exchange 2016 "archive" is no folder name, and the whole request fails.
            Err(Error::Other(_)) => (self.well_known(&WELL_KNOWN[..6]).await?, &WELL_KNOWN[..6]),
            Err(error) => return Err(error),
        };
        let doc = parse(&text)?;
        let ids: Vec<Option<String>> = found(&doc, "GetFolderResponseMessage")
            .map(|answer| {
                let id = answer.descendants().find(|node| node.tag_name().name() == "FolderId")?;
                (answer.attribute("ResponseClass") == Some("Success"))
                    .then(|| id.attribute("Id").map(str::to_string))?
            })
            .collect();
        let pairs = names.iter().zip(&ids);
        self.roles = pairs.clone().filter_map(|((_, role), id)| Some(((*role)?, id.clone()?))).collect();
        ids.first().cloned().flatten().ok_or_else(|| other("Exchange told no folder root"))
    }

    async fn role_id(&mut self, role: FolderRole) -> Result<String> {
        if !self.roles.contains_key(&role) {
            self.roles().await?;
        }
        self.roles.get(&role).cloned().ok_or_else(|| other(format!("this account has no {role:?} folder")))
    }

    async fn find_folders(&self) -> Result<Vec<Row>> {
        let fields = r#"<t:FieldURI FieldURI="folder:ParentFolderId"/><t:FieldURI FieldURI="folder:FolderClass"/><t:ExtendedFieldURI PropertyTag="0x10F4" PropertyType="Boolean"/>"#;
        let body = format!(
            r#"<m:FindFolder Traversal="Deep"><m:FolderShape><t:BaseShape>Default</t:BaseShape><t:AdditionalProperties>{fields}</t:AdditionalProperties></m:FolderShape><m:ParentFolderIds>{}</m:ParentFolderIds></m:FindFolder>"#,
            self.distinguished("msgfolderroot")
        );
        Ok(rows(&parse(&self.call("FindFolder", &body).await?)?))
    }

    async fn find_items(&self, parent: &str, limit: u32, query: Option<&str>) -> Result<Vec<MessageSummary>> {
        let query = query.map(|query| format!("<m:QueryString>{}</m:QueryString>", escape(query))).unwrap_or_default();
        let body = format!(
            r#"<m:FindItem Traversal="Shallow"><m:ItemShape>{}</m:ItemShape><m:IndexedPageItemView MaxEntriesReturned="{limit}" Offset="0" BasePoint="Beginning"/><m:SortOrder><t:FieldOrder Order="Descending"><t:FieldURI FieldURI="item:DateTimeReceived"/></t:FieldOrder></m:SortOrder><m:ParentFolderIds>{parent}</m:ParentFolderIds>{query}</m:FindItem>"#,
            shape("IdOnly", &SUMMARY)
        );
        let text = self.call("FindItem", &body).await?;
        Ok(listed(&parse(&text)?).filter_map(summary).collect())
    }

    // The calendar's event with the invitation's UID.
    async fn invited(&self, invitation: &str) -> Result<String> {
        let uid = sm_core::ics_uid(invitation).ok_or_else(|| other("the invitation could not be read"))?;
        let goid = STANDARD.encode(clean_goid(&uid));
        let body = format!(
            r#"<m:FindItem Traversal="Shallow"><m:ItemShape>{}</m:ItemShape><m:Restriction><t:IsEqualTo><t:ExtendedFieldURI PropertySetId="6ED8DA90-450B-101B-98DA-00AA003F1305" PropertyId="35" PropertyType="Binary"/><t:FieldURIOrConstant><t:Constant Value="{goid}"/></t:FieldURIOrConstant></t:IsEqualTo></m:Restriction><m:ParentFolderIds>{}</m:ParentFolderIds></m:FindItem>"#,
            shape("IdOnly", &["calendar:MyResponseType", "calendar:AppointmentReplyTime"]),
            self.distinguished("calendar")
        );
        self.call("FindItem", &body).await
    }

    async fn raw(&self, id: &str) -> Result<Vec<u8>> {
        let body = format!(
            "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:IncludeMimeContent>true</t:IncludeMimeContent></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
            item(id, "")
        );
        let text = self.call("GetItem", &body).await?;
        let doc = parse(&text)?;
        let content = found(&doc, "MimeContent")
            .next()
            .and_then(|node| node.text())
            .ok_or_else(|| other("the message is gone"))?;
        let content: String = content.split_whitespace().collect();
        STANDARD.decode(content).map_err(other)
    }

    async fn update_items(&self, ids: &[String], uri: &str, element: &str) -> Result<()> {
        let changes: String = ids
            .iter()
            .map(|id| {
                format!(
                    "<t:ItemChange>{}<t:Updates>{}</t:Updates></t:ItemChange>",
                    item(id, ""),
                    set_field(uri, "Message", element)
                )
            })
            .collect();
        let body = format!(
            r#"<m:UpdateItem MessageDisposition="SaveOnly" ConflictResolution="AlwaysOverwrite" SuppressReadReceipts="true"><m:ItemChanges>{changes}</m:ItemChanges></m:UpdateItem>"#
        );
        self.call("UpdateItem", &body).await.map(drop)
    }

    async fn move_items(&self, ids: &str, to: &str) -> Result<()> {
        let body = format!("<m:MoveItem><m:ToFolderId>{to}</m:ToFolderId><m:ItemIds>{ids}</m:ItemIds></m:MoveItem>");
        self.call("MoveItem", &body).await.map(drop)
    }

    async fn delete_items(&self, ids: &str, how: &str) -> Result<()> {
        let body = format!(
            r#"<m:DeleteItem DeleteType="{how}" SendMeetingCancellations="SendToAllAndSaveCopy" AffectedTaskOccurrences="AllOccurrences"><m:ItemIds>{ids}</m:ItemIds></m:DeleteItem>"#
        );
        self.call("DeleteItem", &body).await.map(drop)
    }

    // The new item's id; none when sent.
    // The account's own address, which the out-of-office calls name; a DOMAIN\\user sign-in has none.
    fn mailbox(&self) -> Result<String> {
        let address = self.settings.mailbox.as_deref().unwrap_or(&self.settings.username).trim();
        match address.contains('@') {
            true => Ok(format!("<t:Mailbox><t:Address>{}</t:Address></t:Mailbox>", escape(address))),
            false => Err(other(sm_core::t!("auto_reply.exchange.address"))),
        }
    }

    // A shared mailbox's rules by its address; one's own without.
    fn rules_of(&self) -> String {
        let address = self.settings.mailbox.as_deref().map(escape);
        address.map(|address| format!("<m:MailboxSmtpAddress>{address}</m:MailboxSmtpAddress>")).unwrap_or_default()
    }

    async fn inbox_rules(&self) -> Result<String> {
        self.call("GetInboxRules", &format!("<m:GetInboxRules>{}</m:GetInboxRules>", self.rules_of())).await
    }

    // Outlook's client-only rules are kept: with them the server refuses, rather than lose them.
    async fn update_rules(&self, operations: &str) -> Result<()> {
        let body = format!(
            "<m:UpdateInboxRules>{}<m:RemoveOutlookRuleBlob>false</m:RemoveOutlookRuleBlob><m:Operations>{operations}</m:Operations></m:UpdateInboxRules>",
            self.rules_of()
        );
        self.call("UpdateInboxRules", &body).await.map(drop)
    }

    async fn create(&self, attributes: &str, folder: &str, items: &str) -> Result<String> {
        let body = format!(
            "<m:CreateItem {attributes}><m:SavedItemFolderId>{folder}</m:SavedItemFolderId><m:Items>{items}</m:Items></m:CreateItem>"
        );
        let text = self.call("CreateItem", &body).await?;
        let doc = parse(&text)?;
        let id = found(&doc, "ItemId").next().and_then(|id| id.attribute("Id"));
        Ok(id.unwrap_or_default().to_string())
    }

    // Exchange takes a FolderClass only on a plain Folder; a CalendarFolder has its own.
    async fn create_folder(&self, parent: &str, kind: &str, name: &str) -> Result<()> {
        let class = if kind == "Folder" { "<t:FolderClass>IPF.Note</t:FolderClass>" } else { "" };
        let body = format!(
            "<m:CreateFolder><m:ParentFolderId>{parent}</m:ParentFolderId><m:Folders><t:{kind}>{class}<t:DisplayName>{}</t:DisplayName></t:{kind}></m:Folders></m:CreateFolder>",
            escape(name)
        );
        self.call("CreateFolder", &body).await.map(drop)
    }

    async fn rename_folder(&self, id: &str, kind: &str, name: &str) -> Result<()> {
        let body = format!(
            r#"<m:UpdateFolder><m:FolderChanges><t:FolderChange>{}<t:Updates><t:SetFolderField><t:FieldURI FieldURI="folder:DisplayName"/><t:{kind}><t:DisplayName>{}</t:DisplayName></t:{kind}></t:SetFolderField></t:Updates></t:FolderChange></m:FolderChanges></m:UpdateFolder>"#,
            folder(id),
            escape(name)
        );
        self.call("UpdateFolder", &body).await.map(drop)
    }

    // Into Deleted Items, with the folders in it.
    async fn delete_folder(&self, id: &str) -> Result<()> {
        let body = format!(
            r#"<m:DeleteFolder DeleteType="MoveToDeletedItems"><m:FolderIds>{}</m:FolderIds></m:DeleteFolder>"#,
            folder(id)
        );
        self.call("DeleteFolder", &body).await.map(drop)
    }
}

impl MailBackend for EwsBackend {
    fn set_secret(&mut self, secret: String) {
        self.secret = Some(secret);
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        let root = self.roles().await?;
        Ok(tree(&self.find_folders().await?, &root, &self.roles))
    }

    async fn messages(&mut self, folder_id: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        self.find_items(&folder(folder_id), limit, None).await
    }

    async fn body(&mut self, _: &str, id: &str) -> Result<MessageBody> {
        mime::read_whole(&self.raw(id).await?)
    }

    async fn set_read(&mut self, _: &str, id: &str, read: bool) -> Result<()> {
        self.update_items(&[id.to_string()], "message:IsRead", &format!("<t:IsRead>{read}</t:IsRead>")).await
    }

    async fn set_flagged(&mut self, _: &str, ids: &[String], flagged: bool) -> Result<()> {
        let status = if flagged { "Flagged" } else { "NotFlagged" };
        self.update_items(ids, "item:Flag", &format!("<t:Flag><t:FlagStatus>{status}</t:FlagStatus></t:Flag>")).await
    }

    async fn move_to(&mut self, _: &str, ids: &[String], to: &str) -> Result<()> {
        self.move_items(&items(ids), &folder(to)).await
    }

    // Into Deleted Items; from there for good.
    async fn delete(&mut self, folder_id: &str, ids: &[String]) -> Result<()> {
        match self.role_id(FolderRole::Trash).await.is_ok_and(|trash| trash == folder_id) {
            true => self.delete_items(&items(ids), "HardDelete").await,
            false => self.move_items(&items(ids), &self.distinguished("deleteditems")).await,
        }
    }

    // Attachments go by their place in the MIME, as `body` lists them.
    async fn attachment(&mut self, _: &str, id: &str, part: &str) -> Result<Vec<u8>> {
        let raw = self.raw(id).await?;
        match part == sm_core::SOURCE {
            true => Ok(raw),
            false => mime::attachment(&raw, part).ok_or_else(|| other("the attachment is gone")),
        }
    }

    async fn save_draft(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<String> {
        let (data, _) = sm_smtp::compose(message, files);
        // Read and unsent (PidTagMessageFlags 1 | 8), so Exchange keeps it as a draft.
        let flags = r#"<t:ExtendedProperty><t:ExtendedFieldURI PropertyTag="0x0E07" PropertyType="Integer"/><t:Value>9</t:Value></t:ExtendedProperty>"#;
        let draft = format!("<t:Message>{}{flags}{}</t:Message>", mime_content(&data), bcc(message));
        let id = self.create(r#"MessageDisposition="SaveOnly""#, &self.distinguished("drafts"), &draft).await?;
        if let Some(old) = &message.draft {
            self.delete_draft(old).await?;
        }
        Ok(id)
    }

    async fn delete_draft(&mut self, id: &str) -> Result<()> {
        self.delete_items(&item(id, ""), "HardDelete").await
    }

    async fn change_folder(&mut self, change: &FolderChange) -> Result<()> {
        match change {
            FolderChange::Create { parent, name } => {
                let parent = parent.as_deref().map_or_else(|| self.distinguished("msgfolderroot"), folder);
                self.create_folder(&parent, "Folder", name).await
            }
            FolderChange::Rename { id, name } => self.rename_folder(id, "Folder", name).await,
            FolderChange::Move { id, parent } => {
                let to = parent.as_deref().map_or_else(|| self.distinguished("msgfolderroot"), folder);
                let body = format!(
                    "<m:MoveFolder><m:ToFolderId>{to}</m:ToFolderId><m:FolderIds>{}</m:FolderIds></m:MoveFolder>",
                    folder(id)
                );
                self.call("MoveFolder", &body).await.map(drop)
            }
            FolderChange::Delete { id } => self.delete_folder(id).await,
            FolderChange::Empty { id } => {
                let body = format!(
                    r#"<m:EmptyFolder DeleteType="HardDelete" DeleteSubFolders="false"><m:FolderIds>{}</m:FolderIds></m:EmptyFolder>"#,
                    folder(id)
                );
                self.call("EmptyFolder", &body).await.map(drop)
            }
        }
    }

    // shortcut: the original is not marked answered or forwarded; set PidTagLastVerbExecuted if people miss it.
    async fn send(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<Option<String>> {
        let mut files = files.to_vec();
        if let Some(original) = message.original.as_ref().filter(|original| original.respond == Respond::Forward) {
            let raw = self.raw(&original.id).await?;
            for kept in &original.attachments {
                let data = mime::attachment(&raw, &kept.id).ok_or_else(|| other("a forwarded file is gone"))?;
                files.push(NewAttachment { name: kept.name.clone(), mime: kept.mime.clone(), data });
            }
        }
        let (data, _) = sm_smtp::compose(message, &files);
        let sent = format!("<t:Message>{}{}</t:Message>", mime_content(&data), bcc(message));
        self.create(r#"MessageDisposition="SendAndSaveCopy""#, &self.distinguished("sentitems"), &sent).await?;
        if let Some(old) = &message.draft {
            self.delete_draft(old).await?;
        }
        Ok(None)
    }

    async fn search(&mut self, folder_id: &str, query: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        self.find_items(&folder(folder_id), limit, Some(&aqs(query))).await
    }

    // Each item's list read and written whole, as Exchange keeps it.
    async fn categorize(&mut self, _: &str, ids: &[String], name: &str, add: bool) -> Result<()> {
        let body = format!(
            r#"<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties><t:FieldURI FieldURI="item:Categories"/></t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>"#,
            items(ids)
        );
        let text = self.call("GetItem", &body).await?;
        let doc = parse(&text)?;
        let mut changes = String::new();
        for found in listed(&doc) {
            let Some((id, version)) = item_id(found) else { continue };
            let names = child(found, "Categories").into_iter().flat_map(elements).filter_map(|name| name.text());
            let mut names: Vec<&str> = names.filter(|kept| *kept != name).collect();
            if add {
                names.push(name);
            }
            let set = match names.is_empty() {
                true => {
                    r#"<t:DeleteItemField><t:FieldURI FieldURI="item:Categories"/></t:DeleteItemField>"#.to_string()
                }
                false => {
                    let list: String =
                        names.iter().map(|name| format!("<t:String>{}</t:String>", escape(name))).collect();
                    set_field("item:Categories", "Message", &format!("<t:Categories>{list}</t:Categories>"))
                }
            };
            changes += &format!("<t:ItemChange>{}<t:Updates>{set}</t:Updates></t:ItemChange>", item(&id, &version));
        }
        let body = format!(
            r#"<m:UpdateItem MessageDisposition="SaveOnly" ConflictResolution="AlwaysOverwrite" SuppressReadReceipts="true"><m:ItemChanges>{changes}</m:ItemChanges></m:UpdateItem>"#
        );
        self.call("UpdateItem", &body).await.map(drop)
    }

    async fn import(&mut self, folder_id: &str, messages: &[Vec<u8>]) -> Result<()> {
        // Read and sent (PidTagMessageFlags 1), as received mail is.
        let flags = r#"<t:ExtendedProperty><t:ExtendedFieldURI PropertyTag="0x0E07" PropertyType="Integer"/><t:Value>1</t:Value></t:ExtendedProperty>"#;
        for batch in messages.chunks(20) {
            let items: String =
                batch.iter().map(|raw| format!("<t:Message>{}{flags}</t:Message>", mime_content(raw))).collect();
            self.create(r#"MessageDisposition="SaveOnly""#, &folder(folder_id), &items).await?;
        }
        Ok(())
    }

    // Exchange Web Services tell no quota.
    async fn storage(&mut self, folders: &[String]) -> Result<Storage> {
        if folders.is_empty() {
            return Ok(Storage::default());
        }
        let ids: String = folders.iter().map(|id| folder(id)).collect();
        let field = r#"<t:ExtendedFieldURI PropertyTag="0x0E08" PropertyType="Long"/>"#;
        let body = format!(
            "<m:GetFolder><m:FolderShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties>{field}</t:AdditionalProperties></m:FolderShape><m:FolderIds>{ids}</m:FolderIds></m:GetFolder>"
        );
        let text = self.soap("GetFolder", &body).await?;
        let doc = parse(&text)?;
        // One answer per folder, in the order asked; a folder gone since has none.
        let sizes = found(&doc, "GetFolderResponseMessage")
            .map(|answer| found_in(answer, "Value").next()?.text()?.parse().ok());
        let folders = folders.iter().zip(sizes).filter_map(|(id, size)| Some((id.clone(), size?))).collect();
        Ok(Storage { folders, ..Storage::default() })
    }

    // Exchange keeps one signature, Outlook on the web's, and tells no address here.
    async fn identities(&mut self) -> Result<Vec<Identity>> {
        let signature = self.web_options().await?.map(|options| {
            let html = options.into_iter().find(|(name, ..)| name == "signaturehtml");
            html.map(|(_, html, _)| html).unwrap_or_default()
        });
        Ok(vec![Identity { address: String::new(), name: String::new(), signature, default: true }])
    }

    async fn categories(&mut self) -> Result<Option<Vec<Category>>> {
        self.category_list().await?.map(|xml| read_categories(&xml)).transpose()
    }

    async fn save_category(&mut self, category: &Category) -> Result<()> {
        self.change_categories(|xml| with_category(xml, category)).await
    }

    async fn delete_category(&mut self, name: &str) -> Result<()> {
        self.change_categories(|xml| without_category(xml, name)).await
    }

    async fn set_signature(&mut self, _: &str, html: &str) -> Result<()> {
        let known = self.web_options().await?.ok_or_else(|| other("this server keeps no signatures"))?;
        let text = mime::text_of_html(html);
        let on = if html.is_empty() { "false" } else { "true" };
        let new = [
            ("signaturehtml", "String", html),
            ("signaturetext", "String", &text),
            ("autoaddsignature", "Boolean", on),
        ];
        let kept = known.iter().filter(|(name, ..)| new.iter().all(|(changed, ..)| changed != name));
        let mut entries: String = kept.map(|(.., entry)| entry.as_str()).collect();
        for (name, kind, value) in new {
            entries += &format!(
                "<t:DictionaryEntry><t:DictionaryKey><t:Type>String</t:Type><t:Value>{name}</t:Value></t:DictionaryKey><t:DictionaryValue><t:Type>{kind}</t:Type><t:Value>{}</t:Value></t:DictionaryValue></t:DictionaryEntry>",
                escape(value)
            );
        }
        let operation = if known.is_empty() { "CreateUserConfiguration" } else { "UpdateUserConfiguration" };
        let body = format!(
            "<m:{operation}><m:UserConfiguration>{}<t:Dictionary>{entries}</t:Dictionary></m:UserConfiguration></m:{operation}>",
            self.options_name("t")
        );
        self.call(operation, &body).await.map(drop)
    }

    async fn auto_reply(&mut self) -> Result<AutoReply> {
        let body = format!("<m:GetUserOofSettingsRequest>{}</m:GetUserOofSettingsRequest>", self.mailbox()?);
        let text = self.call("GetUserOofSettings", &body).await?;
        read_oof(&parse(&text)?).ok_or_else(|| other("the server's automatic reply could not be read"))
    }

    async fn set_auto_reply(&mut self, reply: &AutoReply) -> Result<AutoReply> {
        let body = format!(
            "<m:SetUserOofSettingsRequest>{}{}</m:SetUserOofSettingsRequest>",
            self.mailbox()?,
            write_oof(reply)
        );
        self.call("SetUserOofSettings", &body).await?;
        Ok(reply.clone())
    }

    async fn rules(&mut self) -> Result<Option<Vec<Rule>>> {
        let answer = self.inbox_rules().await?;
        let doc = parse(&answer)?;
        let mut rules: Vec<Node> = found(&doc, "Rule").collect();
        rules.sort_by_key(|rule| priority(*rule));
        Ok(Some(rules.into_iter().map(read_rule).collect()))
    }

    async fn save_rule(&mut self, before: Option<&Rule>, rule: &Rule) -> Result<()> {
        if rule.flag {
            return Err(other("Exchange rules cannot flag mail"));
        }
        let answer = self.inbox_rules().await?;
        let doc = parse(&answer)?;
        let operation = match before {
            Some(before) => {
                let found = found(&doc, "Rule").find(|found| text(*found, "RuleId") == before.id);
                let found = found.ok_or_else(changed_elsewhere)?;
                let (on, stop) =
                    (text(found, "IsEnabled") != "false", path(found, &["Actions", "StopProcessingRules"]));
                let stop = stop.is_some_and(|stop| stop.text() == Some("true"));
                let xml = rule_xml(rule, Some(&before.id), priority(found), on, stop);
                format!("<t:SetRuleOperation>{xml}</t:SetRuleOperation>")
            }
            None => {
                let last = found(&doc, "Rule").map(priority).max().unwrap_or_default();
                format!(
                    "<t:CreateRuleOperation>{}</t:CreateRuleOperation>",
                    rule_xml(rule, None, last + 1, true, false)
                )
            }
        };
        self.update_rules(&operation).await
    }

    async fn delete_rule(&mut self, rule: &Rule) -> Result<()> {
        let id = escape(&rule.id);
        self.update_rules(&format!("<t:DeleteRuleOperation><t:RuleId>{id}</t:RuleId></t:DeleteRuleOperation>")).await
    }

    async fn swap_rules(&mut self, first: &Rule, second: &Rule) -> Result<()> {
        let answer = self.inbox_rules().await?;
        let doc = parse(&answer)?;
        let by_id =
            |id: &str| found(&doc, "Rule").find(|found| text(*found, "RuleId") == id).ok_or_else(changed_elsewhere);
        let (one, two) = (by_id(&first.id)?, by_id(&second.id)?);
        let set = |rule: Node, priority: i64| {
            format!("<t:SetRuleOperation>{}</t:SetRuleOperation>", reprinted(rule, priority))
        };
        self.update_rules(&(set(one, priority(two)) + &set(two, priority(one)))).await
    }
}

fn priority(rule: Node) -> i64 {
    text(rule, "Priority").trim().parse().unwrap_or(i64::MAX)
}

// A rule the editor can't fully show is locked: more strings, conditions, actions or exceptions than it has.
fn read_rule(rule: Node) -> Rule {
    let (conditions, actions) = (child(rule, "Conditions"), child(rule, "Actions"));
    let string = |name: &str| {
        let found = conditions.and_then(|conditions| path(conditions, &[name, "String"]));
        found.and_then(|found| found.text()).unwrap_or_default().to_string()
    };
    let yes = |part: Option<Node>, name: &str| part.is_some_and(|part| text(part, name) == "true");
    let more = |part: Option<Node>, shown: &[&str]| {
        part.is_some_and(|part| {
            elements(part).any(|found| !shown.contains(&found.tag_name().name()) || elements(found).count() > 1)
        })
    };
    let conditions_shown =
        ["ContainsRecipientStrings", "ContainsSenderStrings", "ContainsSubjectStrings", "HasAttachments"];
    let actions_shown = ["Delete", "ForwardToRecipients", "MarkAsRead", "MoveToFolder", "StopProcessingRules"];
    let folder = actions.and_then(|actions| path(actions, &["MoveToFolder", "FolderId"]));
    let forward = actions.and_then(|actions| path(actions, &["ForwardToRecipients", "Address"]));
    Rule {
        id: text(rule, "RuleId"),
        name: text(rule, "DisplayName"),
        from: string("ContainsSenderStrings"),
        to: string("ContainsRecipientStrings"),
        subject: string("ContainsSubjectStrings"),
        attachment: yes(conditions, "HasAttachments"),
        move_to: folder.and_then(|folder| folder.attribute("Id")).unwrap_or_default().into(),
        read: yes(actions, "MarkAsRead"),
        delete: yes(actions, "Delete"),
        flag: false,
        forward: forward.map(|address| text(address, "EmailAddress")).unwrap_or_default(),
        on: text(rule, "IsEnabled") != "false",
        locked: text(rule, "IsNotSupported") == "true"
            || more(conditions, &conditions_shown)
            || more(actions, &actions_shown)
            || child(rule, "Exceptions").is_some_and(|exceptions| elements(exceptions).next().is_some())
            || actions.and_then(|actions| child(actions, "MoveToFolder")).is_some_and(|_| folder.is_none()),
    }
}

// In the schema's order.
fn rule_xml(rule: &Rule, id: Option<&str>, priority: i64, on: bool, stop: bool) -> String {
    let some = |value: &str, written: &dyn Fn(String) -> String| {
        let value = value.trim();
        if value.is_empty() { String::new() } else { written(escape(value)) }
    };
    let strings =
        |name: &str, value: &str| some(value, &|value| format!("<t:{name}><t:String>{value}</t:String></t:{name}>"));
    let yes = |name: &str, on: bool| if on { format!("<t:{name}>true</t:{name}>") } else { String::new() };
    let conditions = [
        strings("ContainsRecipientStrings", &rule.to),
        strings("ContainsSenderStrings", &rule.from),
        strings("ContainsSubjectStrings", &rule.subject),
        yes("HasAttachments", rule.attachment),
    ]
    .concat();
    let actions = [
        yes("Delete", rule.delete),
        some(&rule.forward, &|address| {
            format!("<t:ForwardToRecipients><t:Address><t:EmailAddress>{address}</t:EmailAddress></t:Address></t:ForwardToRecipients>")
        }),
        yes("MarkAsRead", rule.read),
        some(&rule.move_to, &|id| format!(r#"<t:MoveToFolder><t:FolderId Id="{id}"/></t:MoveToFolder>"#)),
        yes("StopProcessingRules", stop),
    ]
    .concat();
    let id = id.map(|id| format!("<t:RuleId>{}</t:RuleId>", escape(id))).unwrap_or_default();
    let name = escape(Some(rule.name.trim()).filter(|name| !name.is_empty()).unwrap_or("Rule"));
    let conditions =
        if conditions.is_empty() { String::new() } else { format!("<t:Conditions>{conditions}</t:Conditions>") };
    format!(
        "<t:Rule>{id}<t:DisplayName>{name}</t:DisplayName><t:Priority>{priority}</t:Priority><t:IsEnabled>{on}</t:IsEnabled>{conditions}<t:Actions>{actions}</t:Actions></t:Rule>"
    )
}

// A rule as the server has it, all its parts kept, at another priority; its read-only states left out.
fn reprinted(node: Node, priority: i64) -> String {
    let name = node.tag_name().name();
    match name {
        "Priority" => return format!("<t:Priority>{priority}</t:Priority>"),
        "IsNotSupported" | "IsInError" => return String::new(),
        _ => {}
    }
    let attributes: String = node
        .attributes()
        .map(|attribute| format!(r#" {}="{}""#, attribute.name(), escape(attribute.value())))
        .collect();
    let inner: String = node
        .children()
        .map(|part| match part.is_element() {
            true => reprinted(part, priority),
            false => escape(part.text().unwrap_or_default()),
        })
        .collect();
    format!("<t:{name}{attributes}>{inner}</t:{name}>")
}

fn category_node<'a, 'i>(doc: &'a Document<'i>, name: &str) -> Option<Node<'a, 'i>> {
    let mut known = doc.descendants().filter(|node| node.tag_name().name() == "category");
    known.find(|node| node.attribute("name").is_some_and(|known| categories::same(known, name)))
}

fn read_categories(xml: &str) -> Result<Vec<Category>> {
    if xml.is_empty() {
        return Ok(Vec::new());
    }
    let doc = parse(xml)?;
    let known = doc.descendants().filter(|node| node.tag_name().name() == "category");
    let read = known.filter_map(|node| {
        // -1 is no colour.
        let color = node.attribute("color").and_then(|color| color.parse().ok());
        Some(Category { name: node.attribute("name")?.to_string(), color })
    });
    Ok(read.collect())
}

// Outlook's other notes on each category stay as they are.
fn with_category(xml: &str, category: &Category) -> Result<String> {
    let color = category.color.map_or("-1".to_string(), |color| color.to_string());
    let empty = r#"<?xml version="1.0"?><categories default="" xmlns="CategoryList.xsd"></categories>"#;
    let xml = if xml.is_empty() { empty } else { xml };
    let doc = parse(xml)?;
    if let Some(node) = category_node(&doc, &category.name) {
        let changed = match node.attribute_node("color") {
            Some(known) => (known.range_value(), color),
            None => (
                node.range().start + "<category".len()..node.range().start + "<category".len(),
                format!(r#" color="{color}""#),
            ),
        };
        return Ok(format!("{}{}{}", &xml[..changed.0.start], changed.1, &xml[changed.0.end..]));
    }
    let new = format!(
        r#"<category name="{}" color="{color}" keyboardShortcut="0" guid="{{{}}}"/>"#,
        escape(&category.name),
        guid(&category.name)
    );
    let root = doc.root_element().range();
    let whole = &xml[root.clone()];
    Ok(match whole.rfind("</") {
        Some(end) => format!("{}{new}{}", &xml[..root.start + end], &xml[root.start + end..]),
        // <categories …/>
        None => format!("{}>{new}</categories>{}", &xml[..root.end - 2], &xml[root.end..]),
    })
}

fn without_category(xml: &str, name: &str) -> Result<String> {
    if xml.is_empty() {
        return Err(other("this category is not in the server's list"));
    }
    let doc = parse(xml)?;
    Ok(match category_node(&doc, name) {
        Some(node) => format!("{}{}", &xml[..node.range().start], &xml[node.range().end..]),
        None => xml.to_string(),
    })
}

// Outlook wants one per category; from the name and the time.
fn guid(name: &str) -> String {
    use std::hash::{BuildHasher, RandomState};
    let [one, two] = [(); 2].map(|()| RandomState::new().hash_one(name));
    format!(
        "{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}",
        one >> 32,
        one & 0xFFFF,
        (one >> 16) & 0xFFF,
        two >> 52,
        two & 0xFFFF_FFFF_FFFF
    )
}

// EWS's out-of-office settings as the app's automatic reply: Known is "my contacts", None "my organisation".
fn read_oof(doc: &Document) -> Option<AutoReply> {
    let settings = found(doc, "OofSettings").next()?;
    let state = text(settings, "OofState");
    let audience = text(settings, "ExternalAudience");
    let duration = child(settings, "Duration");
    let at = |name: &str| duration.and_then(|duration| instant(&text(duration, name))).map(|at| at * 1000);
    let message = |name: &str| child(settings, name).map(|reply| text(reply, "Message")).unwrap_or_default();
    let outside = message("ExternalReply");
    let scheduled = state == "Scheduled";
    Some(AutoReply {
        on: state != "Disabled",
        subject: String::new(),
        text: mime::text_of_html(&outside),
        html: outside,
        inside: Some(message("InternalReply")),
        contacts_only: audience == "Known",
        domain_only: audience == "None",
        start: at("StartTime").filter(|_| scheduled),
        end: at("EndTime").filter(|_| scheduled),
    })
}

fn write_oof(reply: &AutoReply) -> String {
    // An open end lasts a year.
    let now = Utc::now().timestamp_millis();
    let start = reply.start.or(reply.end.map(|_| now));
    let period = start.map(|start| (start, reply.end.unwrap_or(start + 365 * 86_400_000)));
    let state = match (reply.on, period) {
        (false, _) => "Disabled",
        (true, None) => "Enabled",
        (true, Some(_)) => "Scheduled",
    };
    let audience = if reply.domain_only {
        "None"
    } else if reply.contacts_only {
        "Known"
    } else {
        "All"
    };
    // Exchange wants a window even when the reply is simply on.
    let (start, end) = period.unwrap_or((now, now + 86_400_000));
    let outside = escape(&reply.page());
    let inside = reply.inside.as_ref().map_or_else(|| outside.clone(), |inside| escape(inside));
    format!(
        "<t:UserOofSettings><t:OofState>{state}</t:OofState><t:ExternalAudience>{audience}</t:ExternalAudience><t:Duration><t:StartTime>{}</t:StartTime><t:EndTime>{}</t:EndTime></t:Duration><t:InternalReply><t:Message>{inside}</t:Message></t:InternalReply><t:ExternalReply><t:Message>{outside}</t:Message></t:ExternalReply></t:UserOofSettings>",
        ews_time(start / 1000, false),
        ews_time(end / 1000, false)
    )
}

// Busy spans from GetUserAvailability, in the UTC the request gave; none for a person the server could not tell about.
fn read_busy(doc: &Document, addresses: &[String]) -> Vec<Busy> {
    let answers = found(doc, "FreeBusyResponse");
    let spans = answers.map(|answer| {
        let failed =
            found_in(answer, "ResponseMessage").any(|message| message.attribute("ResponseClass") == Some("Error"));
        let events = found_in(answer, "CalendarEvent")
            .filter(|event| !matches!(text(*event, "BusyType").as_str(), "Free" | "NoData"));
        let utc = |text: String| {
            chrono::NaiveDateTime::parse_from_str(text.trim_end_matches('Z'), "%Y-%m-%dT%H:%M:%S")
                .ok()
                .map(|time| time.and_utc().timestamp())
        };
        let spans = events.filter_map(|event| Some((utc(text(event, "StartTime"))?, utc(text(event, "EndTime"))?)));
        (!failed).then(|| spans.collect())
    });
    addresses.iter().cloned().zip(spans.chain(std::iter::repeat(None))).collect()
}

fn found_in<'a, 'i>(node: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.descendants().filter(move |found| found.tag_name().name() == name)
}

impl CalendarBackend for EwsBackend {
    fn set_secret(&mut self, secret: String) {
        self.secret = Some(secret);
    }

    // The default calendar is among the folders, as are those people added.
    async fn calendars(&mut self) -> Result<Vec<Calendar>> {
        let rows = self.find_folders().await?;
        let calendars = rows.into_iter().filter(|row| row.class.starts_with("IPF.Appointment"));
        Ok(calendars.map(|row| Calendar { id: row.id, name: row.name, color: None, writable: true }).collect())
    }

    async fn events(&mut self, calendar: &str, start: i64, end: i64) -> Result<Vec<CalendarEvent>> {
        let (from, to) = (ews_time(start, false), ews_time(end, false));
        let body = format!(
            r#"<m:FindItem Traversal="Shallow"><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape><m:CalendarView MaxEntriesReturned="{MOST}" StartDate="{from}" EndDate="{to}"/><m:ParentFolderIds>{}</m:ParentFolderIds></m:FindItem>"#,
            folder(calendar)
        );
        let answer = self.call("FindItem", &body).await?;
        let ids: Vec<String> = listed(&parse(&answer)?).filter_map(|found| item_id(found).map(|(id, _)| id)).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // FindItem gives neither bodies nor attendees.
        let fields: String = EVENT.iter().map(|uri| format!(r#"<t:FieldURI FieldURI="{uri}"/>"#)).collect();
        let body = format!(
            "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:BodyType>Text</t:BodyType><t:AdditionalProperties>{fields}</t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
            items(&ids)
        );
        let answer = self.call("GetItem", &body).await?;
        let doc = parse(&answer)?;
        let mut events = Vec::new();
        let mut series: HashMap<String, (String, Vec<usize>)> = HashMap::new();
        for found in listed(&doc) {
            let Some(made) = event(calendar, found) else { continue };
            if made.repeat == Repeat::Other {
                let (_, members) = series.entry(text(found, "UID")).or_insert_with(|| (made.id.clone(), Vec::new()));
                members.push(events.len());
            }
            events.push(made);
        }
        // Each series' rule, from its master, so the editor can show and change it.
        if !series.is_empty() {
            let masters: String = series
                .values()
                .map(|(id, _)| format!(r#"<t:RecurringMasterItemId OccurrenceId="{}"/>"#, escape(id)))
                .collect();
            let body = format!(
                "<m:GetItem><m:ItemShape>{}</m:ItemShape><m:ItemIds>{masters}</m:ItemIds></m:GetItem>",
                shape("IdOnly", &["calendar:UID", "calendar:Recurrence"])
            );
            let answer = self.call("GetItem", &body).await?;
            for master in listed(&parse(&answer)?) {
                let (Some(recurrence), Some((_, members))) =
                    (child(master, "Recurrence"), series.get(&text(master, "UID")))
                else {
                    continue;
                };
                let (repeat, every, until) = rule_of(recurrence);
                for at in members {
                    (events[*at].repeat, events[*at].every, events[*at].until) = (repeat, every, until);
                }
            }
        }
        Ok(events)
    }

    async fn save_event(&mut self, before: Option<&CalendarEvent>, event: &CalendarEvent, series: bool) -> Result<()> {
        let Some(before) = before else {
            let fields: String = event_fields(None, event, true).into_iter().map(|(_, element)| element).collect();
            let invite = if event.attendees.is_empty() { "SendToNone" } else { "SendToAllAndSaveCopy" };
            let attributes = format!(r#"SendMeetingInvitations="{invite}""#);
            let created = format!("<t:CalendarItem>{fields}</t:CalendarItem>");
            return self.create(&attributes, &folder(&event.calendar), &created).await.map(drop);
        };
        let moved = before.calendar != event.calendar;
        let whole = before.repeats() && (series || moved);
        let mut target = match whole {
            true => format!(r#"<t:RecurringMasterItemId OccurrenceId="{}"/>"#, escape(&before.id)),
            false => item(&before.id, &before.version),
        };
        let mut fields = event_fields(Some(before), event, !whole);
        // The master itself, by its id and change key, which an update of its times needs.
        if whole {
            let body = format!(
                "<m:GetItem><m:ItemShape>{}</m:ItemShape><m:ItemIds>{target}</m:ItemIds></m:GetItem>",
                shape("IdOnly", &["calendar:Start", "calendar:End"])
            );
            let answer = self.call("GetItem", &body).await?;
            let doc = parse(&answer)?;
            if let Some(master) = listed(&doc).next() {
                let times = instant(&text(master, "Start")).zip(instant(&text(master, "End")));
                fields.extend(times.and_then(|times| series_fields(before, event, times)).into_iter().flatten());
                if let Some((id, version)) = item_id(master) {
                    target = item(&id, &version);
                }
            }
        }
        let sets: String = fields.into_iter().map(|(uri, element)| set_field(uri, "CalendarItem", &element)).collect();
        if !sets.is_empty() {
            let body = format!(
                r#"<m:UpdateItem ConflictResolution="AutoResolve" SendMeetingInvitationsOrCancellations="SendToChangedAndSaveCopy">{}</m:UpdateItem>"#,
                update(&target, &sets)
            );
            self.call("UpdateItem", &body).await?;
        }
        if !moved {
            return Ok(());
        }
        // The change key changed with the update.
        let target = if whole { target } else { item(&before.id, "") };
        self.move_items(&target, &folder(&event.calendar)).await
    }

    async fn delete_event(&mut self, event: &CalendarEvent, series: bool) -> Result<()> {
        let target = match series && event.repeats() {
            true => format!(r#"<t:RecurringMasterItemId OccurrenceId="{}"/>"#, escape(&event.id)),
            false => item(&event.id, ""),
        };
        self.delete_items(&target, "MoveToDeletedItems").await
    }

    // shortcut: colours are not kept; EWS has no calendar colour to write.
    async fn save_calendar(&mut self, before: Option<&Calendar>, calendar: &Calendar) -> Result<()> {
        match before {
            None => self.create_folder(&self.distinguished("calendar"), "CalendarFolder", &calendar.name).await,
            Some(before) if before.name != calendar.name => {
                self.rename_folder(&before.id, "CalendarFolder", &calendar.name).await
            }
            Some(_) => Ok(()),
        }
    }

    async fn delete_calendar(&mut self, calendar: &Calendar) -> Result<()> {
        self.delete_folder(&calendar.id).await
    }

    // shortcut: the default Tasks folder only, one page of it.
    async fn free_busy(&mut self, _: &Mailbox, addresses: &[String], start: i64, end: i64) -> Result<Vec<Busy>> {
        // UTC; Exchange refuses a zone whose two changes fall on the same day, so they differ, both without bias.
        let change = |month: u8| {
            format!(
                "<t:Bias>0</t:Bias><t:Time>02:00:00</t:Time><t:DayOrder>1</t:DayOrder><t:Month>{month}</t:Month><t:DayOfWeek>Sunday</t:DayOfWeek>"
            )
        };
        let (standard, daylight) = (change(10), change(4));
        let people: String = addresses
            .iter()
            .map(|address| format!("<t:MailboxData><t:Email><t:Address>{}</t:Address></t:Email><t:AttendeeType>Required</t:AttendeeType><t:ExcludeConflicts>false</t:ExcludeConflicts></t:MailboxData>", escape(address)))
            .collect();
        let at = |time: i64| ews_time(time, false).trim_end_matches('Z').to_string();
        let body = format!(
            "<m:GetUserAvailabilityRequest><t:TimeZone><t:Bias>0</t:Bias><t:StandardTime>{standard}</t:StandardTime><t:DaylightTime>{daylight}</t:DaylightTime></t:TimeZone><m:MailboxDataArray>{people}</m:MailboxDataArray><t:FreeBusyViewOptions><t:TimeWindow><t:StartTime>{}</t:StartTime><t:EndTime>{}</t:EndTime></t:TimeWindow><t:MergedFreeBusyIntervalInMinutes>30</t:MergedFreeBusyIntervalInMinutes><t:RequestedView>FreeBusy</t:RequestedView></t:FreeBusyViewOptions></m:GetUserAvailabilityRequest>",
            at(start),
            at(end)
        );
        let text = self.call("GetUserAvailability", &body).await?;
        Ok(read_busy(&parse(&text)?, addresses))
    }

    async fn tasks(&mut self) -> Result<sm_core::Tasks> {
        let body = format!(
            r#"<m:FindItem Traversal="Shallow"><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape><m:IndexedPageItemView MaxEntriesReturned="{MOST}" Offset="0" BasePoint="Beginning"/><m:ParentFolderIds>{}</m:ParentFolderIds></m:FindItem>"#,
            self.distinguished("tasks")
        );
        let text = self.call("FindItem", &body).await.map_err(unoffered)?;
        let ids: Vec<String> = listed(&parse(&text)?).filter_map(|found| item_id(found).map(|(id, _)| id)).collect();
        let list = TaskList { id: "tasks".into(), name: sm_core::t!("tasks.title") };
        if ids.is_empty() {
            return Ok((vec![list], Vec::new()));
        }
        // FindItem gives no bodies.
        let fields: String = TASK.iter().map(|uri| format!(r#"<t:FieldURI FieldURI="{uri}"/>"#)).collect();
        let body = format!(
            "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:BodyType>Text</t:BodyType><t:AdditionalProperties>{fields}</t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
            items(&ids)
        );
        let text = self.call("GetItem", &body).await?;
        let doc = parse(&text)?;
        let tasks = listed(&doc).filter(|node| node.tag_name().name() == "Task");
        let tasks = tasks.filter_map(|found| task(&list.id, found)).collect();
        Ok((vec![list], tasks))
    }

    async fn save_task(&mut self, before: Option<&Task>, task: &Task) -> Result<()> {
        let fields = task_fields(before, task);
        let Some(before) = before else {
            let fields: String = fields.into_iter().filter_map(|(_, element)| element).collect();
            return self
                .create("", &self.distinguished("tasks"), &format!("<t:Task>{fields}</t:Task>"))
                .await
                .map(drop);
        };
        let sets: String = fields
            .into_iter()
            .map(|(uri, element)| match element {
                Some(element) => set_field(uri, "Task", &element),
                None => format!(r#"<t:DeleteItemField><t:FieldURI FieldURI="{uri}"/></t:DeleteItemField>"#),
            })
            .collect();
        if sets.is_empty() {
            return Ok(());
        }
        let body = format!(
            r#"<m:UpdateItem ConflictResolution="NeverOverwrite">{}</m:UpdateItem>"#,
            update(&item(&before.id, &before.version), &sets)
        );
        self.call("UpdateItem", &body).await.map(drop)
    }

    async fn delete_task(&mut self, task: &Task) -> Result<()> {
        self.delete_items(&item(&task.id, ""), "MoveToDeletedItems").await
    }

    async fn notes(&mut self) -> Result<Vec<Note>> {
        let body = format!(
            r#"<m:FindItem Traversal="Shallow"><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape><m:IndexedPageItemView MaxEntriesReturned="{MOST}" Offset="0" BasePoint="Beginning"/><m:ParentFolderIds>{}</m:ParentFolderIds></m:FindItem>"#,
            self.distinguished("notes")
        );
        let text = self.call("FindItem", &body).await.map_err(unoffered)?;
        let ids: Vec<String> = listed(&parse(&text)?).filter_map(|found| item_id(found).map(|(id, _)| id)).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // FindItem gives no bodies.
        let fields: String = NOTE.iter().map(|uri| format!(r#"<t:FieldURI FieldURI="{uri}"/>"#)).collect();
        let body = format!(
            "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:BodyType>Text</t:BodyType><t:AdditionalProperties>{fields}</t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
            items(&ids)
        );
        let text = self.call("GetItem", &body).await?;
        Ok(listed(&parse(&text)?).filter_map(note).collect())
    }

    async fn save_note(&mut self, before: Option<&Note>, note: &Note) -> Result<()> {
        let fields = note_fields(note);
        let Some(before) = before else {
            let fields: String = fields.into_iter().map(|(_, element)| element).collect();
            let item = format!("<t:Message><t:ItemClass>IPM.StickyNote</t:ItemClass>{fields}</t:Message>");
            return self
                .create(r#"MessageDisposition="SaveOnly""#, &self.distinguished("notes"), &item)
                .await
                .map(drop);
        };
        let sets: String = fields.iter().map(|(uri, element)| set_field(uri, "Message", element)).collect();
        let body = format!(
            r#"<m:UpdateItem ConflictResolution="NeverOverwrite" MessageDisposition="SaveOnly">{}</m:UpdateItem>"#,
            update(&item(&before.id, &before.version), &sets)
        );
        self.call("UpdateItem", &body).await.map(drop)
    }

    async fn delete_note(&mut self, note: &Note) -> Result<()> {
        self.delete_items(&item(&note.id, ""), "MoveToDeletedItems").await
    }

    // Exchange put the invitation in the calendar; answering there tells the organizer.
    async fn standing(&mut self, invitation: &str, _: &str, _: &Mailbox) -> Result<Option<Standing>> {
        let text = self.invited(invitation).await?;
        let doc = parse(&text)?;
        let Some(event) = listed(&doc).next() else { return Ok(None) };
        let answer = match self::text(event, "MyResponseType").as_str() {
            "Accept" => Reply::Accepted,
            "Tentative" => Reply::Tentative,
            "Decline" => Reply::Declined,
            _ => Reply::Waiting,
        };
        // An attendee's copy names nobody else's answer.
        Ok(Some(Standing { answer, at: instant(&self::text(event, "AppointmentReplyTime")), attendees: Vec::new() }))
    }

    async fn answer_invitation(&mut self, invitation: &str, answer: Option<Reply>, _: &Mailbox) -> Result<bool> {
        let text = self.invited(invitation).await?;
        // Not in the calendar: the app mails the answer.
        let Some((id, version)) = listed(&parse(&text)?).find_map(item_id) else { return Ok(answer.is_some()) };
        let response = match answer {
            None => return self.delete_items(&item(&id, ""), "MoveToDeletedItems").await.map(|_| false),
            Some(Reply::Accepted) => "AcceptItem",
            Some(Reply::Tentative) => "TentativelyAcceptItem",
            Some(Reply::Declined | Reply::Waiting) => "DeclineItem",
        };
        let reference = format!(
            r#"<t:{response}><t:ReferenceItemId Id="{}" ChangeKey="{}"/></t:{response}>"#,
            escape(&id),
            escape(&version)
        );
        self.create(r#"MessageDisposition="SendAndSaveCopy""#, &self.distinguished("sentitems"), &reference).await?;
        Ok(false)
    }
}

impl ContactBackend for EwsBackend {
    fn set_secret(&mut self, secret: String) {
        self.secret = Some(secret);
    }

    // shortcut: the default contacts folder only; read other folders with FindFolder when people ask.
    async fn contacts(&mut self) -> Result<Vec<Contact>> {
        let body = format!(
            r#"<m:FindItem Traversal="Shallow"><m:ItemShape>{}</m:ItemShape><m:IndexedPageItemView MaxEntriesReturned="{MOST}" Offset="0" BasePoint="Beginning"/><m:ParentFolderIds>{}</m:ParentFolderIds></m:FindItem>"#,
            shape("IdOnly", &["contacts:DisplayName"]),
            self.distinguished("contacts")
        );
        let text = self.call("FindItem", &body).await?;
        let doc = parse(&text)?;
        let of = |kind: &str| -> Vec<String> {
            let found = listed(&doc).filter(|node| node.tag_name().name() == kind).filter_map(item_id);
            found.map(|(id, _)| item(&id, "")).collect()
        };
        let (ids, groups) = (of("Contact"), of("DistributionList"));
        // Their addresses and phones only in GetItem's whole items: FindItem, and grommunio's named fields, leave them out.
        let mut contacts = Vec::new();
        for batch in ids.chunks(100) {
            let body = format!(
                "<m:GetItem><m:ItemShape><t:BaseShape>AllProperties</t:BaseShape></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
                batch.concat()
            );
            let text = self.call("GetItem", &body).await?;
            let doc = parse(&text)?;
            contacts.extend(doc.descendants().filter(|node| node.tag_name().name() == "Contact").filter_map(contact));
        }
        for batch in groups.chunks(100) {
            let body = format!(
                "<m:GetItem><m:ItemShape>{}</m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
                shape("IdOnly", &["contacts:DisplayName", "distributionlist:Members"]),
                batch.concat()
            );
            let text = self.call("GetItem", &body).await?;
            let doc = parse(&text)?;
            contacts.extend(found(&doc, "DistributionList").filter_map(group));
        }
        contacts.sort_by_key(|contact| contact.name.to_lowercase());
        Ok(contacts)
    }

    async fn save_contact(&mut self, before: Option<&Contact>, contact: &Contact) -> Result<()> {
        if !contact.members.is_empty() || before.is_some_and(|before| !before.members.is_empty()) {
            let name = format!("<t:DisplayName>{}</t:DisplayName>", escape(&contact.name));
            let Some(before) = before.filter(|before| !before.id.is_empty()) else {
                let made = format!("<t:DistributionList>{name}{}</t:DistributionList>", members_xml(&contact.members));
                // grommunio has no distribution lists over EWS.
                return self.create("", &self.distinguished("contacts"), &made).await.map(drop).map_err(|error| {
                    match error {
                        Error::Other(reason) if reason.contains("E-3045") => {
                            other(sm_core::t!("contacts.group.unsupported"))
                        }
                        error => error,
                    }
                });
            };
            let mut sets = String::new();
            if before.name != contact.name {
                sets.push_str(&set_field("contacts:DisplayName", "DistributionList", &name));
            }
            if before.members != contact.members {
                sets.push_str(&set_field(
                    "distributionlist:Members",
                    "DistributionList",
                    &members_xml(&contact.members),
                ));
            }
            if sets.is_empty() {
                return Ok(());
            }
            let body = format!(
                r#"<m:UpdateItem ConflictResolution="AlwaysOverwrite">{}</m:UpdateItem>"#,
                update(&item(&before.id, &before.version), &sets)
            );
            return self.call("UpdateItem", &body).await.map(drop);
        }
        if contact.emails.len() > EMAIL_KEYS.len() || contact.phones.len() > PHONE_KEYS.len() {
            return Err(other(sm_core::t!("contacts.exchange.too_many")));
        }
        let Some(before) = before.filter(|before| !before.id.is_empty()) else {
            return self.create("", &self.distinguished("contacts"), &new_contact(contact)).await.map(drop);
        };
        let sets = contact_changes(before, contact);
        if sets.is_empty() {
            return Ok(());
        }
        let body = format!(
            r#"<m:UpdateItem ConflictResolution="NeverOverwrite">{}</m:UpdateItem>"#,
            update(&item(&before.id, &before.version), &sets)
        );
        self.call("UpdateItem", &body).await.map(drop)
    }

    async fn delete_contact(&mut self, contact: &Contact) -> Result<()> {
        self.delete_items(&item(&contact.id, ""), "MoveToDeletedItems").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_shared_mailbox_in_each_well_known_folder() {
        assert_eq!(distinguished_in("inbox", None), r#"<t:DistinguishedFolderId Id="inbox"/>"#);
        let shared = distinguished_in("inbox", Some("a&b@example.com"));
        assert!(
            shared.contains("<t:Mailbox><t:EmailAddress>a&amp;b@example.com</t:EmailAddress></t:Mailbox>"),
            "{shared}"
        );
    }

    const ENVELOPE: &str = r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><m:X xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages" xmlns:t="http://schemas.microsoft.com/exchange/services/2006/types">BODY</m:X></s:Body></s:Envelope>"#;

    fn wrapped(body: &str) -> String {
        ENVELOPE.replace("BODY", body)
    }

    #[test]
    fn finds_the_service() {
        assert_eq!(EwsSettings::service_url("mail.example.com"), "https://mail.example.com/EWS/Exchange.asmx");
        assert_eq!(EwsSettings::service_url("https://ex.org/ews/exchange.asmx/"), "https://ex.org/ews/exchange.asmx");
    }

    #[test]
    fn escapes_what_xml_would_read() {
        assert_eq!(escape(r#"Tom & "Jerry" <a@b.c> it's"#), "Tom &amp; &quot;Jerry&quot; &lt;a@b.c&gt; it&apos;s");
        let request = envelope(&format!("<t:Subject>{}</t:Subject>", escape("a < b & c")));
        let doc = Document::parse(&request).unwrap();
        assert_eq!(found(&doc, "Subject").next().unwrap().text(), Some("a < b & c"));
    }

    #[test]
    fn builds_the_folder_tree_without_hidden_or_other_folders() {
        let text = wrapped(
            r#"<m:RootFolder><t:Folders>
            <t:Folder><t:FolderId Id="w"/><t:ParentFolderId Id="root"/><t:FolderClass>IPF.Note</t:FolderClass><t:DisplayName>Work</t:DisplayName></t:Folder>
            <t:Folder><t:FolderId Id="i"/><t:ParentFolderId Id="root"/><t:FolderClass>IPF.Note</t:FolderClass><t:DisplayName>Inbox</t:DisplayName><t:TotalCount>5</t:TotalCount><t:UnreadCount>2</t:UnreadCount></t:Folder>
            <t:Folder><t:FolderId Id="p"/><t:ParentFolderId Id="w"/><t:DisplayName>Plans</t:DisplayName></t:Folder>
            <t:Folder><t:FolderId Id="h"/><t:ParentFolderId Id="root"/><t:FolderClass>IPF.Note</t:FolderClass><t:DisplayName>Sync</t:DisplayName><t:ExtendedProperty><t:ExtendedFieldURI PropertyTag="0x10f4" PropertyType="Boolean"/><t:Value>true</t:Value></t:ExtendedProperty></t:Folder>
            <t:CalendarFolder><t:FolderId Id="c"/><t:ParentFolderId Id="root"/><t:FolderClass>IPF.Appointment</t:FolderClass><t:DisplayName>Calendar</t:DisplayName></t:CalendarFolder>
            </t:Folders></m:RootFolder>"#,
        );
        let roles = HashMap::from([(FolderRole::Inbox, "i".to_string())]);
        let folders = tree(&rows(&parse(&text).unwrap()), "root", &roles);
        let names: Vec<&str> = folders.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(names, ["Inbox", "Work"]);
        assert_eq!((folders[0].role, folders[0].unread, folders[0].total), (Some(FolderRole::Inbox), 2, 5));
        assert_eq!(folders[1].children[0].id, "p");
    }

    #[test]
    fn reads_a_message_row() {
        let text = wrapped(
            r#"<m:RootFolder><t:Items><t:Message><t:ItemId Id="m1" ChangeKey="k"/><t:Subject>Plan &amp; more</t:Subject>
            <t:DateTimeReceived>2026-12-22T10:00:00Z</t:DateTimeReceived><t:HasAttachments>true</t:HasAttachments>
            <t:Categories><t:String>Work</t:String></t:Categories><t:Preview>The
            plan.</t:Preview><t:ConversationId Id="c1"/><t:Flag><t:FlagStatus>Flagged</t:FlagStatus></t:Flag>
            <t:IsRead>false</t:IsRead><t:From><t:Mailbox><t:Name>Ada</t:Name><t:EmailAddress>Ada@Example.com</t:EmailAddress></t:Mailbox></t:From>
            </t:Message></t:Items></m:RootFolder>"#,
        );
        let doc = parse(&text).unwrap();
        let row = listed(&doc).find_map(summary).unwrap();
        assert_eq!((row.id.as_str(), row.subject.as_str(), row.from.as_str()), ("m1", "Plan & more", "Ada"));
        assert_eq!(
            (row.from_address.as_str(), row.preview.as_str(), row.thread.as_str()),
            ("ada@example.com", "The plan.", "c1")
        );
        assert_eq!((row.unread, row.flagged, row.attachments, row.date), (true, true, true, 1_797_933_600));
        assert_eq!(row.categories, ["Work"]);
    }

    #[test]
    fn names_the_refusal() {
        let text = wrapped(
            r#"<m:ResponseMessages><m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>The item is gone.</m:MessageText><m:ResponseCode>ErrorItemNotFound</m:ResponseCode></m:GetItemResponseMessage></m:ResponseMessages>"#,
        );
        assert_eq!(refused(&parse(&text).unwrap()), Err(other("Exchange: The item is gone.")));
        let conflict = text.replace("ErrorItemNotFound", "ErrorIrresolvableConflict");
        assert_eq!(refused(&parse(&conflict).unwrap()), Err(changed_elsewhere()));
    }

    #[test]
    fn turns_search_words_into_aqs() {
        assert_eq!(
            aqs(r#"plan from:ada has:attachment after:2026-12-01 "big deal""#),
            r#""plan" AND "big deal" AND from:"ada" AND hasattachment:true AND received:>=2026-12-01"#
        );
    }

    #[test]
    fn writes_only_the_changed_event_fields() {
        let before = CalendarEvent { title: "Plan".into(), start: 100, end: 200, ..CalendarEvent::default() };
        let after = CalendarEvent { title: "Plan & do".into(), reminder: Some(15), ..before.clone() };
        let fields = event_fields(Some(&before), &after, true);
        let uris: Vec<&str> = fields.iter().map(|(uri, _)| *uri).collect();
        assert_eq!(uris, ["item:Subject", "item:ReminderIsSet", "item:ReminderMinutesBeforeStart"]);
        assert_eq!(fields[0].1, "<t:Subject>Plan &amp; do</t:Subject>");
        let new: Vec<&str> = event_fields(None, &after, true).iter().map(|(uri, _)| *uri).collect();
        assert!(new.contains(&"calendar:Start") && new.contains(&"calendar:End"));
    }

    #[test]
    fn reads_sticky_notes_only() {
        let doc = wrapped(
            r#"<m:GetItemResponse><m:ResponseMessages><m:GetItemResponseMessage><m:Items><t:Message><t:ItemId Id="n1" ChangeKey="k1"/><t:ItemClass>IPM.StickyNote</t:ItemClass><t:Body BodyType="Text">Shopping&#13;
milk &amp; bread
</t:Body><t:LastModifiedTime>2026-12-27T17:01:13Z</t:LastModifiedTime></t:Message><t:Message><t:ItemId Id="m1" ChangeKey="k2"/><t:ItemClass>IPM.Note</t:ItemClass></t:Message></m:Items></m:GetItemResponseMessage></m:ResponseMessages></m:GetItemResponse>"#,
        );
        let doc = parse(&doc).unwrap();
        let notes: Vec<Note> = listed(&doc).filter_map(note).collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(
            (notes[0].text.as_str(), notes[0].title(), notes[0].version.as_str()),
            ("Shopping\nmilk & bread", "Shopping", "k1")
        );
        assert_eq!(notes[0].modified, 1_798_390_873);
        assert!(note_fields(&notes[0])[0].1.contains("<t:Subject>Shopping</t:Subject>"));
    }

    #[test]
    fn reads_and_writes_tasks() {
        let xml = r#"<Task xmlns:t="t"><t:ItemId Id="T1" ChangeKey="K"/><t:Subject>Pay</t:Subject><t:Body>rent</t:Body><t:DueDate>2027-01-05T12:00:00Z</t:DueDate><t:Status>Completed</t:Status></Task>"#;
        let doc = Document::parse(xml).unwrap();
        let read = task("tasks", doc.root_element()).unwrap();
        assert_eq!(
            (read.title.as_str(), read.notes.as_str(), read.due.as_deref(), read.done),
            ("Pay", "rent", Some("2027-01-05"), true)
        );
        let undated = Task { due: None, done: false, ..read.clone() };
        let fields = task_fields(Some(&read), &undated);
        assert_eq!(fields, [("task:DueDate", None), ("task:Status", Some("<t:Status>NotStarted</t:Status>".into()))]);
        let new: Vec<&str> =
            task_fields(None, &Task { title: "New".into(), ..Task::default() }).iter().map(|(uri, _)| *uri).collect();
        assert_eq!(new, ["item:Subject", "task:Status"]);
    }

    #[test]
    fn changes_only_one_category_of_outlooks_list() {
        let xml = r#"<?xml version="1.0"?><categories default="Red" xmlns="CategoryList.xsd"><category name="R&amp;D" color="0" usageCount="7" guid="{A}"/><category name="Trip" guid="{B}"/></categories>"#;
        let named = |name: &str, color| Category { name: name.into(), color };
        let blue = with_category(xml, &named("r&d", Some(7))).unwrap();
        assert!(blue.contains(r#"<category name="R&amp;D" color="7" usageCount="7" guid="{A}"/>"#), "{blue}");
        let both = with_category(&blue, &named("Trip", Some(3))).unwrap();
        let more = with_category(&both, &named("<New>", None)).unwrap();
        let list = [named("R&D", Some(7)), named("Trip", Some(3)), named("<New>", None)];
        assert_eq!(read_categories(&more).unwrap(), list);
        assert_eq!(read_categories(&without_category(&more, "Trip").unwrap()).unwrap().len(), 2);
        let first = with_category("", &named("One", Some(1))).unwrap();
        assert_eq!(read_categories(&first).unwrap(), [named("One", Some(1))]);
        let closed = r#"<categories xmlns="CategoryList.xsd"/>"#;
        assert_eq!(read_categories(&with_category(closed, &list[0]).unwrap()).unwrap(), [list[0].clone()]);
        assert_eq!(read_categories("").unwrap(), []);
    }

    #[test]
    fn reads_and_writes_the_out_of_office_reply() {
        let answer = wrapped(
            r#"<m:ResponseMessage ResponseClass="Success"/><t:OofSettings><t:OofState>Scheduled</t:OofState><t:ExternalAudience>Known</t:ExternalAudience><t:Duration><t:StartTime>2027-01-04T08:00:00Z</t:StartTime><t:EndTime>2027-01-08T17:00:00Z</t:EndTime></t:Duration><t:InternalReply><t:Message>&lt;p&gt;Away &lt;b&gt;all&lt;/b&gt; week&lt;/p&gt;</t:Message></t:InternalReply><t:ExternalReply><t:Message>Away</t:Message></t:ExternalReply></t:OofSettings>"#,
        );
        let reply = read_oof(&parse(&answer).unwrap()).unwrap();
        assert!(reply.on && reply.contacts_only && !reply.domain_only);
        assert_eq!(
            (reply.text.as_str(), reply.start, reply.end),
            ("Away", Some(1_799_049_600_000), Some(1_799_427_600_000))
        );
        assert_eq!(reply.inside.as_deref(), Some("<p>Away <b>all</b> week</p>"));
        let dated = write_oof(&reply);
        assert!(dated.contains("<t:StartTime>2027-01-04T08:00:00Z</t:StartTime>"), "{dated}");
        let written = write_oof(&AutoReply { on: true, start: None, end: None, domain_only: true, ..reply });
        assert!(
            written.contains("<t:OofState>Enabled</t:OofState><t:ExternalAudience>None</t:ExternalAudience>"),
            "{written}"
        );
        assert!(
            written.contains("&lt;b&gt;all&lt;/b&gt;") && written.contains("<t:Message>Away</t:Message>"),
            "{written}"
        );
        assert!(write_oof(&AutoReply::default()).contains("<t:OofState>Disabled</t:OofState>"));
    }

    #[test]
    fn reads_who_is_busy_when() {
        let answer = wrapped(
            r#"<m:FreeBusyResponseArray><m:FreeBusyResponse><m:ResponseMessage ResponseClass="Success"/><m:FreeBusyView><t:CalendarEventArray><t:CalendarEvent><t:StartTime>2027-01-04T09:00:00</t:StartTime><t:EndTime>2027-01-04T10:00:00</t:EndTime><t:BusyType>Busy</t:BusyType></t:CalendarEvent><t:CalendarEvent><t:StartTime>2027-01-04T11:00:00</t:StartTime><t:EndTime>2027-01-04T12:00:00</t:EndTime><t:BusyType>Free</t:BusyType></t:CalendarEvent></t:CalendarEventArray></m:FreeBusyView></m:FreeBusyResponse><m:FreeBusyResponse><m:ResponseMessage ResponseClass="Error"><m:MessageText>No mailbox</m:MessageText></m:ResponseMessage></m:FreeBusyResponse></m:FreeBusyResponseArray>"#,
        );
        let people = ["ada@x.com".to_string(), "who@y.com".to_string(), "third@z.com".to_string()];
        let busy = read_busy(&parse(&answer).unwrap(), &people);
        assert_eq!(busy[0], ("ada@x.com".to_string(), Some(vec![(1_799_053_200, 1_799_056_800)])));
        assert_eq!((busy[1].1.clone(), busy[2].1.clone()), (None, None));
    }

    #[test]
    fn writes_contacts_into_exchanges_slots() {
        let ada = Contact {
            name: "Ada <W>".into(),
            emails: vec!["ada@x.com".into()],
            phones: vec!["+36 1".into(), "+36 2".into()],
            ..Contact::default()
        };
        let created = new_contact(&ada);
        assert!(created.starts_with("<t:Contact><t:FileAs>Ada &lt;W&gt;</t:FileAs>"), "{created}");
        assert!(created.contains(r#"<t:Entry Key="BusinessPhone">+36 2</t:Entry>"#), "{created}");
        let changed = Contact { emails: vec!["ada@y.com".into()], phones: vec!["+36 1".into()], ..ada.clone() };
        let sets = contact_changes(&ada, &changed);
        assert!(
            sets.contains(
                r#"FieldIndex="EmailAddress1"/><t:Contact><t:EmailAddresses><t:Entry Key="EmailAddress1">ada@y.com"#
            ),
            "{sets}"
        );
        assert!(
            sets.contains(
                r#"<t:DeleteItemField><t:IndexedFieldURI FieldURI="contacts:PhoneNumber" FieldIndex="BusinessPhone"/>"#
            ),
            "{sets}"
        );
        assert!(!sets.contains("MobilePhone") && !sets.contains("DisplayName"), "{sets}");
    }

    #[test]
    fn finds_a_meeting_by_its_uid() {
        let outlook = "040000008200E00074C5B7101A82E00807EA0C0F1234567800000000000000000000000000000000";
        let clean = clean_goid(outlook);
        assert_eq!((clean.len(), &clean[16..20]), (40, &[0, 0, 0, 0][..]));
        let other = clean_goid("abc@example.com");
        assert_eq!(&other[36..40], &28u32.to_le_bytes());
        assert!(other.ends_with(b"vCal-Uid\x01\0\0\0abc@example.com\0"));
    }

    #[test]
    fn reads_and_writes_a_contact_group() {
        let xml = r#"<DistributionList><ItemId Id="g1" ChangeKey="k"/><DisplayName>Team</DisplayName><Members><Member><Mailbox><Name>Ann</Name><EmailAddress>ann@x.com</EmailAddress></Mailbox></Member><Member><Mailbox><EmailAddress>bob@y.com</EmailAddress></Mailbox></Member></Members></DistributionList>"#;
        let doc = Document::parse(xml).unwrap();
        let team = group(doc.root_element()).unwrap();
        assert_eq!((team.id.as_str(), team.name.as_str(), team.members.len()), ("g1", "Team", 2));
        assert_eq!(team.members[1], Mailbox { name: String::new(), address: "bob@y.com".into() });
        let written = members_xml(&team.members);
        assert!(written.contains("<t:Name>Ann</t:Name><t:EmailAddress>ann@x.com</t:EmailAddress>"), "{written}");
    }

    #[test]
    fn reads_a_series_rule_and_moves_the_whole_series() {
        let rule = |xml: &str| {
            let doc = Document::parse(xml).unwrap();
            rule_of(doc.root_element())
        };
        let weekly = "<Recurrence><WeeklyRecurrence><Interval>2</Interval><DaysOfWeek>Tuesday</DaysOfWeek></WeeklyRecurrence><EndDateRecurrence><StartDate>2026-12-01+01:00</StartDate><EndDate>2027-03-01+01:00</EndDate></EndDateRecurrence></Recurrence>";
        assert_eq!(rule(weekly), (Repeat::Weekly, 2, NaiveDate::from_ymd_opt(2027, 3, 1)));
        let workdays = "<Recurrence><WeeklyRecurrence><Interval>1</Interval><DaysOfWeek>Monday Tuesday Wednesday Thursday Friday</DaysOfWeek></WeeklyRecurrence><NoEndRecurrence/></Recurrence>";
        assert_eq!(rule(workdays), (Repeat::Weekdays, 1, None));
        let counted =
            "<Recurrence><DailyRecurrence><Interval>1</Interval></DailyRecurrence><NumberedRecurrence/></Recurrence>";
        assert_eq!(rule(counted).0, Repeat::Other);
        let before = CalendarEvent { start: 10_000, end: 13_600, repeat: Repeat::Daily, ..CalendarEvent::default() };
        let later = CalendarEvent { start: 11_800, end: 15_400, ..before.clone() };
        let fields = series_fields(&before, &later, (1_000, 4_600)).unwrap();
        assert_eq!(fields[0].1, format!("<t:Start>{}</t:Start>", ews_time(2_800, false)));
        assert_eq!(fields.last().map(|(uri, _)| *uri), Some("calendar:Recurrence"));
        assert_eq!(series_fields(&before, &before, (1_000, 4_600)), None);
        let unknown = CalendarEvent { repeat: Repeat::Other, ..later };
        assert_eq!(series_fields(&before, &unknown, (1_000, 4_600)), None);
    }

    #[test]
    fn reads_and_writes_inbox_rules() {
        let rule = Rule {
            id: "AQ=".into(),
            name: "Bills & more".into(),
            from: "bank".into(),
            subject: "invoice".into(),
            attachment: true,
            move_to: "folder-1".into(),
            read: true,
            forward: "me@example.com".into(),
            on: true,
            ..Rule::default()
        };
        let wrap = |xml: String| format!(r#"<r xmlns:t="urn:t">{xml}</r>"#);
        let written = wrap(rule_xml(&rule, Some("AQ="), 3, true, true));
        let doc = Document::parse(&written).unwrap();
        let node = found(&doc, "Rule").next().unwrap();
        assert_eq!(read_rule(node), rule);
        assert_eq!(priority(node), 3);
        let swapped = wrap(reprinted(node, 7));
        let doc = Document::parse(&swapped).unwrap();
        let node = found(&doc, "Rule").next().unwrap();
        assert_eq!((priority(node), read_rule(node)), (7, rule));
        let more = r#"<Rule><Conditions><ContainsSubjectStrings><String>a</String><String>b</String></ContainsSubjectStrings></Conditions><Actions><MarkAsRead>true</MarkAsRead></Actions></Rule>"#;
        assert!(read_rule(Document::parse(more).unwrap().root_element()).locked);
        let category = r#"<Rule><Actions><AssignCategories><String>Red</String></AssignCategories></Actions></Rule>"#;
        assert!(read_rule(Document::parse(category).unwrap().root_element()).locked);
    }

    #[test]
    fn writes_the_rule_of_a_new_series() {
        let until = NaiveDate::from_ymd_opt(2027, 3, 1);
        let event = CalendarEvent { repeat: Repeat::Weekly, every: 2, until, ..CalendarEvent::default() };
        let rule = recurrence(&event).unwrap();
        assert!(
            rule.contains("<t:Interval>2</t:Interval>") && rule.contains("<t:EndDate>2027-03-01</t:EndDate>"),
            "{rule}"
        );
        let fields = event_fields(None, &event, true);
        assert_eq!(fields.last().map(|(uri, _)| *uri), Some("calendar:Recurrence"));
        let occurrence = CalendarEvent { repeat: Repeat::Other, ..event.clone() };
        assert!(event_fields(Some(&occurrence), &event, true).iter().all(|(uri, _)| *uri != "calendar:Recurrence"));
        // Thursday 23:00 in UTC, whatever day it is here.
        let late = CalendarEvent { start: Utc.with_ymd_and_hms(2026, 12, 31, 23, 0, 0).unwrap().timestamp(), ..event };
        let rule = recurrence(&late).unwrap();
        assert!(rule.contains(">Thursday<") && rule.contains("<t:StartDate>2026-12-31<"), "{rule}");
    }
}
