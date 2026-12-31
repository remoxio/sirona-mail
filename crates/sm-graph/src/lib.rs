use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use base64::Engine;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use reqwest::header::{AUTHORIZATION, CONTENT_RANGE, CONTENT_TYPE, IF_MATCH, RETRY_AFTER};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sm_core::categories::{self, Category};
use sm_core::wide_search::{Finds, search_each};
use sm_core::{
    Attendee, AutoReply, Busy, Calendar, CalendarBackend, CalendarEvent, Contact, ContactBackend, Error, Folder,
    FolderChange, FolderRole, Headers, Identity, MailBackend, Mailbox, MessageBody, MessageSummary, NewAttachment,
    Outgoing, Repeat, Reply, Respond, Result, Rule, ShowAs, Standing, Storage, Task, TaskList, changed_elsewhere,
    ics_uid, meeting_link, other, timed,
};

pub const GRAPH: &str = "https://graph.microsoft.com/v1.0";
// What a copy in another calendar takes over.
const COPIED: &str = "subject,body,location,start,end,isAllDay,recurrence,showAs,sensitivity,importance,categories,\
isReminderOn,reminderMinutesBeforeStart";
const EVENT_FIELDS: &str = "id,type,subject,location,start,end,isAllDay,isCancelled,body,organizer,attendees,onlineMeeting,onlineMeetingUrl,\
isReminderOn,reminderMinutesBeforeStart,showAs,sensitivity";
const FOLDER_FIELDS: &str = "id,displayName,childFolderCount,unreadItemCount,totalItemCount";
const MESSAGE_FIELDS: &str = "id,subject,from,receivedDateTime,bodyPreview,isRead,flag,hasAttachments,toRecipients,ccRecipients,conversationId,categories";
const PAGE: u32 = 250;
// Graph searches find at most 1,000.
const SEARCH_PAGES: usize = 4;
const RETRIES: usize = 3;
// Graph's most requests in one $batch.
const BATCH: usize = 20;
const MOST_WAIT: u64 = 30;
// Under 3 MB in one request; else chunks of n x 320 KiB.
const SMALL: usize = 3 * 1024 * 1024;
const PIECE: usize = 10 * 320 * 1024;
const UPLOAD_WAIT: Duration = Duration::from_secs(120);
// Graph pushes only to web servers, so poll.
const POLL: Duration = Duration::from_secs(2 * 60);
// Outlook's own order of its special folders.
const WELL_KNOWN: [(&str, Option<FolderRole>); 8] = [
    ("inbox", Some(FolderRole::Inbox)),
    ("junkemail", Some(FolderRole::Junk)),
    ("drafts", Some(FolderRole::Drafts)),
    ("sentitems", Some(FolderRole::Sent)),
    ("deleteditems", Some(FolderRole::Trash)),
    ("archive", Some(FolderRole::Archive)),
    ("outbox", None),
    ("syncissues", None),
];
type Boxed<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub struct GraphBackend {
    base: String,
    token: Option<String>,
    // Another's mailbox this sign-in opens: /users/{address} instead of /me.
    mailbox: Option<String>,
    client: std::result::Result<Client, String>,
}

impl Default for GraphBackend {
    fn default() -> Self {
        Self::at(GRAPH)
    }
}

#[derive(Deserialize)]
struct Page<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphFolder {
    id: String,
    display_name: String,
    #[serde(default)]
    child_folder_count: u32,
    #[serde(default)]
    unread_item_count: u32,
    #[serde(default)]
    total_item_count: u32,
}

#[derive(Default, Deserialize)]
struct Address {
    name: Option<String>,
    address: Option<String>,
}

fn mailboxes(list: Vec<Recipient>) -> Vec<Mailbox> {
    let entries = list.into_iter().map(|entry| entry.email_address);
    entries
        .filter_map(|entry| Some(Mailbox { address: entry.address?, name: entry.name.unwrap_or_default() }))
        .collect()
}

impl Address {
    fn shown(self) -> String {
        self.name.filter(|name| !name.trim().is_empty()).or(self.address).unwrap_or_default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recipient {
    #[serde(default)]
    email_address: Address,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphMessage {
    id: String,
    subject: Option<String>,
    from: Option<Recipient>,
    received_date_time: Option<String>,
    body_preview: Option<String>,
    is_read: Option<bool>,
    flag: Option<Flag>,
    #[serde(default)]
    has_attachments: bool,
    #[serde(default)]
    to_recipients: Vec<Recipient>,
    #[serde(default)]
    cc_recipients: Vec<Recipient>,
    #[serde(default)]
    conversation_id: String,
    #[serde(default)]
    categories: Vec<String>,
    // Only asked for by searches.
    #[serde(default)]
    parent_folder_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Flag {
    flag_status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    content_type: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullMessage {
    // eventMessageRequest and the like for meeting mail.
    #[serde(rename = "@odata.type", default)]
    kind: String,
    body: Body,
    #[serde(default)]
    body_preview: String,
    #[serde(default)]
    has_attachments: bool,
    from: Option<Recipient>,
    #[serde(default)]
    reply_to: Vec<Recipient>,
    #[serde(default)]
    to_recipients: Vec<Recipient>,
    #[serde(default)]
    cc_recipients: Vec<Recipient>,
    #[serde(default)]
    internet_message_id: String,
    #[serde(default)]
    internet_message_headers: Vec<NamedValue>,
    #[serde(default)]
    is_read_receipt_requested: bool,
}

#[derive(Deserialize)]
struct NamedValue {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftAttachment {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    is_inline: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentInfo {
    id: String,
    #[serde(default)]
    is_inline: bool,
    #[serde(default)]
    name: String,
    content_type: Option<String>,
    #[serde(default)]
    size: u64,
    #[serde(rename = "@odata.type", default)]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    content_id: Option<String>,
    content_type: Option<String>,
    content_bytes: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphCalendar {
    id: String,
    name: String,
    hex_color: Option<String>,
    color: Option<String>,
    can_edit: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct When {
    date_time: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphEvent {
    id: String,
    #[serde(rename = "@odata.etag", default)]
    etag: String,
    #[serde(rename = "type", default)]
    kind: String,
    subject: Option<String>,
    #[serde(default)]
    location: Location,
    start: When,
    end: When,
    #[serde(default)]
    is_all_day: bool,
    #[serde(default)]
    is_cancelled: bool,
    body: Option<Body>,
    organizer: Option<Recipient>,
    #[serde(default)]
    attendees: Vec<GraphAttendee>,
    online_meeting: Option<OnlineMeeting>,
    online_meeting_url: Option<String>,
    #[serde(default)]
    is_reminder_on: bool,
    reminder_minutes_before_start: Option<i64>,
    #[serde(default)]
    show_as: String,
    #[serde(default)]
    sensitivity: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Occurrence {
    series_master_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Master {
    id: String,
    #[serde(rename = "@odata.etag", default)]
    etag: String,
    start: When,
    #[serde(default)]
    is_all_day: bool,
    #[serde(default)]
    recurrence: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphAttendee {
    #[serde(default)]
    email_address: Address,
    status: Option<Status>,
}

#[derive(Deserialize)]
struct Status {
    response: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnlineMeeting {
    join_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphContact {
    id: String,
    display_name: Option<String>,
    company_name: Option<String>,
    #[serde(default)]
    email_addresses: Vec<Address>,
    #[serde(default)]
    business_phones: Vec<String>,
    #[serde(default)]
    home_phones: Vec<String>,
    mobile_phone: Option<String>,
    birthday: Option<String>,
    #[serde(rename = "@odata.etag", default)]
    etag: String,
}

#[derive(Deserialize)]
struct Batch {
    responses: Vec<BatchReply>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
}

#[derive(Deserialize)]
struct BatchReply {
    id: String,
    status: u16,
    #[serde(default)]
    body: Value,
    #[serde(default)]
    headers: Value,
}

// A path for a $batch request, which is relative to the version.
fn relative(segments: &[&str]) -> String {
    let mut url = Url::parse("https://graph/").expect("a valid address");
    url.path_segments_mut().expect("a base address").pop_if_empty().extend(segments);
    url.path().to_string()
}

fn summary(message: GraphMessage) -> MessageSummary {
    MessageSummary {
        id: message.id,
        from_address: message
            .from
            .as_ref()
            .and_then(|from| from.email_address.address.as_deref())
            .unwrap_or_default()
            .to_lowercase(),
        from: message.from.map(|from| from.email_address.shown()).unwrap_or_default(),
        subject: message.subject.unwrap_or_default(),
        date: message.received_date_time.as_deref().and_then(instant).unwrap_or_default(),
        preview: message.body_preview.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" "),
        unread: !message.is_read.unwrap_or(true),
        flagged: message.flag.is_some_and(|flag| flag.flag_status == "flagged"),
        attachments: message.has_attachments,
        categories: message.categories,
        to: message
            .to_recipients
            .iter()
            .chain(&message.cc_recipients)
            .filter_map(|to| to.email_address.address.as_deref())
            .map(str::to_lowercase)
            .collect(),
        thread: message.conversation_id,
    }
}

// ISO 8601, with or without a zone.
fn instant(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text).map(|time| time.timestamp()).ok().or_else(|| {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|time| time.and_utc().timestamp())
    })
}

// All-day: local midnight, rounded across zones.
fn day(text: &str) -> Option<i64> {
    let date: NaiveDate = DateTime::<Utc>::from_timestamp(instant(text)? + 12 * 3600, 0)?.date_naive();
    Some(Local.from_local_datetime(&date.and_hms_opt(0, 0, 0)?).earliest()?.timestamp())
}

fn event(calendar: &str, event: GraphEvent) -> Option<CalendarEvent> {
    if event.is_cancelled {
        return None;
    }
    let (start, end) = match event.is_all_day {
        true => (day(&event.start.date_time)?, day(&event.end.date_time)?),
        false => (instant(&event.start.date_time)?, instant(&event.end.date_time)?),
    };
    let person = |address: Address| Some(Mailbox { address: address.address?, name: address.name.unwrap_or_default() });
    let attendees = event.attendees.into_iter().filter_map(|attendee| {
        let reply = match attendee.status.and_then(|status| status.response).as_deref() {
            Some("accepted" | "organizer") => Reply::Accepted,
            Some("tentativelyAccepted") => Reply::Tentative,
            Some("declined") => Reply::Declined,
            _ => Reply::Waiting,
        };
        Some(Attendee { mailbox: person(attendee.email_address)?, reply })
    });
    let location = event.location.display_name.unwrap_or_default();
    let notes = event.body.map(|body| body.content.trim().to_string()).unwrap_or_default();
    let join = event.online_meeting.and_then(|meeting| meeting.join_url).or(event.online_meeting_url);
    // shortcut: Outlook's zone is not read back (Windows names), so its events show the computer's.
    Some(CalendarEvent {
        id: event.id,
        calendar: calendar.into(),
        zone: None,
        title: event.subject.unwrap_or_default(),
        start,
        end,
        all_day: event.is_all_day,
        // shortcut: only the series itself tells its rule; fetch it when the editor should show it.
        repeat: match event.kind.as_str() {
            "occurrence" | "exception" => Repeat::Other,
            _ => Repeat::Never,
        },
        organizer: event.organizer.and_then(|organizer| person(organizer.email_address)),
        attendees: attendees.collect(),
        show_as: match event.show_as.as_str() {
            "free" => ShowAs::Free,
            "tentative" => ShowAs::Tentative,
            "oof" => ShowAs::Away,
            _ => ShowAs::Busy,
        },
        private: matches!(event.sensitivity.as_str(), "private" | "confidential"),
        join: join.or_else(|| meeting_link([location.as_str(), notes.as_str()])),
        location,
        notes,
        reminder: event.reminder_minutes_before_start.filter(|_| event.is_reminder_on),
        version: event.etag,
        every: 1,
        until: None,
    })
}

// Times on the event's clock, so Outlook keeps its zone; all-day ones at local midnight.
fn graph_time(time: i64, all_day: bool, zone: Option<&str>) -> Value {
    let local = Local.timestamp_opt(time, 0).earliest();
    let shown = match (all_day, zone) {
        (true, _) => local.map(|time| time.date_naive().and_time(NaiveTime::MIN)),
        (false, Some(zone)) => Some(sm_core::dates::wall(time, Some(zone))),
        (false, None) => DateTime::from_timestamp(time, 0).map(|time| time.naive_utc()),
    };
    let shown = shown.map(|time| time.format("%Y-%m-%dT%H:%M:%S").to_string());
    json!({ "dateTime": shown, "timeZone": zone.unwrap_or("UTC") })
}

// Only what differs from `before`, so the rest (an HTML body, the zone) stays as Outlook keeps it.
fn event_changes(before: Option<&CalendarEvent>, event: &CalendarEvent, zone: Option<&str>) -> Value {
    let changed =
        |field: fn(&CalendarEvent) -> (&str, i64, i64, bool)| before.is_none_or(|before| field(before) != field(event));
    let mut body = serde_json::Map::new();
    if changed(|event| (&event.title, 0, 0, false)) {
        body.insert("subject".into(), json!(event.title));
    }
    if changed(|event| (&event.location, 0, 0, false)) {
        body.insert("location".into(), json!({ "displayName": event.location }));
    }
    if changed(|event| (&event.notes, 0, 0, false)) {
        body.insert("body".into(), json!({ "contentType": "text", "content": event.notes }));
    }
    if before.is_none_or(|before| before.show_as != event.show_as) {
        let shown = match event.show_as {
            ShowAs::Busy => "busy",
            ShowAs::Free => "free",
            ShowAs::Tentative => "tentative",
            ShowAs::Away => "oof",
        };
        body.insert("showAs".into(), json!(shown));
    }
    if before.map_or(!event.attendees.is_empty(), |before| before.attendees != event.attendees) {
        let attendees: Vec<Value> = event
            .attendees
            .iter()
            .map(|attendee| {
                let (name, address) = (&attendee.mailbox.name, &attendee.mailbox.address);
                json!({ "emailAddress": { "address": address, "name": name }, "type": "required" })
            })
            .collect();
        body.insert("attendees".into(), json!(attendees));
    }
    if before.is_none_or(|before| before.private != event.private) {
        body.insert("sensitivity".into(), json!(if event.private { "private" } else { "normal" }));
    }
    if changed(|event| ("", event.start, event.end, event.all_day)) {
        body.insert("isAllDay".into(), json!(event.all_day));
        body.insert("start".into(), graph_time(event.start, event.all_day, zone));
        body.insert("end".into(), graph_time(event.end, event.all_day, zone));
    }
    if before.map_or(event.reminder.is_some(), |before| before.reminder != event.reminder) {
        body.insert("isReminderOn".into(), json!(event.reminder.is_some()));
        if let Some(minutes) = event.reminder {
            body.insert("reminderMinutesBeforeStart".into(), json!(minutes));
        }
    }
    if before.map_or(event.repeats(), |before| !before.same_rule(event)) && event.repeat != Repeat::Other {
        body.insert("recurrence".into(), recurrence(event, event.start));
    }
    Value::Object(body)
}

fn local(time: i64) -> Option<NaiveDateTime> {
    Local.timestamp_opt(time, 0).earliest().map(|time| time.naive_local())
}

// Null for none, which ends a series.
fn recurrence(event: &CalendarEvent, start: i64) -> Value {
    const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    let Some(day) = local(start).map(|time| time.date()) else { return Value::Null };
    let interval = event.every.max(1);
    let pattern = match event.repeat {
        Repeat::Never | Repeat::Other => return Value::Null,
        Repeat::Daily => json!({ "type": "daily", "interval": interval }),
        Repeat::Weekdays => json!({ "type": "weekly", "interval": interval, "daysOfWeek": DAYS[..5] }),
        Repeat::Weekly => json!({
            "type": "weekly", "interval": interval, "daysOfWeek": [DAYS[day.weekday().num_days_from_monday() as usize]]
        }),
        Repeat::Monthly => json!({ "type": "absoluteMonthly", "interval": interval, "dayOfMonth": day.day() }),
        Repeat::Yearly => {
            json!({ "type": "absoluteYearly", "interval": interval, "dayOfMonth": day.day(), "month": day.month() })
        }
    };
    let start = day.format("%Y-%m-%d").to_string();
    let range = match event.until {
        Some(last) => json!({ "type": "endDate", "startDate": start, "endDate": last.format("%Y-%m-%d").to_string() }),
        None => json!({ "type": "noEnd", "startDate": start }),
    };
    json!({ "pattern": pattern, "range": range })
}

// A rule kept as Graph gave it, moved by `days`: its weekdays go with it, a day of the month or year
// becomes `first`'s.
fn shift_pattern(pattern: &mut Value, days: i64, first: NaiveDate) {
    const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    if let Some(weekdays) = pattern["daysOfWeek"].as_array_mut() {
        for weekday in weekdays {
            if let Some(at) =
                weekday.as_str().and_then(|name| DAYS.iter().position(|day| day.eq_ignore_ascii_case(name)))
            {
                *weekday = json!(DAYS[(at as i64 + days).rem_euclid(7) as usize]);
            }
        }
    }
    match pattern["type"].as_str() {
        Some("absoluteMonthly") => pattern["dayOfMonth"] = json!(first.day()),
        Some("absoluteYearly") => {
            pattern["dayOfMonth"] = json!(first.day());
            pattern["month"] = json!(first.month());
        }
        Some("relativeYearly") => pattern["month"] = json!(first.month()),
        _ => {}
    }
}

// All of a series: it moves as the shown event did, in local time, its rule's first day with it.
fn series_changes(
    changes: &mut Value,
    master: &Master,
    before: &CalendarEvent,
    event: &CalendarEvent,
    zone: Option<&str>,
) -> Result<()> {
    let first = match master.is_all_day {
        true => day(&master.start.date_time),
        false => instant(&master.start.date_time),
    };
    let times = (before.start, before.end, before.all_day) != (event.start, event.end, event.all_day);
    let shift = local(event.start).zip(local(before.start)).map(|(to, from)| to - from);
    let start = first.and_then(local).zip(shift).and_then(|(first, shift)| {
        Local.from_local_datetime(&(first + if times { shift } else { Default::default() })).earliest()
    });
    let start = start.ok_or_else(|| other("the series' start could not be read"))?.timestamp();
    if times {
        changes["start"] = graph_time(start, event.all_day, zone);
        changes["end"] = graph_time(start + (event.end - event.start), event.all_day, zone);
        if event.repeat == Repeat::Other && master.recurrence.is_object() {
            let mut rule = master.recurrence.clone();
            let first = local(start).map(|time| time.date());
            rule["range"]["startDate"] = json!(first.map(|day| day.format("%Y-%m-%d").to_string()));
            let days =
                local(event.start).zip(local(before.start)).map(|(to, from)| (to.date() - from.date()).num_days());
            if let (Some(first), Some(days)) = (first, days) {
                shift_pattern(&mut rule["pattern"], days, first);
            }
            changes["recurrence"] = rule;
        }
    }
    if event.repeat != Repeat::Other && (times || !before.same_rule(event)) {
        changes["recurrence"] = recurrence(event, start);
    }
    Ok(())
}

// Only over the version read; none when Graph gave none.
fn guarded(request: RequestBuilder, version: &str) -> RequestBuilder {
    match version.is_empty() {
        true => request,
        false => request.header(IF_MATCH, version),
    }
}

// Fallback when a calendar has no hex colour.
fn color(calendar: &GraphCalendar) -> Option<u32> {
    let hex = calendar.hex_color.as_deref().and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok());
    let preset = calendar.color.as_deref();
    hex.or_else(|| sm_core::CALENDAR_COLORS.iter().find(|(name, _)| Some(*name) == preset).map(|(_, rgb)| *rgb))
}

// The preset nearest to `rgb`.
fn preset(rgb: u32) -> &'static str {
    let channels = |rgb: u32| [rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255].map(|channel| channel as i32);
    let distance = |other: u32| channels(rgb).iter().zip(channels(other)).map(|(a, b)| (a - b).pow(2)).sum::<i32>();
    sm_core::CALENDAR_COLORS.iter().min_by_key(|(_, other)| distance(*other)).map_or("auto", |(name, _)| name)
}

fn contact(contact: GraphContact) -> Contact {
    let emails: Vec<String> = contact.email_addresses.into_iter().filter_map(|address| address.address).collect();
    let phones = contact.mobile_phone.into_iter().chain(contact.business_phones).chain(contact.home_phones);
    Contact {
        id: contact.id,
        name: contact
            .display_name
            .filter(|name| !name.trim().is_empty())
            .or_else(|| emails.first().cloned())
            .unwrap_or_default(),
        organization: contact.company_name.unwrap_or_default(),
        emails,
        phones: phones.filter(|phone| !phone.trim().is_empty()).collect(),
        version: contact.etag,
        // Fetched apart, by `photos`.
        photo: Vec::new(),
        members: Vec::new(),
        book: String::new(),
        birthday: contact.birthday.map(|day| sm_core::birthdays::from_utc(&day)).unwrap_or_default(),
    }
}

const RULES: [&str; 4] = ["me", "mailFolders", "inbox", "messageRules"];
const CATEGORIES: [&str; 3] = ["me", "outlook", "masterCategories"];
type RuleText = fn(&Rule) -> &String;
const RULE_CONDITIONS: [(&str, RuleText); 3] = [
    ("senderContains", |rule| &rule.from),
    ("recipientContains", |rule| &rule.to),
    ("subjectContains", |rule| &rule.subject),
];

fn set(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Array(items) => !items.is_empty(),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

// Conditions, actions or exceptions this app does not show lock the rule.
fn rule(found: &Value) -> Rule {
    let (conditions, actions) = (&found["conditions"], &found["actions"]);
    let first = |key: &str| conditions[key][0].as_str().unwrap_or_default().to_string();
    let more = |object: &Value, shown: &[&str]| {
        object.as_object().is_some_and(|fields| {
            fields.iter().any(|(key, value)| {
                set(value) && (!shown.contains(&key.as_str()) || value.as_array().is_some_and(|items| items.len() > 1))
            })
        })
    };
    let mut condition_keys = RULE_CONDITIONS.map(|(key, _)| key).to_vec();
    condition_keys.push("hasAttachments");
    let forward = actions["forwardTo"][0]["emailAddress"]["address"].as_str().unwrap_or_default();
    Rule {
        id: found["id"].as_str().unwrap_or_default().into(),
        name: found["displayName"].as_str().unwrap_or_default().into(),
        from: first("senderContains"),
        to: first("recipientContains"),
        subject: first("subjectContains"),
        move_to: actions["moveToFolder"].as_str().unwrap_or_default().into(),
        read: actions["markAsRead"] == true,
        delete: actions["delete"] == true,
        attachment: conditions["hasAttachments"] == true,
        forward: forward.into(),
        flag: false,
        on: found["isEnabled"] != false,
        locked: more(conditions, &condition_keys)
            || more(actions, &["moveToFolder", "markAsRead", "delete", "stopProcessingRules", "forwardTo"])
            || more(&found["exceptions"], &[]),
    }
}

// Into what the server has, so parts not shown stay.
fn rule_changes(mut found: Value, rule: &Rule) -> Value {
    let name = Some(rule.name.trim()).filter(|name| !name.is_empty()).unwrap_or("Rule");
    let mut put = |part: &str, key: &str, value: Option<Value>| {
        if !found[part].is_object() {
            found[part] = json!({});
        }
        let fields = found[part].as_object_mut().expect("made an object above");
        match value {
            Some(value) => fields.insert(key.into(), value),
            None => fields.remove(key),
        };
    };
    for (key, text) in RULE_CONDITIONS {
        let text = text(rule).trim();
        put("conditions", key, (!text.is_empty()).then(|| json!([text])));
    }
    put("actions", "moveToFolder", (!rule.move_to.is_empty()).then(|| rule.move_to.clone().into()));
    put("actions", "markAsRead", rule.read.then_some(true.into()));
    put("actions", "delete", rule.delete.then_some(true.into()));
    put("conditions", "hasAttachments", rule.attachment.then_some(true.into()));
    let forward = rule.forward.trim();
    put("actions", "forwardTo", (!forward.is_empty()).then(|| json!([{ "emailAddress": { "address": forward } }])));
    json!({ "displayName": name, "conditions": found["conditions"], "actions": found["actions"] })
}

// What changed since `before`; changed phones all become business phones.
fn contact_changes(before: Option<&Contact>, contact: &Contact) -> Value {
    let mut changes = serde_json::Map::new();
    let name = contact.name.trim();
    if before.is_none_or(|before| before.name != contact.name) {
        let (given, family) = name.rsplit_once(' ').unwrap_or((name, ""));
        changes.insert("displayName".into(), name.into());
        changes.insert("givenName".into(), given.into());
        changes.insert("surname".into(), family.into());
    }
    if before.is_none_or(|before| before.organization != contact.organization) {
        changes.insert("companyName".into(), contact.organization.trim().into());
    }
    if before.is_none_or(|before| before.emails != contact.emails) {
        let emails: Vec<Value> =
            contact.emails.iter().map(|email| serde_json::json!({ "address": email, "name": name })).collect();
        changes.insert("emailAddresses".into(), emails.into());
    }
    if before.is_none_or(|before| before.phones != contact.phones) {
        changes.insert("businessPhones".into(), contact.phones.clone().into());
        changes.insert("homePhones".into(), Vec::<String>::new().into());
        changes.insert("mobilePhone".into(), Value::Null);
    }
    Value::Object(changes)
}

fn sort(folders: &mut [Folder]) {
    let order = |folder: &Folder| {
        WELL_KNOWN.iter().position(|(_, role)| role.is_some() && *role == folder.role).unwrap_or(usize::MAX)
    };
    folders.sort_by_cached_key(|folder| (order(folder), folder.name.to_lowercase()));
}

// A quote would end the KQL phrase.
// KQL has no read or flag terms; the engine checks those on the results.
fn kql(query: &str) -> String {
    let query = sm_core::search::parse(query);
    let clean = |text: &str| text.replace(['"', '\\'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let mut parts: Vec<String> = query.words.iter().map(|word| clean(word)).collect();
    let fields = [("from", &query.from), ("to", &query.to), ("subject", &query.subject)];
    for (name, list) in fields {
        parts.extend(list.iter().map(|value| format!("{name}:{}", clean(value))));
    }
    parts.extend(query.attachment.then(|| "hasattachments:true".to_string()));
    parts.extend(query.after.map(|day| format!("received>={day}")));
    parts.extend(query.before.map(|day| format!("received<{day}")));
    format!("\"{}\"", parts.join(" "))
}

impl GraphBackend {
    pub fn at(base: impl Into<String>) -> Self {
        let client = Client::builder().timeout(Duration::from_secs(30)).build().map_err(|error| error.to_string());
        Self { base: base.into(), token: None, mailbox: None, client }
    }

    pub fn shared(mailbox: Option<String>) -> Self {
        Self { mailbox, ..Self::default() }
    }

    fn mine<'a>(&'a self, segments: &[&'a str]) -> Vec<&'a str> {
        match (segments.first(), &self.mailbox) {
            (Some(&"me"), Some(mailbox)) => {
                ["users", mailbox.as_str()].into_iter().chain(segments[1..].iter().copied()).collect()
            }
            _ => segments.to_vec(),
        }
    }

    // Each with its id.
    async fn master_categories(&self) -> Result<Vec<(String, Category)>> {
        let page: Page<Value> = self.get(self.url(&CATEGORIES, &[("$top", "999")])?, None).await?;
        let read = |found: &Value| {
            let color = found["color"].as_str().and_then(|color| color.strip_prefix("preset")?.parse().ok());
            let name = found["displayName"].as_str()?.to_string();
            Some((found["id"].as_str()?.to_string(), Category { name, color }))
        };
        Ok(page.value.iter().filter_map(read).collect())
    }

    fn url(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<Url> {
        let mut url = Url::parse(&self.base).map_err(other)?;
        url.path_segments_mut().map_err(|_| other("the Graph address cannot take a path"))?.extend(self.mine(segments));
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    fn request(&self, method: Method, url: Url) -> Result<RequestBuilder> {
        let client = self.client.as_ref().map_err(other)?;
        let token = self.token.as_deref().ok_or(Error::Auth(None))?;
        Ok(client.request(method, url).header(AUTHORIZATION, format!("Bearer {token}")))
    }

    // 401: new token; 429/503: wait as told, a few times.
    async fn call(&self, build: impl Fn() -> Result<RequestBuilder>) -> Result<Response> {
        for attempt in 0.. {
            let (client, request) = build()?.build_split();
            let request = request.map_err(other)?;
            let (method, path) = (request.method().clone(), request.url().path().to_string());
            let guarded = request.headers().contains_key(IF_MATCH);
            let sent = timed(|| format!("graph {method} {path}"), client.execute(request)).await;
            let response = sent.map_err(|error| match error.is_connect() || error.is_timeout() {
                true => Error::Offline(error.to_string()),
                false => other(error),
            })?;
            let status = response.status();
            if status.is_success() || (status == StatusCode::NOT_FOUND && method == Method::DELETE) {
                return Ok(response);
            }
            if guarded
                && [StatusCode::NOT_FOUND, StatusCode::CONFLICT, StatusCode::PRECONDITION_FAILED].contains(&status)
            {
                return Err(changed_elsewhere());
            }
            let throttled = matches!(status, StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE);
            if throttled && attempt < RETRIES {
                let wait = response.headers().get(RETRY_AFTER).and_then(|value| value.to_str().ok()?.parse().ok());
                tokio::time::sleep(Duration::from_secs(wait.unwrap_or(2).min(MOST_WAIT))).await;
                continue;
            }
            let text = response.text().await.unwrap_or_default();
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|reply| reply["error"]["message"].as_str().map(str::to_string))
                .unwrap_or_else(|| status.to_string());
            return Err(match status {
                StatusCode::UNAUTHORIZED => Error::Auth(None),
                // Signed in before rules needed MailboxSettings.ReadWrite.
                StatusCode::FORBIDDEN if path.contains("/messageRules") => {
                    Error::Auth(Some("Sign in with Microsoft again to let Sirona Mail change Outlook's rules".into()))
                }
                StatusCode::FORBIDDEN if path.ends_with("/me/people") => {
                    Error::Auth(Some("Sign in with Microsoft again to let Sirona Mail search the directory".into()))
                }
                // Signed in before tasks needed Tasks.ReadWrite.
                StatusCode::FORBIDDEN if path.contains("/todo/") => {
                    Error::Auth(Some("Sign in with Microsoft again to let Sirona Mail see your To Do tasks".into()))
                }
                _ => other(format!("Microsoft Graph: {message}")),
            });
        }
        unreachable!("the loop returns")
    }

    // The series an event of it belongs to.
    async fn master(&self, id: &str) -> Result<Master> {
        let url = self.url(&["me", "events", id], &[("$select", "seriesMasterId")])?;
        let occurrence: Occurrence = self.get(url, None).await?;
        let master = occurrence.series_master_id.ok_or_else(changed_elsewhere)?;
        let url = self.url(&["me", "events", &master], &[("$select", "id,start,isAllDay,recurrence")])?;
        self.get(url, Some(r#"outlook.timezone="UTC""#)).await
    }

    // shortcut: the top-level folders beside Contacts only, not folders inside them.
    async fn contact_folders(&self) -> Result<Vec<(String, String)>> {
        let url = self.url(&["me", "contactFolders"], &[("$select", "id,displayName"), ("$top", "999")])?;
        let found: Vec<Value> = self.pages(url, None).await?;
        let folder =
            |found: &Value| Some((found["id"].as_str()?.to_string(), found["displayName"].as_str()?.to_string()));
        Ok(found.iter().filter_map(folder).collect())
    }

    // shortcut: Graph takes no contact photo away; an emptied picture stays on the server.
    async fn put_photo(&self, contact: &str, photo: &[u8]) -> Result<()> {
        let Some(kind) = sm_core::preview::picture_kind(photo) else { return Ok(()) };
        let url = self.url(&["me", "contacts", contact, "photo", "$value"], &[])?;
        self.call(|| {
            let request = self.request(Method::PUT, url.clone())?.header(CONTENT_TYPE, format!("image/{kind}"));
            Ok(request.body(photo.to_vec()))
        })
        .await
        .map(drop)
    }

    async fn post(&self, segments: &[&str], body: String) -> Result<Value> {
        let url = self.url(segments, &[])?;
        let response = self
            .call(|| {
                let request = self.request(Method::POST, url.clone())?.header(CONTENT_TYPE, "application/json");
                Ok(request.timeout(UPLOAD_WAIT).body(body.clone()))
            })
            .await?;
        let text = response.text().await.map_err(other)?;
        Ok(serde_json::from_str(&text).unwrap_or_default())
    }

    async fn attach(&self, draft: &str, file: &NewAttachment, inline: bool) -> Result<()> {
        let attachments = ["me", "messages", draft, "attachments"];
        if file.data.len() < SMALL {
            let bytes = base64::engine::general_purpose::STANDARD.encode(&file.data);
            let body = json!({
                "@odata.type": "#microsoft.graph.fileAttachment",
                "name": file.name,
                "contentType": file.mime,
                "contentBytes": bytes,
                "isInline": inline,
                "contentId": sm_core::rich::picture_id(&file.name),
            });
            return self.post(&attachments, body.to_string()).await.map(drop);
        }
        let item = json!({ "AttachmentItem": {
            "attachmentType": "file", "name": file.name, "size": file.data.len(), "contentType": file.mime,
            "isInline": inline, "contentId": sm_core::rich::picture_id(&file.name),
        }});
        let session = self.post(&[&attachments[..], &["createUploadSession"]].concat(), item.to_string()).await?;
        let upload = session["uploadUrl"].as_str().ok_or_else(|| other("Microsoft Graph gave nowhere to upload to"))?;
        let upload = Url::parse(upload).map_err(other)?;
        let client = self.client.as_ref().map_err(other)?;
        for (at, piece) in (0..).step_by(PIECE).zip(file.data.chunks(PIECE)) {
            let range = format!("bytes {at}-{}/{}", at + piece.len() - 1, file.data.len());
            // Upload URL is pre-authorised; a token is rejected.
            let put = || Ok(client.put(upload.clone()).header(CONTENT_RANGE, range.clone()).timeout(UPLOAD_WAIT));
            self.call(|| Ok(put()?.body(piece.to_vec()))).await?;
        }
        Ok(())
    }

    // One $batch; throttled requests are asked again, as Graph runs only a few at once per mailbox.
    async fn batch(&self, mut requests: Vec<Value>) -> Result<Vec<BatchReply>> {
        let url = self.url(&["$batch"], &[])?;
        if let Some(mailbox) = &self.mailbox {
            let users = relative(&["users", mailbox]);
            for request in &mut requests {
                if let Some(path) = request["url"].as_str().and_then(|url| url.strip_prefix("/me/")) {
                    request["url"] = json!(format!("{users}/{path}"));
                }
            }
        }
        let (mut replies, mut attempt) = (Vec::new(), 0);
        loop {
            let body = json!({ "requests": requests }).to_string();
            let response = self
                .call(|| {
                    let request = self.request(Method::POST, url.clone())?.header(CONTENT_TYPE, "application/json");
                    Ok(request.body(body.clone()))
                })
                .await?;
            let batch: Batch = serde_json::from_str(&response.text().await.map_err(other)?).map_err(other)?;
            let throttled = |reply: &BatchReply| matches!(reply.status, 429 | 503) && attempt < RETRIES;
            let (again, done): (Vec<BatchReply>, Vec<BatchReply>) = batch.responses.into_iter().partition(throttled);
            replies.extend(done);
            if again.is_empty() {
                return Ok(replies);
            }
            requests.retain(|request| again.iter().any(|reply| request["id"] == reply.id.as_str()));
            let wait = again.iter().filter_map(|reply| reply.headers["Retry-After"].as_str()?.parse().ok()).max();
            tokio::time::sleep(Duration::from_secs(wait.unwrap_or(2).min(MOST_WAIT))).await;
            attempt += 1;
        }
    }

    // A request per id, BATCH to a $batch.
    async fn each(&self, ids: &[String], request: impl Fn(&str) -> Value) -> Result<()> {
        for chunk in ids.chunks(BATCH) {
            let requests: Vec<Value> = chunk
                .iter()
                .enumerate()
                .map(|(at, id)| {
                    let mut one = request(id);
                    one["id"] = json!(at.to_string());
                    if one.get("body").is_some() {
                        one["headers"] = json!({ "Content-Type": "application/json" });
                    }
                    one
                })
                .collect();
            let replies = self.batch(requests).await?;
            if let Some(reply) = replies.iter().find(|reply| !(200..300).contains(&reply.status)) {
                let message =
                    reply.body["error"]["message"].as_str().map_or_else(|| reply.status.to_string(), str::to_string);
                return Err(match reply.status {
                    401 => Error::Auth(None),
                    _ => other(format!("Microsoft Graph: {message}")),
                });
            }
        }
        Ok(())
    }

    async fn patch(&self, id: &str, body: Value) -> Result<()> {
        let (url, body) = (self.url(&["me", "messages", id], &[])?, body.to_string());
        self.call(|| {
            Ok(self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json").body(body.clone()))
        })
        .await
        .map(drop)
    }

    // Drafts bring the original's attachments; the text body has no inline ones.
    async fn keep_only(&self, draft: &str, kept: &[sm_core::Attachment]) -> Result<()> {
        let url = self.url(&["me", "messages", draft, "attachments"], &[("$select", "id,name,isInline")])?;
        let found: Page<DraftAttachment> = self.get(url, None).await?;
        for attachment in found.value {
            if attachment.is_inline || !kept.iter().any(|kept| kept.name == attachment.name) {
                let url = self.url(&["me", "messages", draft, "attachments", &attachment.id], &[])?;
                self.call(|| self.request(Method::DELETE, url.clone())).await?;
            }
        }
        Ok(())
    }

    async fn mail(&self, message: &Outgoing, files: &[NewAttachment]) -> Result<()> {
        let id = self.make(message, files).await?;
        // Sent Items keeps the copy.
        let sent = self.post(&["me", "messages", &id, "send"], String::new()).await;
        if sent.is_err() {
            self.remove(&id).await;
        }
        sent.map(drop)
    }

    async fn remove(&self, id: &str) {
        if let Ok(url) = self.url(&["me", "messages", id], &[]) {
            let _ = self.call(|| self.request(Method::DELETE, url.clone())).await;
        }
    }

    // The message as a draft in Drafts, or its saved draft brought up to date; its id.
    async fn make(&self, message: &Outgoing, files: &[NewAttachment]) -> Result<String> {
        let recipients = |list: &[Mailbox]| -> Vec<Value> {
            let address = |mailbox: &Mailbox| match mailbox.name.is_empty() {
                true => json!({ "address": mailbox.address }),
                false => json!({ "name": mailbox.name, "address": mailbox.address }),
            };
            list.iter().map(|mailbox| json!({ "emailAddress": address(mailbox) })).collect()
        };
        let draft = json!({
            "subject": message.subject,
            "body": match &message.html {
                Some(html) => json!({ "contentType": "html", "content": html }),
                None => json!({ "contentType": "text", "content": message.text }),
            },
            "toRecipients": recipients(&message.to),
            "ccRecipients": recipients(&message.cc),
            "bccRecipients": recipients(&message.bcc),
            "isReadReceiptRequested": message.receipt,
        });
        // Graph's own reply drafts keep the conversation threaded.
        let made = match &message.original {
            None => self.post(&["me", "messages"], draft.to_string()).await?,
            Some(original) => {
                let action = match original.respond {
                    Respond::Reply => "createReply",
                    Respond::ReplyAll => "createReplyAll",
                    Respond::Forward => "createForward",
                };
                self.post(&["me", "messages", &original.id, action], "{}".into()).await?
            }
        };
        let id = made["id"].as_str().ok_or_else(|| other("Microsoft Graph made no draft"))?;
        let filling = async {
            if let Some(original) = &message.original {
                self.patch(id, draft).await?;
                self.keep_only(id, &original.attachments).await?;
            }
            for file in files {
                let inline = sm_core::rich::shows(message.html.as_deref(), &file.name);
                self.attach(id, file, inline).await?;
            }
            Ok(())
        };
        if let Err(error) = filling.await {
            self.remove(id).await;
            return Err(error);
        }
        Ok(id.to_string())
    }

    async fn get<T: DeserializeOwned>(&self, url: Url, prefer: Option<&'static str>) -> Result<T> {
        let response = self
            .call(|| {
                let request = self.request(Method::GET, url.clone())?;
                Ok(match prefer {
                    Some(prefer) => request.header("Prefer", prefer),
                    None => request,
                })
            })
            .await?;
        let text = response.text().await.map_err(other)?;
        serde_json::from_str(&text).map_err(|error| other(format!("Microsoft Graph sent what it should not: {error}")))
    }

    async fn pages<T: DeserializeOwned>(&self, first: Url, prefer: Option<&'static str>) -> Result<Vec<T>> {
        let (mut all, mut next) = (Vec::new(), Some(first));
        while let Some(url) = next.take() {
            let page: Page<T> = self.get(url, prefer).await?;
            all.extend(page.value);
            next = page.next.map(|link| Url::parse(&link).map_err(other)).transpose()?;
        }
        Ok(all)
    }

    // shortcut: every contact's photo on each listing, 20 to a batch; ask by change key if address books grow large.
    async fn photos(&self, contacts: &mut [Contact]) {
        for chunk in contacts.chunks_mut(20) {
            let requests = chunk
                .iter()
                .enumerate()
                .map(|(at, contact)| json!({ "id": at.to_string(), "method": "GET", "url": format!("/me/contacts/{}/photo/$value", contact.id) }))
                .collect();
            let Ok(replies) = self.batch(requests).await else { return };
            for reply in replies.into_iter().filter(|reply| reply.status == 200) {
                if let (Ok(at), Some(bytes)) = (reply.id.parse::<usize>(), photo_bytes(&reply.body)) {
                    chunk[at].photo = bytes;
                }
            }
        }
    }

    async fn well_known(&self) -> Result<HashMap<String, Option<FolderRole>>> {
        let requests: Vec<Value> = WELL_KNOWN
            .iter()
            .map(
                |(name, _)| json!({ "id": name, "method": "GET", "url": format!("/me/mailFolders/{name}?$select=id") }),
            )
            .collect();
        // Missing ones (e.g. Archive) are skipped.
        Ok(self
            .batch(requests)
            .await?
            .into_iter()
            .filter(|reply| reply.status == 200)
            .filter_map(|reply| {
                let role = WELL_KNOWN.iter().find(|(name, _)| *name == reply.id)?.1;
                Some((reply.body["id"].as_str()?.to_string(), role))
            })
            .collect())
    }

    fn tree<'a>(&'a self, url: Url, roles: &'a HashMap<String, Option<FolderRole>>) -> Boxed<'a, Vec<Folder>> {
        Box::pin(async move {
            let mut folders = Vec::new();
            for found in self.pages::<GraphFolder>(url, None).await? {
                let role = roles.get(&found.id).copied();
                // Hidden, as in Outlook on the web.
                if role == Some(None) {
                    continue;
                }
                let children = match found.child_folder_count {
                    0 => Vec::new(),
                    _ => {
                        self.tree(self.url(&["me", "mailFolders", &found.id, "childFolders"], &folder_query())?, roles)
                            .await?
                    }
                };
                folders.push(Folder {
                    id: found.id,
                    name: found.display_name,
                    role: role.flatten(),
                    unread: found.unread_item_count,
                    total: found.total_item_count,
                    children,
                });
            }
            sort(&mut folders);
            Ok(folders)
        })
    }

    // Inline pictures embedded; the rest listed.
    async fn attachments(&self, id: &str, html: &mut Option<String>) -> Result<Vec<sm_core::Attachment>> {
        let fields = [("$select", "id,name,contentType,size,isInline")];
        let listed = self.url(&["me", "messages", id, "attachments"], &fields)?;
        // Cloud links have nothing to download.
        let mut infos = self.pages::<AttachmentInfo>(listed, None).await?;
        infos.retain(|info| !info.kind.ends_with("referenceAttachment"));
        let mut embedded = Vec::new();
        if let Some(page) = html.as_mut().filter(|page| page.contains("cid:")) {
            let inline: Vec<&AttachmentInfo> = infos.iter().filter(|info| info.is_inline).collect();
            for chunk in inline.chunks(BATCH) {
                let requests = chunk.iter().enumerate().map(|(at, info)| {
                    json!({ "id": at.to_string(), "method": "GET", "url": relative(&["me", "messages", id, "attachments", &info.id]) })
                });
                for reply in self.batch(requests.collect()).await? {
                    let info = reply.id.parse().ok().and_then(|at: usize| chunk.get(at));
                    let attachment = serde_json::from_value::<Attachment>(reply.body).ok();
                    let (Some(info), Some(attachment)) = (info, attachment.filter(|_| reply.status == 200)) else {
                        continue;
                    };
                    if let (Some(content_id), Some(bytes)) = (attachment.content_id, attachment.content_bytes) {
                        let cid = format!("cid:{}", content_id.trim_matches(['<', '>']));
                        if page.contains(&cid) {
                            let mime = attachment.content_type.unwrap_or_else(|| "application/octet-stream".into());
                            *page = page.replace(&cid, &format!("data:{mime};base64,{bytes}"));
                            embedded.push(info.id.clone());
                        }
                    }
                }
            }
        }
        let mut attachments = Vec::new();
        for info in infos.into_iter().filter(|info| !embedded.contains(&info.id)) {
            let item = info.kind.ends_with("itemAttachment");
            attachments.push(sm_core::Attachment {
                id: info.id,
                name: if item { format!("{}.eml", info.name) } else { info.name },
                mime: info
                    .content_type
                    .unwrap_or_else(|| if item { "message/rfc822" } else { "application/octet-stream" }.into()),
                size: info.size,
            });
        }
        Ok(attachments)
    }
}

impl GraphBackend {
    // Graph gives meeting mail's iCalendar only in its MIME.
    async fn calendar_text(&self, id: &str) -> Result<Option<String>> {
        let url = self.url(&["me", "messages", id, "$value"], &[])?;
        let response = self.call(|| Ok(self.request(Method::GET, url.clone())?.timeout(UPLOAD_WAIT))).await?;
        let raw = response.bytes().await.map_err(other)?;
        let Some(message) = mail_parser::MessageParser::default().parse(&raw[..]) else { return Ok(None) };
        Ok(message.parts.iter().find_map(|part| {
            use mail_parser::MimeHeaders;
            let kind = part.content_type()?;
            let calendar = kind.ctype().eq_ignore_ascii_case("text")
                && kind.subtype().is_some_and(|subtype| subtype.eq_ignore_ascii_case("calendar"));
            calendar.then(|| String::from_utf8_lossy(part.contents()).into_owned())
        }))
    }

    // The event a meeting mail is about, else the calendar's with its UID.
    async fn invited(&self, invitation: &str, message: &str) -> Result<Option<Value>> {
        let url = self.url(&["me", "messages", message], &[("$expand", "microsoft.graph.eventMessage/event")])?;
        match self.get::<Value>(url, None).await {
            Ok(mut found) if found["event"].is_object() => return Ok(Some(found["event"].take())),
            Ok(_) | Err(Error::Other(_)) => {}
            Err(error) => return Err(error),
        }
        let Some(uid) = ics_uid(invitation) else { return Ok(None) };
        let filter = format!("iCalUId eq '{}'", uid.replace('\'', "''"));
        let asked = [("$filter", filter.as_str()), ("$select", "id,responseStatus,attendees")];
        let page: Page<Value> = self.get(self.url(&["me", "events"], &asked)?, None).await?;
        Ok(page.value.into_iter().next())
    }

    // Outlook puts invitations in the calendar itself; answering there tells the organizer.
    async fn answer(&self, invitation: &str, answer: Option<Reply>) -> Result<bool> {
        let uid = ics_uid(invitation).ok_or_else(|| other("the invitation could not be read"))?;
        let filter = format!("iCalUId eq '{}'", uid.replace('\'', "''"));
        let url = self.url(&["me", "events"], &[("$filter", filter.as_str()), ("$select", "id")])?;
        let page: Page<Value> = self.get(url, None).await?;
        let id = page.value.first().and_then(|event| event["id"].as_str()).map(str::to_string);
        let id = match (id, answer) {
            (Some(id), _) => id,
            (None, None) => return Ok(false),
            (None, Some(_)) => return Err(other("the invitation is not in the Outlook calendar")),
        };
        let action = match answer {
            None => {
                let url = self.url(&["me", "events", &id], &[])?;
                return self.call(|| self.request(Method::DELETE, url.clone())).await.map(|_| false);
            }
            Some(Reply::Accepted) => "accept",
            Some(Reply::Tentative) => "tentativelyAccept",
            Some(Reply::Declined | Reply::Waiting) => "decline",
        };
        self.post(&["me", "events", &id, action], json!({ "sendResponse": true }).to_string()).await.map(|_| false)
    }
}

// PidTagMessageSizeExtended.
const SIZE_FIELD: &str = "singleValueExtendedProperties($filter=id eq 'Long 0x0E08')";

fn folder_query() -> [(&'static str, &'static str); 2] {
    [("$select", FOLDER_FIELDS), ("$top", "250")]
}

impl MailBackend for GraphBackend {
    fn set_secret(&mut self, secret: String) {
        self.token = Some(secret);
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        let roles = self.well_known().await?;
        self.tree(self.url(&["me", "mailFolders"], &folder_query())?, &roles).await
    }

    async fn messages(&mut self, folder: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let top = limit.to_string();
        let query = [("$select", MESSAGE_FIELDS), ("$orderby", "receivedDateTime desc"), ("$top", top.as_str())];
        let url = self.url(&["me", "mailFolders", folder, "messages"], &query)?;
        let page: Page<GraphMessage> = self.get(url, None).await?;
        Ok(page.value.into_iter().map(summary).collect())
    }

    async fn body(&mut self, _: &str, id: &str) -> Result<MessageBody> {
        let fields = "body,bodyPreview,hasAttachments,from,replyTo,toRecipients,ccRecipients,internetMessageId,internetMessageHeaders,isReadReceiptRequested";
        let url = self.url(&["me", "messages", id], &[("$select", fields)])?;
        let message: FullMessage = self.get(url, None).await?;
        let (text, mut html) = match message.body.content_type.eq_ignore_ascii_case("html") {
            true => (message.body_preview, Some(message.body.content)),
            false => (message.body.content, None),
        };
        // hasAttachments ignores inline ones.
        let attachments = match message.has_attachments || html.as_ref().is_some_and(|page| page.contains("cid:")) {
            true => self.attachments(id, &mut html).await?,
            false => Vec::new(),
        };
        let header = |name: &str| {
            let found = message.internet_message_headers.iter().find(|header| header.name.eq_ignore_ascii_case(name));
            found.map(|header| header.value.trim().to_string())
        };
        let unsubscribe = header("List-Unsubscribe").unwrap_or_default();
        let one_click =
            header("List-Unsubscribe-Post").is_some_and(|post| post.eq_ignore_ascii_case("List-Unsubscribe=One-Click"));
        let sender = message.from.as_ref().and_then(|from| from.email_address.address.clone());
        let receipt_to = sender.filter(|_| message.is_read_receipt_requested).unwrap_or_default();
        let headers = Headers {
            receipt_to,
            from: mailboxes(message.from.into_iter().collect()),
            reply_to: mailboxes(message.reply_to),
            to: mailboxes(message.to_recipients),
            cc: mailboxes(message.cc_recipients),
            written_to: header("To").map(|value| sm_core::mime::people(&value)).unwrap_or_default(),
            written_cc: header("Cc").map(|value| sm_core::mime::people(&value)).unwrap_or_default(),
            message_id: message.internet_message_id.trim_matches(['<', '>']).to_string(),
            references: Vec::new(),
            unsubscribe,
            one_click,
        };
        let invitation = match message.kind.contains("eventMessage") {
            true => self.calendar_text(id).await.unwrap_or_else(|error| {
                eprintln!("the invitation in {id} could not be read: {error}");
                None
            }),
            false => None,
        };
        Ok(MessageBody { text, html, attachments, headers, invitation })
    }

    async fn attachment(&mut self, _: &str, id: &str, part: &str) -> Result<Vec<u8>> {
        let url = match part == sm_core::SOURCE {
            true => self.url(&["me", "messages", id, "$value"], &[])?,
            false => self.url(&["me", "messages", id, "attachments", part, "$value"], &[])?,
        };
        // The client's 30 s covers the whole download; a big file needs longer.
        let response = self.call(|| Ok(self.request(Method::GET, url.clone())?.timeout(UPLOAD_WAIT))).await?;
        Ok(response.bytes().await.map_err(other)?.to_vec())
    }

    async fn set_read(&mut self, _: &str, id: &str, read: bool) -> Result<()> {
        self.patch(id, json!({ "isRead": read })).await
    }

    async fn set_flagged(&mut self, _: &str, ids: &[String], flagged: bool) -> Result<()> {
        let status = if flagged { "flagged" } else { "notFlagged" };
        let body = json!({ "flag": { "flagStatus": status } });
        self.each(ids, |id| json!({ "method": "PATCH", "url": relative(&["me", "messages", id]), "body": body })).await
    }

    // Outlook keeps the whole list, so each message's own is read first.
    async fn categorize(&mut self, _: &str, ids: &[String], name: &str, add: bool) -> Result<()> {
        let mut lists = Vec::new();
        for id in ids {
            let url = self.url(&["me", "messages", id], &[("$select", "categories")])?;
            let found: Value = self.get(url, None).await?;
            let mut list: Vec<String> = serde_json::from_value(found["categories"].clone()).unwrap_or_default();
            list.retain(|kept| kept != name);
            if add {
                list.push(name.to_string());
            }
            lists.push((id.clone(), list));
        }
        let lists: HashMap<String, Vec<String>> = lists.into_iter().collect();
        self.each(ids, |id| {
            json!({ "method": "PATCH", "url": relative(&["me", "messages", id]), "body": { "categories": lists[id] } })
        })
        .await
    }

    async fn move_to(&mut self, _: &str, ids: &[String], to: &str) -> Result<()> {
        let body = json!({ "destinationId": to });
        self.each(ids, |id| json!({ "method": "POST", "url": relative(&["me", "messages", id, "move"]), "body": body }))
            .await
    }

    // Deleting from Deleted Items is for good.
    async fn delete(&mut self, _: &str, ids: &[String]) -> Result<()> {
        self.each(ids, |id| json!({ "method": "DELETE", "url": relative(&["me", "messages", id]) })).await
    }

    async fn send(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<Option<String>> {
        self.mail(message, files).await.map(|()| None)
    }

    // A fresh copy, then the old one gone: patching would attach the files again.
    async fn save_draft(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<String> {
        let id = self.make(message, files).await?;
        if let Some(old) = &message.draft {
            self.remove(old).await;
        }
        Ok(id)
    }

    async fn delete_draft(&mut self, id: &str) -> Result<()> {
        let url = self.url(&["me", "messages", id], &[])?;
        self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
    }

    async fn change_folder(&mut self, change: &FolderChange) -> Result<()> {
        match change {
            FolderChange::Create { parent: None, name } => {
                self.post(&["me", "mailFolders"], json!({ "displayName": name }).to_string()).await.map(drop)
            }
            FolderChange::Create { parent: Some(parent), name } => {
                let body = json!({ "displayName": name }).to_string();
                self.post(&["me", "mailFolders", parent, "childFolders"], body).await.map(drop)
            }
            FolderChange::Rename { id, name } => {
                let (url, body) =
                    (self.url(&["me", "mailFolders", id], &[])?, json!({ "displayName": name }).to_string());
                self.call(|| {
                    Ok(self
                        .request(Method::PATCH, url.clone())?
                        .header(CONTENT_TYPE, "application/json")
                        .body(body.clone()))
                })
                .await
                .map(drop)
            }
            FolderChange::Move { id, parent } => {
                let to = parent.as_deref().unwrap_or("msgfolderroot");
                let body = json!({ "destinationId": to }).to_string();
                self.post(&["me", "mailFolders", id, "move"], body).await.map(drop)
            }
            // Into Deleted Items, as Outlook does.
            FolderChange::Delete { id } => {
                let url = self.url(&["me", "mailFolders", id], &[])?;
                self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
            }
            FolderChange::Empty { id } => {
                let url = self.url(&["me", "mailFolders", id, "messages"], &[("$select", "id"), ("$top", "1000")])?;
                let ids: Vec<String> = self.pages::<Item>(url, None).await?.into_iter().map(|item| item.id).collect();
                self.each(
                    &ids,
                    |id| json!({ "method": "POST", "url": relative(&["me", "messages", id, "permanentDelete"]) }),
                )
                .await
            }
        }
    }

    async fn changes(&mut self, most: Duration) -> Result<bool> {
        tokio::time::sleep(most.min(POLL)).await;
        Ok(true)
    }

    async fn rules(&mut self) -> Result<Option<Vec<Rule>>> {
        let page: Page<Value> = self.get(self.url(&RULES, &[])?, None).await?;
        let mut found = page.value;
        found.sort_by_key(|rule| rule["sequence"].as_i64().unwrap_or_default());
        Ok(Some(found.iter().map(rule).collect()))
    }

    async fn save_rule(&mut self, before: Option<&Rule>, rule: &Rule) -> Result<()> {
        if rule.flag {
            return Err(other("Outlook rules cannot flag mail"));
        }
        let Some(before) = before else {
            let page: Page<Value> = self.get(self.url(&RULES, &[])?, None).await?;
            let last = page.value.iter().filter_map(|rule| rule["sequence"].as_i64()).max().unwrap_or_default();
            let mut body = rule_changes(json!({ "actions": { "stopProcessingRules": false } }), rule);
            body["sequence"] = (last + 1).into();
            body["isEnabled"] = true.into();
            return self.post(&RULES, body.to_string()).await.map(drop);
        };
        let url = self.url(&[&RULES[..], &[before.id.as_str()]].concat(), &[])?;
        let found: Value = self.get(url.clone(), None).await?;
        let body = rule_changes(found, rule).to_string();
        self.call(|| {
            Ok(self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json").body(body.clone()))
        })
        .await
        .map(drop)
    }

    async fn identities(&mut self) -> Result<Vec<Identity>> {
        let me: Value = self.get(self.url(&["me"], &[("$select", "displayName,mail")])?, None).await?;
        Ok(main_address(&me))
    }

    async fn categories(&mut self) -> Result<Option<Vec<Category>>> {
        Ok(Some(self.master_categories().await?.iter().map(|(_, category)| category.clone()).collect()))
    }

    async fn save_category(&mut self, category: &Category) -> Result<()> {
        let color = category.color.map_or("none".to_string(), |color| format!("preset{color}"));
        let known = self.master_categories().await?;
        let Some((id, _)) = known.iter().find(|(_, known)| categories::same(&known.name, &category.name)) else {
            let body = json!({ "displayName": category.name, "color": color }).to_string();
            return self.post(&CATEGORIES, body).await.map(drop);
        };
        let url = self.url(&[&CATEGORIES[..], &[id.as_str()]].concat(), &[])?;
        let body = json!({ "color": color }).to_string();
        self.call(|| {
            Ok(self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json").body(body.clone()))
        })
        .await
        .map(drop)
    }

    async fn delete_category(&mut self, name: &str) -> Result<()> {
        let known = self.master_categories().await?;
        let Some((id, _)) = known.iter().find(|(_, known)| categories::same(&known.name, name)) else { return Ok(()) };
        let url = self.url(&[&CATEGORIES[..], &[id.as_str()]].concat(), &[])?;
        self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
    }

    // Graph tells no quota.
    async fn storage(&mut self, folders: &[String]) -> Result<Storage> {
        let query = [("$select", "id"), ("$expand", SIZE_FIELD)];
        let mut storage = Storage::default();
        for chunk in folders.chunks(BATCH) {
            let requests = chunk.iter().enumerate().map(|(at, folder)| {
                let mut url = Url::parse("https://graph/").expect("a valid address");
                url.set_path(&relative(&["me", "mailFolders", folder]));
                url.query_pairs_mut().extend_pairs(query);
                let query = url.query().unwrap_or_default().replace('+', "%20");
                json!({ "id": at.to_string(), "method": "GET", "url": format!("{}?{query}", url.path()) })
            });
            for reply in self.batch(requests.collect()).await? {
                let folder = reply.id.parse().ok().and_then(|at: usize| chunk.get(at));
                let size = reply.body["singleValueExtendedProperties"][0]["value"].as_str();
                if let (Some(folder), Some(size)) = (folder, size.and_then(|size| size.parse().ok())) {
                    storage.folders.push((folder.clone(), size));
                }
            }
        }
        Ok(storage)
    }

    async fn auto_reply(&mut self) -> Result<AutoReply> {
        let url = self.url(&["me", "mailboxSettings", "automaticRepliesSetting"], &[])?;
        Ok(auto_reply(&self.get(url, None).await?))
    }

    async fn set_auto_reply(&mut self, reply: &AutoReply) -> Result<AutoReply> {
        let url = self.url(&["me", "mailboxSettings"], &[])?;
        let body = json!({ "automaticRepliesSetting": replies_setting(reply) }).to_string();
        self.call(|| {
            Ok(self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json").body(body.clone()))
        })
        .await?;
        Ok(reply.clone())
    }

    async fn swap_rules(&mut self, first: &Rule, second: &Rule) -> Result<()> {
        let url = |rule: &Rule| self.url(&[&RULES[..], &[rule.id.as_str()]].concat(), &[]);
        let (first_url, second_url) = (url(first)?, url(second)?);
        let sequence = |found: Value| found["sequence"].as_i64().unwrap_or_default();
        let (one, two) =
            (sequence(self.get(first_url.clone(), None).await?), sequence(self.get(second_url.clone(), None).await?));
        for (url, sequence) in [(first_url, two), (second_url, one)] {
            let body = json!({ "sequence": sequence }).to_string();
            self.call(|| {
                Ok(self
                    .request(Method::PATCH, url.clone())?
                    .header(CONTENT_TYPE, "application/json")
                    .body(body.clone()))
            })
            .await?;
        }
        Ok(())
    }

    async fn delete_rule(&mut self, rule: &Rule) -> Result<()> {
        let url = self.url(&[&RULES[..], &[rule.id.as_str()]].concat(), &[])?;
        self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
    }

    async fn search(&mut self, folder: &str, query: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let (top, search) = (limit.to_string(), kql(query));
        let query = [("$select", MESSAGE_FIELDS), ("$search", search.as_str()), ("$top", top.as_str())];
        let url = self.url(&["me", "mailFolders", folder, "messages"], &query)?;
        let page: Page<GraphMessage> = self.get(url, None).await?;
        let mut found: Vec<MessageSummary> = page.value.into_iter().map(summary).collect();
        found.sort_by_key(|message| std::cmp::Reverse(message.date));
        Ok(found)
    }

    // The whole mailbox in one search, a page at a time.
    async fn search_folders(
        &mut self,
        folders: &[String],
        query: &str,
        limit: u32,
        found: &mut Finds<'_>,
    ) -> Result<()> {
        if folders.len() < 2 {
            return search_each(self, folders, query, limit, found).await;
        }
        let (top, search) = (PAGE.to_string(), kql(query));
        let fields = format!("{MESSAGE_FIELDS},parentFolderId");
        let asked = [("$select", fields.as_str()), ("$search", search.as_str()), ("$top", top.as_str())];
        let mut next = Some(self.url(&["me", "messages"], &asked)?);
        let mut by: HashMap<String, Vec<MessageSummary>> = HashMap::new();
        for page in 0..SEARCH_PAGES {
            let Some(url) = next.take() else { break };
            let answer: Page<GraphMessage> = match self.get(url, None).await {
                // Some shares give only their folders.
                Err(Error::Other(_)) if page == 0 => return search_each(self, folders, query, limit, found).await,
                answer => answer?,
            };
            for message in answer.value {
                if folders.contains(&message.parent_folder_id) {
                    by.entry(message.parent_folder_id.clone()).or_default().push(summary(message));
                }
            }
            by.values_mut().for_each(|list| list.sort_by_key(|message| std::cmp::Reverse(message.date)));
            next = answer.next.map(|link| Url::parse(&link).map_err(other)).transpose()?;
            if !found(by.clone().into_iter().collect()) {
                return Ok(());
            }
        }
        if next.is_none() {
            found(folders.iter().map(|id| (id.clone(), by.remove(id).unwrap_or_default())).collect());
        }
        Ok(())
    }
}

impl CalendarBackend for GraphBackend {
    fn set_secret(&mut self, secret: String) {
        self.token = Some(secret);
    }

    async fn calendars(&mut self) -> Result<Vec<Calendar>> {
        let url = self.url(&["me", "calendars"], &[("$select", "id,name,hexColor,color,canEdit"), ("$top", "100")])?;
        let calendars: Vec<GraphCalendar> = self.pages(url, None).await?;
        Ok(calendars
            .into_iter()
            .map(|calendar| Calendar {
                color: color(&calendar),
                writable: calendar.can_edit != Some(false),
                id: calendar.id,
                name: calendar.name,
            })
            .collect())
    }

    async fn events(&mut self, calendar: &str, start: i64, end: i64) -> Result<Vec<CalendarEvent>> {
        let at = |time: i64| {
            DateTime::<Utc>::from_timestamp(time, 0).map(|time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        };
        let (from, to) = (at(start).ok_or_else(|| other("bad start"))?, at(end).ok_or_else(|| other("bad end"))?);
        let top = PAGE.to_string();
        let query = [
            ("startDateTime", from.as_str()),
            ("endDateTime", to.as_str()),
            ("$select", EVENT_FIELDS),
            ("$top", top.as_str()),
        ];
        let url = self.url(&["me", "calendars", calendar, "calendarView"], &query)?;
        let prefer = r#"outlook.timezone="UTC", outlook.body-content-type="text""#;
        let events: Vec<GraphEvent> = self.pages(url, Some(prefer)).await?;
        Ok(events.into_iter().filter_map(|found| event(calendar, found)).collect())
    }

    async fn save_event(&mut self, before: Option<&CalendarEvent>, event: &CalendarEvent, series: bool) -> Result<()> {
        let zone = event.zone.clone().or_else(sm_core::dates::local_zone);
        let Some(before) = before else {
            let body = event_changes(None, event, zone.as_deref()).to_string();
            return self.post(&["me", "calendars", &event.calendar, "events"], body).await.map(drop);
        };
        let moved = before.calendar != event.calendar;
        let mut changes = event_changes(Some(before), event, zone.as_deref());
        let (id, version) = match before.repeats() && (series || moved) {
            true => {
                let master = self.master(&before.id).await?;
                series_changes(&mut changes, &master, before, event, zone.as_deref())?;
                (master.id, master.etag)
            }
            false => (before.id.clone(), before.version.clone()),
        };
        let url = self.url(&["me", "events", &id], &[])?;
        if changes.as_object().is_some_and(|changes| !changes.is_empty()) {
            let body = changes.to_string();
            self.call(|| {
                let request = self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json");
                Ok(guarded(request, &version).body(body.clone()))
            })
            .await?;
        }
        if !moved {
            return Ok(());
        }
        // Graph cannot move an event: a copy goes into the other calendar, then this one goes.
        let mut copy: Value = self.get(self.url(&["me", "events", &id], &[("$select", COPIED)])?, None).await?;
        if let Some(fields) = copy.as_object_mut() {
            fields.retain(|key, _| !key.starts_with('@') && key != "id");
        }
        self.post(&["me", "calendars", &event.calendar, "events"], copy.to_string()).await?;
        self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
    }

    async fn delete_event(&mut self, event: &CalendarEvent, series: bool) -> Result<()> {
        let (id, version) = match series && event.repeats() {
            true => self.master(&event.id).await.map(|master| (master.id, master.etag))?,
            false => (event.id.clone(), event.version.clone()),
        };
        let url = self.url(&["me", "events", &id], &[])?;
        self.call(|| Ok(guarded(self.request(Method::DELETE, url.clone())?, &version))).await.map(drop)
    }

    async fn save_calendar(&mut self, before: Option<&Calendar>, calendar: &Calendar) -> Result<()> {
        let mut changes = serde_json::Map::new();
        if before.is_none_or(|before| before.name != calendar.name) {
            changes.insert("name".into(), calendar.name.clone().into());
        }
        if let Some(rgb) = calendar.color.filter(|_| before.is_none_or(|before| before.color != calendar.color)) {
            changes.insert("color".into(), preset(rgb).into());
        }
        let body = Value::Object(changes).to_string();
        let Some(before) = before else {
            return self.post(&["me", "calendars"], body).await.map(drop);
        };
        let url = self.url(&["me", "calendars", &before.id], &[])?;
        self.call(|| {
            Ok(self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json").body(body.clone()))
        })
        .await
        .map(drop)
    }

    async fn delete_calendar(&mut self, calendar: &Calendar) -> Result<()> {
        let url = self.url(&["me", "calendars", &calendar.id], &[])?;
        self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
    }

    async fn answer_invitation(&mut self, invitation: &str, answer: Option<Reply>, _: &Mailbox) -> Result<bool> {
        self.answer(invitation, answer).await
    }

    async fn standing(&mut self, invitation: &str, message: &str, _: &Mailbox) -> Result<Option<Standing>> {
        Ok(self.invited(invitation, message).await?.map(|event| standing(&event)))
    }

    // Work and school accounts only; Outlook.com answers that it can't.
    async fn free_busy(&mut self, _: &Mailbox, addresses: &[String], start: i64, end: i64) -> Result<Vec<Busy>> {
        let at = |time: i64| {
            let time = DateTime::from_timestamp(time, 0).unwrap_or_default();
            json!({ "dateTime": time.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC" })
        };
        let body = json!({ "schedules": addresses, "startTime": at(start), "endTime": at(end), "availabilityViewInterval": 30 });
        let found = self.post(&["me", "calendar", "getSchedule"], body.to_string()).await?;
        Ok(schedules(&found, start, end))
    }

    // shortcut: every task, done ones too; filter on status if lists grow long.
    async fn tasks(&mut self) -> Result<sm_core::Tasks> {
        let url = self.url(&["me", "todo", "lists"], &[("$select", "id,displayName")])?;
        // Accounts without To Do (some work and school ones) get a refusal.
        let lists: Vec<Value> = self.pages(url, None).await.map_err(|error| match error {
            Error::Other(reason) => Error::Unoffered(reason),
            error => error,
        })?;
        let lists: Vec<TaskList> = lists
            .iter()
            .filter_map(|list| {
                Some(TaskList { id: list["id"].as_str()?.into(), name: list["displayName"].as_str()?.into() })
            })
            .collect();
        let mut tasks = Vec::new();
        for list in &lists {
            let fields = [("$select", "id,title,body,dueDateTime,status")];
            let url = self.url(&["me", "todo", "lists", &list.id, "tasks"], &fields)?;
            let found: Vec<Value> = self.pages(url, None).await?;
            tasks.extend(found.iter().filter_map(|task| todo_task(&list.id, task)));
        }
        Ok((lists, tasks))
    }

    async fn save_task(&mut self, before: Option<&Task>, task: &Task) -> Result<()> {
        let body = todo_body(task).to_string();
        let Some(before) = before.filter(|before| !before.id.is_empty()) else {
            return self.post(&["me", "todo", "lists", &task.list, "tasks"], body).await.map(drop);
        };
        let url = self.url(&["me", "todo", "lists", &before.list, "tasks", &before.id], &[])?;
        self.call(|| {
            Ok(self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json").body(body.clone()))
        })
        .await
        .map(drop)
    }

    async fn delete_task(&mut self, task: &Task) -> Result<()> {
        let url = self.url(&["me", "todo", "lists", &task.list, "tasks", &task.id], &[])?;
        self.call(|| self.request(Method::DELETE, url.clone())).await.map(drop)
    }
}

fn reply(status: &Value) -> Reply {
    match status["response"].as_str() {
        Some("accepted") => Reply::Accepted,
        Some("tentativelyAccepted") => Reply::Tentative,
        Some("declined") => Reply::Declined,
        _ => Reply::Waiting,
    }
}

fn standing(event: &Value) -> Standing {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let attendees = event["attendees"].as_array().into_iter().flatten().map(|attendee| Attendee {
        mailbox: Mailbox {
            name: text(&attendee["emailAddress"]["name"]),
            address: text(&attendee["emailAddress"]["address"]),
        },
        reply: reply(&attendee["status"]),
    });
    Standing {
        answer: reply(&event["responseStatus"]),
        // Year 1 stands for never.
        at: event["responseStatus"]["time"].as_str().and_then(instant).filter(|at| *at > 0),
        attendees: attendees.collect(),
    }
}

fn schedules(found: &Value, start: i64, end: i64) -> Vec<Busy> {
    let time = |at: &Value| {
        let at = at["dateTime"].as_str()?;
        NaiveDateTime::parse_from_str(at.get(..19)?, "%Y-%m-%dT%H:%M:%S").ok().map(|at| at.and_utc().timestamp())
    };
    let empty = Vec::new();
    let all = found["value"].as_array().unwrap_or(&empty);
    all.iter()
        .filter_map(|schedule| {
            let address = schedule["scheduleId"].as_str()?.to_string();
            let items = schedule["scheduleItems"].as_array().filter(|_| schedule["error"].is_null());
            let spans = items.map(|items| {
                items
                    .iter()
                    .filter(|item| item["status"] != "free")
                    .filter_map(|item| Some((time(&item["start"])?.max(start), time(&item["end"])?.min(end))))
                    .filter(|(from, to)| from < to)
                    .collect()
            });
            Some((address, spans))
        })
        .collect()
}

// Someone the People API knows: the organization's directory and those written to.
fn person(found: &Value) -> Option<Contact> {
    let emails: Vec<String> = found["scoredEmailAddresses"]
        .as_array()?
        .iter()
        .filter_map(|email| email["address"].as_str().map(str::to_string))
        .collect();
    let phones = found["phones"].as_array().into_iter().flatten();
    Some(Contact {
        id: found["id"].as_str().unwrap_or_default().into(),
        name: found["displayName"]
            .as_str()
            .filter(|name| !name.is_empty())
            .or(emails.first().map(String::as_str))?
            .into(),
        organization: found["companyName"].as_str().unwrap_or_default().into(),
        phones: phones.filter_map(|phone| phone["number"].as_str().map(str::to_string)).collect(),
        emails,
        ..Contact::default()
    })
    .filter(|contact| !contact.emails.is_empty())
}

// A batch gives a binary body as base64.
fn photo_bytes(body: &Value) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(body.as_str()?).ok().filter(|bytes| !bytes.is_empty())
}

fn todo_task(list: &str, found: &Value) -> Option<Task> {
    let due = found["dueDateTime"]["dateTime"].as_str().and_then(|at| at.get(..10)).map(str::to_string);
    Some(Task {
        id: found["id"].as_str()?.into(),
        list: list.into(),
        title: found["title"].as_str().unwrap_or_default().into(),
        notes: found["body"]["content"].as_str().unwrap_or_default().trim().into(),
        due,
        done: found["status"] == "completed",
        version: String::new(),
    })
}

fn todo_body(task: &Task) -> Value {
    let due = task.due.as_ref().map(|day| json!({ "dateTime": format!("{day}T00:00:00"), "timeZone": "UTC" }));
    json!({
        "title": task.title,
        "body": { "content": task.notes, "contentType": "text" },
        "dueDateTime": due,
        "status": if task.done { "completed" } else { "notStarted" },
    })
}

impl ContactBackend for GraphBackend {
    fn set_secret(&mut self, secret: String) {
        self.token = Some(secret);
    }

    async fn directory(&mut self, query: &str) -> Result<Vec<Contact>> {
        let search = format!("\"{}\"", query.replace('"', ""));
        let fields = [
            ("$search", search.as_str()),
            ("$top", "25"),
            ("$select", "id,displayName,scoredEmailAddresses,companyName,phones"),
        ];
        let url = self.url(&["me", "people"], &fields)?;
        let found: Value = self.get(url, None).await?;
        Ok(found["value"].as_array().into_iter().flatten().filter_map(person).collect())
    }

    // shortcut: default contacts folder only; walk contactFolders if needed.
    async fn contacts(&mut self) -> Result<Vec<Contact>> {
        let fields = "id,displayName,companyName,emailAddresses,businessPhones,homePhones,mobilePhone,birthday";
        let url = self.url(&["me", "contacts"], &[("$select", fields), ("$top", "999")])?;
        let found: Vec<GraphContact> = self.pages(url, None).await?;
        let folders = self.contact_folders().await.unwrap_or_default();
        let named = |book: &str| if folders.is_empty() { String::new() } else { book.to_string() };
        let default = named(&sm_core::t!("contacts.book.default"));
        let mut contacts: Vec<Contact> =
            found.into_iter().map(|found| Contact { book: default.clone(), ..contact(found) }).collect();
        for (id, name) in &folders {
            let url = self.url(&["me", "contactFolders", id, "contacts"], &[("$select", fields), ("$top", "999")])?;
            let found: Vec<GraphContact> = self.pages(url, None).await?;
            contacts.extend(found.into_iter().map(|found| Contact { book: name.clone(), ..contact(found) }));
        }
        contacts.sort_by_key(|contact| contact.name.to_lowercase());
        self.photos(&mut contacts).await;
        Ok(contacts)
    }

    async fn save_contact(&mut self, before: Option<&Contact>, contact: &Contact) -> Result<()> {
        if !contact.members.is_empty() {
            return Err(other(sm_core::t!("contacts.group.unsupported")));
        }
        let body = contact_changes(before, contact);
        let photo_changed = before.map_or(!contact.photo.is_empty(), |before| before.photo != contact.photo);
        let Some(before) = before.filter(|before| !before.id.is_empty()) else {
            let folders = if contact.book.is_empty() { Vec::new() } else { self.contact_folders().await? };
            let made = match folders.iter().find(|(_, name)| *name == contact.book) {
                Some((id, _)) => self.post(&["me", "contactFolders", id, "contacts"], body.to_string()).await?,
                None => self.post(&["me", "contacts"], body.to_string()).await?,
            };
            return match (photo_changed, made["id"].as_str()) {
                (true, Some(id)) => self.put_photo(id, &contact.photo).await,
                _ => Ok(()),
            };
        };
        if !body.as_object().is_some_and(serde_json::Map::is_empty) {
            let (url, body) = (self.url(&["me", "contacts", &before.id], &[])?, body.to_string());
            self.call(|| {
                let request = self.request(Method::PATCH, url.clone())?.header(CONTENT_TYPE, "application/json");
                Ok(guarded(request, &before.version).body(body.clone()))
            })
            .await?;
        }
        match photo_changed {
            true => self.put_photo(&before.id, &contact.photo).await,
            false => Ok(()),
        }
    }

    async fn delete_contact(&mut self, contact: &Contact) -> Result<()> {
        let url = self.url(&["me", "contacts", &contact.id], &[])?;
        self.call(|| Ok(guarded(self.request(Method::DELETE, url.clone())?, &contact.version))).await.map(drop)
    }
}

// Outlook keeps no subject; one text goes to both inside and outside senders.
// The mailbox's own address (Exchange's primary SMTP address), which the sign-in name may not be.
fn main_address(me: &Value) -> Vec<Identity> {
    let Some(mail) = me["mail"].as_str().filter(|mail| mail.contains('@')) else { return Vec::new() };
    let name = me["displayName"].as_str().unwrap_or_default().to_string();
    vec![Identity { address: mail.to_string(), name, signature: None, default: true }]
}

fn auto_reply(found: &Value) -> AutoReply {
    let time = |key: &str| {
        let at = found[key]["dateTime"].as_str()?;
        NaiveDateTime::parse_from_str(at.split('.').next()?, "%Y-%m-%dT%H:%M:%S")
            .ok()
            .map(|at| at.and_utc().timestamp() * 1000)
    };
    let scheduled = found["status"] == "scheduled";
    AutoReply {
        on: found["status"] != "disabled",
        text: sm_core::mime::text_of_html(found["externalReplyMessage"].as_str().unwrap_or_default()),
        html: found["externalReplyMessage"].as_str().unwrap_or_default().to_string(),
        inside: Some(found["internalReplyMessage"].as_str().unwrap_or_default().to_string()),
        contacts_only: found["externalAudience"] == "contactsOnly",
        domain_only: found["externalAudience"] == "none",
        start: time("scheduledStartDateTime").filter(|_| scheduled),
        end: time("scheduledEndDateTime").filter(|_| scheduled),
        ..AutoReply::default()
    }
}

fn replies_setting(reply: &AutoReply) -> Value {
    let at = |ms: i64| {
        let at = DateTime::from_timestamp_millis(ms).unwrap_or_default();
        json!({ "dateTime": at.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC" })
    };
    let status = match (reply.on, reply.start.or(reply.end)) {
        (false, _) => "disabled",
        (true, None) => "alwaysEnabled",
        (true, Some(_)) => "scheduled",
    };
    let audience = match (reply.domain_only, reply.contacts_only) {
        (true, _) => "none",
        (_, true) => "contactsOnly",
        _ => "all",
    };
    let message = reply.page();
    let mut setting = json!({
        "status": status,
        "externalAudience": audience,
        "internalReplyMessage": reply.inside.as_ref().unwrap_or(&message),
        "externalReplyMessage": message,
    });
    if status == "scheduled" {
        // Outlook needs both ends; an open end lasts a year.
        let start = reply.start.unwrap_or_else(|| Utc::now().timestamp_millis());
        setting["scheduledStartDateTime"] = at(start);
        setting["scheduledEndDateTime"] = at(reply.end.unwrap_or(start + 365 * 86_400_000));
    }
    setting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_address_comes_from_mail() {
        let found = main_address(&json!({ "displayName": "Ada Weber", "mail": "ada.weber@example.com" }));
        assert_eq!(
            (found[0].address.as_str(), found[0].name.as_str(), found[0].default),
            ("ada.weber@example.com", "Ada Weber", true)
        );
        assert!(main_address(&json!({ "mail": null })).is_empty());
    }

    #[test]
    fn a_shared_mailbox_goes_through_users() {
        let shared = GraphBackend::shared(Some("support@example.com".into()));
        let url = shared.url(&["me", "mailFolders"], &[]).unwrap();
        assert_eq!(url.as_str(), "https://graph.microsoft.com/v1.0/users/support@example.com/mailFolders");
        let own = GraphBackend::default().url(&["me", "mailFolders"], &[]).unwrap();
        assert!(own.as_str().ends_with("/v1.0/me/mailFolders"), "{own}");
    }

    #[test]
    fn moves_a_kept_rule_with_its_series() {
        let mut weekly = json!({ "type": "weekly", "interval": 1, "daysOfWeek": ["thursday", "Sunday"] });
        shift_pattern(&mut weekly, -2, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(weekly["daysOfWeek"], json!(["tuesday", "friday"]));
        let mut monthly = json!({ "type": "absoluteYearly", "interval": 1, "dayOfMonth": 3, "month": 12 });
        shift_pattern(&mut monthly, 30, NaiveDate::from_ymd_opt(2027, 1, 2).unwrap());
        assert_eq!((monthly["dayOfMonth"].clone(), monthly["month"].clone()), (json!(2), json!(1)));
    }

    #[test]
    fn reads_a_batched_photo() {
        assert_eq!(photo_bytes(&json!("iVBORw0KGgo=")), Some(b"\x89PNG\r\n\x1a\n".to_vec()));
        assert_eq!(photo_bytes(&json!({ "error": {} })), None);
    }

    #[test]
    fn reads_people() {
        let found = json!({ "id": "p", "displayName": "Ada Weber", "companyName": "Contoso",
            "scoredEmailAddresses": [{ "address": "ada@contoso.com" }], "phones": [{ "number": "+49 30 1" }] });
        let ada = person(&found).unwrap();
        assert_eq!(
            (ada.name.as_str(), ada.emails.as_slice(), ada.phones.len()),
            ("Ada Weber", ["ada@contoso.com".to_string()].as_slice(), 1)
        );
        assert_eq!(person(&json!({ "displayName": "No address", "scoredEmailAddresses": [] })), None);
    }

    #[test]
    fn reads_schedules() {
        let found = json!({ "value": [
            { "scheduleId": "ada@x.com", "scheduleItems": [
                { "status": "busy", "start": { "dateTime": "2027-01-15T08:00:00.0000000" }, "end": { "dateTime": "2027-01-15T09:00:00.0000000" } },
                { "status": "free", "start": { "dateTime": "2027-01-15T10:00:00.0000000" }, "end": { "dateTime": "2027-01-15T11:00:00.0000000" } } ] },
            { "scheduleId": "bob@y.com", "error": { "message": "not found" } } ] });
        let day =
            NaiveDateTime::parse_from_str("2027-01-15T00:00:00", "%Y-%m-%dT%H:%M:%S").unwrap().and_utc().timestamp();
        let busy = schedules(&found, day, day + 86_400);
        assert_eq!(busy[0], ("ada@x.com".into(), Some(vec![(day + 8 * 3600, day + 9 * 3600)])));
        assert_eq!(busy[1], ("bob@y.com".into(), None));
    }

    #[test]
    fn reads_and_writes_to_do_tasks() {
        let found = json!({ "id": "t", "title": "Call Ada", "status": "completed",
            "dueDateTime": { "dateTime": "2027-01-05T00:00:00.0000000", "timeZone": "UTC" }, "body": { "content": "" } });
        let task = todo_task("l", &found).unwrap();
        assert_eq!((task.due.as_deref(), task.done, task.list.as_str()), (Some("2027-01-05"), true, "l"));
        let body = todo_body(&Task { due: None, done: false, ..task });
        assert_eq!((body["status"].as_str(), body["dueDateTime"].is_null()), (Some("notStarted"), true));
    }

    #[test]
    fn writes_how_the_time_shows_only_when_changed() {
        let event = CalendarEvent { show_as: ShowAs::Away, private: true, ..CalendarEvent::default() };
        let changes = event_changes(None, &event, None);
        assert_eq!((changes["showAs"].as_str(), changes["sensitivity"].as_str()), (Some("oof"), Some("private")));
        let same = event_changes(Some(&event), &CalendarEvent { title: "x".into(), ..event.clone() }, None);
        assert!(same.get("showAs").is_none() && same.get("sensitivity").is_none(), "{same}");
    }

    #[test]
    fn invites_the_people_on_a_new_event() {
        let bob =
            Attendee { mailbox: Mailbox { name: "Bob".into(), address: "bob@x.com".into() }, reply: Reply::Waiting };
        let event = CalendarEvent { attendees: vec![bob], ..CalendarEvent::default() };
        let changes = event_changes(None, &event, None);
        assert_eq!(changes["attendees"][0]["emailAddress"]["address"], "bob@x.com");
        assert!(event_changes(None, &CalendarEvent::default(), None).get("attendees").is_none());
    }

    #[test]
    fn automatic_replies_go_both_ways() {
        let reply = AutoReply {
            on: true,
            text: "Away".into(),
            contacts_only: true,
            start: Some(1_796_203_800_000),
            ..AutoReply::default()
        };
        let setting = replies_setting(&reply);
        assert_eq!(
            (setting["status"].as_str(), setting["externalAudience"].as_str()),
            (Some("scheduled"), Some("contactsOnly"))
        );
        assert_eq!(setting["internalReplyMessage"], "Away");
        let inside = AutoReply { inside: Some("<b>In</b>".into()), ..reply.clone() };
        let inside = replies_setting(&inside);
        assert_eq!(
            (&inside["internalReplyMessage"], &inside["externalReplyMessage"]),
            (&json!("<b>In</b>"), &json!("Away"))
        );
        let back = auto_reply(&setting);
        assert_eq!((back.on, back.text.as_str(), back.contacts_only, back.start), (true, "Away", true, reply.start));
        assert_eq!(back.end, Some(1_796_203_800_000 + 365 * 86_400_000));
        assert!(!auto_reply(&replies_setting(&AutoReply::default())).on);
    }

    #[test]
    fn picks_the_nearest_of_graphs_colours() {
        assert_eq!(preset(0x4F9AE0), "lightBlue");
        assert_eq!(preset(0xD93025), "lightRed");
    }

    #[test]
    fn reads_graph_times_and_all_day_dates() {
        assert_eq!(instant("2026-12-02T09:30:00Z"), Some(1_796_203_800));
        assert_eq!(instant("2026-12-02T09:30:00.0000000"), Some(1_796_203_800));
        let local = |date: &str| {
            let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap();
            Local.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap()).earliest().unwrap().timestamp()
        };
        // Midnight as given, and midnight in Budapest given in UTC: both the 3rd.
        assert_eq!(day("2026-12-03T00:00:00.0000000"), Some(local("2026-12-03")));
        assert_eq!(day("2026-12-02T23:00:00.0000000"), Some(local("2026-12-03")));
    }

    #[test]
    fn reads_and_writes_only_the_rule_parts_it_shows() {
        let found = json!({
            "id": "r1", "displayName": "News", "sequence": 2, "isEnabled": true,
            "conditions": { "senderContains": ["news@"], "subjectContains": [] },
            "actions": { "moveToFolder": "f9", "markAsRead": true, "stopProcessingRules": true },
        });
        let read = rule(&found);
        let expected = Rule {
            id: "r1".into(),
            name: "News".into(),
            from: "news@".into(),
            move_to: "f9".into(),
            read: true,
            on: true,
            ..Rule::default()
        };
        assert_eq!(read, expected);
        let changed = Rule { from: String::new(), subject: "Sale".into(), move_to: String::new(), ..read };
        assert_eq!(
            rule_changes(found.clone(), &changed),
            json!({
                "displayName": "News",
                "conditions": { "subjectContains": ["Sale"] },
                "actions": { "markAsRead": true, "stopProcessingRules": true },
            })
        );
        let mut forwards = found;
        forwards["actions"]["forwardTo"] = json!([{ "emailAddress": { "address": "a@x" } }]);
        forwards["conditions"]["hasAttachments"] = true.into();
        let read = rule(&forwards);
        assert_eq!((read.forward.as_str(), read.attachment, read.locked), ("a@x", true, false));
        assert_eq!(rule_changes(forwards.clone(), &read)["actions"]["forwardTo"], forwards["actions"]["forwardTo"]);
        forwards["actions"]["forwardTo"] = json!([{ "emailAddress": { "address": "a@x" } }, { "emailAddress": {} }]);
        assert!(rule(&forwards).locked);
    }

    #[test]
    fn sends_only_the_changed_contact_fields() {
        let before =
            Contact {
                id: "c1".into(), name: "Nina Kovács".into(), phones: vec!["+36 1".into()], ..Contact::default()
            };
        let after = Contact { name: "Nina K. Szabó".into(), emails: vec!["n@x.hu".into()], ..before.clone() };
        let changes = contact_changes(Some(&before), &after);
        let expected = serde_json::json!({
            "displayName": "Nina K. Szabó", "givenName": "Nina K.", "surname": "Szabó",
            "emailAddresses": [{ "address": "n@x.hu", "name": "Nina K. Szabó" }],
        });
        assert_eq!(changes, expected);
        assert!(contact_changes(Some(&after), &after).as_object().unwrap().is_empty());
    }

    #[test]
    fn keeps_search_words_inside_their_quotes() {
        assert_eq!(kql(r#"invoice "2026" \x"#), r#""invoice 2026 x""#);
        assert_eq!(
            kql("from:ada has:attachment after:2026-11-01 plan"),
            r#""plan from:ada hasattachments:true received>=2026-11-01""#
        );
    }
}
