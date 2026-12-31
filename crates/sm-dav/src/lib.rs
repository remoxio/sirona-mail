use std::collections::HashMap;
use std::time::Duration;

use calcard::common::PartialDateTime;
use calcard::common::timezone::Tz;
use calcard::icalendar::dates::TimeOrDelta;
use calcard::icalendar::{
    ICalendar, ICalendarAction, ICalendarClassification, ICalendarComponent, ICalendarComponentType, ICalendarDay,
    ICalendarDuration, ICalendarEntry, ICalendarFrequency, ICalendarMethod, ICalendarMonth, ICalendarParameter,
    ICalendarParameterName, ICalendarParameterValue, ICalendarParticipationStatus, ICalendarProperty,
    ICalendarRecurrenceRule, ICalendarStatus, ICalendarTransparency, ICalendarValue, ICalendarValueType,
    ICalendarWeekday,
};
use calcard::vcard::{VCard, VCardProperty};
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone};
use reqwest::header::{CONTENT_TYPE, HeaderName, IF_MATCH, IF_NONE_MATCH, LOCATION};
use reqwest::{Client, Method, StatusCode, Url};
use roxmltree::{Document, Node};
use serde::Deserialize;
use sm_core::{
    Attendee, Busy, Calendar, CalendarBackend, CalendarEvent, Contact, ContactBackend, Error, Mailbox, Repeat, Reply,
    Result, ShowAs, Standing, Task, TaskList, changed_elsewhere, meeting_link, other,
};

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const CARDDAV: &str = "urn:ietf:params:xml:ns:carddav";
const APPLE: &str = "http://apple.com/ns/ical/";
const BATCH: usize = 50;
const OCCURRENCES: usize = 20_000;
const XML: &str = "application/xml; charset=utf-8";
const ICS: &str = "text/calendar; charset=utf-8";
const VCF: &str = "text/vcard; charset=utf-8";
// Google's CalDAV makes no calendars; its Calendar API does, under the same sign-in.
const GOOGLE_DAV: &str = "apidata.googleusercontent.com";
const GOOGLE_API: &str = "https://www.googleapis.com/calendar/v3/";
// Google's CalDAV keeps no tasks; its Tasks API does.
const GOOGLE_TASKS: &str = "https://tasks.googleapis.com/tasks/v1/";
const FEED_MOST: u64 = 20 << 20;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DavSettings {
    pub url: String,
    pub username: String,
    #[serde(skip)]
    pub oauth: bool,
}

pub struct DavBackend {
    settings: DavSettings,
    password: Option<String>,
    client: std::result::Result<Client, String>,
    // The calendar or address book home, by the property that named it.
    home: Option<(String, Url)>,
    // Invitations, updates and cancellations for the app to mail, in order.
    invitation: Vec<String>,
}

fn xml(root: &str, inner: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><{root} xmlns:d="DAV:" xmlns:c="{CALDAV}" xmlns:r="{CARDDAV}" xmlns:a="{APPLE}">{inner}</{root}>"#
    )
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

// The name and colour that differ from `before`, as DAV properties.
fn calendar_props(before: Option<&Calendar>, calendar: &Calendar) -> String {
    let mut props = String::new();
    if before.is_none_or(|before| before.name != calendar.name) {
        props += &format!("<d:displayname>{}</d:displayname>", escaped(&calendar.name));
    }
    if let Some(color) = calendar.color.filter(|_| before.is_none_or(|before| before.color != calendar.color)) {
        props += &format!("<a:calendar-color>#{color:06X}FF</a:calendar-color>");
    }
    props
}

// A PROPPATCH is answered 207 even when a property was refused.
fn refusal(text: &str) -> Option<String> {
    let document = Document::parse(text).ok()?;
    let status =
        document.descendants().filter(|node| node.has_tag_name((DAV, "status"))).filter_map(|node| node.text());
    status.map(str::trim).find(|status| !status.contains(" 2")).map(str::to_string)
}

// Google's calendar id in its CalDAV address: /caldav/v2/<id>/events/.
fn google_id(calendar: &Url) -> Option<String> {
    let mut segments = calendar.path_segments()?;
    (segments.next() == Some("caldav") && segments.next() == Some("v2")).then_some(())?;
    segments.next().filter(|id| !id.is_empty()).map(str::to_string)
}

fn hrefs_xml(hrefs: &[String]) -> String {
    hrefs.iter().map(|href| format!("<d:href>{}</d:href>", escaped(href))).collect()
}

fn responses<'a, 'i>(document: &'a Document<'i>) -> impl Iterator<Item = (&'a str, Node<'a, 'i>)> {
    document.descendants().filter(|node| node.has_tag_name((DAV, "response"))).filter_map(|response| {
        let href = response.children().find(|node| node.has_tag_name((DAV, "href")))?.text()?.trim();
        Some((href, response))
    })
}

fn prop<'a, 'i>(response: Node<'a, 'i>, namespace: &str, name: &str) -> Option<Node<'a, 'i>> {
    response
        .children()
        .filter(|propstat| propstat.has_tag_name((DAV, "propstat")))
        .filter(|propstat| {
            propstat.children().any(|status| {
                status.has_tag_name((DAV, "status")) && status.text().is_some_and(|text| text.contains(" 200 "))
            })
        })
        .find_map(|propstat| propstat.descendants().find(|node| node.has_tag_name((namespace, name))))
}

fn inner_href<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.descendants().find(|node| node.has_tag_name((DAV, "href")))?.text().map(str::trim)
}

fn is_collection(response: Node, namespace: &str, kind: &str) -> bool {
    prop(response, DAV, "resourcetype")
        .is_some_and(|types| types.children().any(|node| node.has_tag_name((namespace, kind))))
}

fn members(text: &str) -> Result<Vec<String>> {
    let document = Document::parse(text).map_err(other)?;
    Ok(responses(&document).map(|(href, _)| href).filter(|href| !href.ends_with('/')).map(str::to_string).collect())
}

// Each member's address, version and data.
fn data(text: &str, namespace: &str, name: &str) -> Result<Vec<(String, String, String)>> {
    let document = Document::parse(text).map_err(other)?;
    Ok(responses(&document)
        .filter_map(|(href, response)| {
            let etag = prop(response, DAV, "getetag").and_then(|node| node.text()).unwrap_or_default();
            Some((href.to_string(), etag.trim().to_string(), prop(response, namespace, name)?.text()?.to_string()))
        })
        .collect())
}

fn color(text: &str) -> Option<u32> {
    u32::from_str_radix(text.trim().strip_prefix('#')?.get(..6)?, 16).ok()
}

fn calendars(base: &Url, text: &str) -> Result<Vec<Calendar>> {
    collections(base, text, "VEVENT", false)
}

// The calendars holding `component`s; those that don't say too, unless `strict`.
fn collections(base: &Url, text: &str, component: &str, strict: bool) -> Result<Vec<Calendar>> {
    let document = Document::parse(text).map_err(other)?;
    Ok(responses(&document)
        .filter(|(_, response)| is_collection(*response, CALDAV, "calendar"))
        .filter(|(_, response)| {
            prop(*response, CALDAV, "supported-calendar-component-set")
                .map_or(!strict, |set| set.children().any(|comp| comp.attribute("name") == Some(component)))
        })
        .filter_map(|(href, response)| {
            Some(Calendar {
                id: base.join(href).ok()?.to_string(),
                name: prop(response, DAV, "displayname").and_then(|node| node.text()).unwrap_or(href).trim().into(),
                color: prop(response, APPLE, "calendar-color").and_then(|node| node.text()).and_then(color),
                // Without the property, the server leaves it to the save to tell.
                writable: prop(response, DAV, "current-user-privilege-set").is_none_or(|set| {
                    set.descendants().any(|node| {
                        ["all", "write", "write-content", "bind"].iter().any(|name| node.has_tag_name((DAV, *name)))
                    })
                }),
            })
        })
        .collect())
}

fn stamp(timestamp: i64) -> String {
    DateTime::from_timestamp(timestamp, 0).map(|time| time.format("%Y%m%dT%H%M%SZ").to_string()).unwrap_or_default()
}

fn timestamp(time: &DateTime<Tz>) -> Option<i64> {
    if time.timezone().is_floating() { local_time(time.naive_local()) } else { Some(time.timestamp()) }
}

// calcard expands a series that starts at a UTC time as floating: its dates are UTC too.
fn start_of(ical: &ICalendar, comp_id: u32, start: &DateTime<Tz>) -> Option<i64> {
    let first = ical.component_by_id(comp_id)?.property(&ICalendarProperty::Dtstart);
    let first = first.and_then(|entry| entry.values.first()?.as_partial_date_time());
    match start.timezone().is_floating() && first.is_some_and(|date| date.tz_hour.is_some()) {
        true => Some(start.naive_local().and_utc().timestamp()),
        false => timestamp(start),
    }
}

// A time in a DST gap (Cairo's midnight) counts from the hour after it.
fn local_time(naive: NaiveDateTime) -> Option<i64> {
    let at = |naive| Local.from_local_datetime(&naive).earliest().map(|time| time.timestamp());
    at(naive).or_else(|| at(naive + chrono::TimeDelta::hours(1)))
}

fn mailbox(entry: &ICalendarEntry) -> Option<Mailbox> {
    let value = entry.values.first()?.as_text()?.trim();
    let address = match value.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("mailto:") => &value[7..],
        _ => value,
    };
    let name = entry.params.iter().find(|param| param.name == ICalendarParameterName::Cn);
    let name = name.and_then(|param| param.value.as_text()).unwrap_or_default();
    Some(Mailbox { name: name.trim().into(), address: address.trim().into() })
}

fn attendee(entry: &ICalendarEntry) -> Option<Attendee> {
    let reply = entry.params.iter().find_map(|param| match param.value {
        ICalendarParameterValue::Partstat(ICalendarParticipationStatus::Accepted) => Some(Reply::Accepted),
        ICalendarParameterValue::Partstat(ICalendarParticipationStatus::Tentative) => Some(Reply::Tentative),
        ICalendarParameterValue::Partstat(ICalendarParticipationStatus::Declined) => Some(Reply::Declined),
        _ => None,
    });
    Some(Attendee { mailbox: mailbox(entry)?, reply: reply.unwrap_or_default() })
}

// An invitation, reply or cancellation as mail brings it (iMIP).
#[derive(Clone, Debug, PartialEq)]
pub struct Invitation {
    pub method: String,
    pub uid: String,
    pub event: CalendarEvent,
}

pub fn invitation(text: &str) -> Option<Invitation> {
    let method = text.lines().find_map(|line| line.strip_prefix("METHOD:"))?.trim().to_ascii_uppercase();
    let ical = ICalendar::parse(text).ok()?;
    let uid = ical.components[events(&ical).next()?].property(&ICalendarProperty::Uid)?.values.first()?.as_text()?;
    let event = expand(by_uid(&ical).first()?, "", "", "", i64::MIN, i64::MAX, 1).into_iter().next()?;
    Some(Invitation { method, uid: uid.to_string(), event })
}

// The organizer's stored event with a guest's iMIP REPLY in it; none when it changes nothing or is not
// the organizer's to take: someone not asked, an older version, or one occurrence.
pub fn with_reply(kept: &str, reply: &str, me: &Mailbox) -> Option<String> {
    let answer = invitation(reply).filter(|found| found.method == "REPLY")?;
    let guest = answer.event.attendees.first()?;
    let incoming = ICalendar::parse(reply).ok()?;
    let one = events(&incoming).any(|at| incoming.components[at].property(&ICalendarProperty::RecurrenceId).is_some());
    let mut ical = ICalendar::parse(kept).ok()?;
    let event = expand(by_uid(&ical).first()?, "", "", "", i64::MIN, i64::MAX, 1).into_iter().next()?;
    let mine = event.organizer.as_ref().is_some_and(|organizer| organizer.address.eq_ignore_ascii_case(&me.address));
    let asked =
        event.attendees.iter().find(|known| known.mailbox.address.eq_ignore_ascii_case(&guest.mailbox.address))?;
    if !mine || one || asked.reply == guest.reply || sequence(&incoming) < sequence(&ical) {
        return None;
    }
    set_answer(&mut ical, guest.reply, &asked.mailbox);
    Some(ical.to_string())
}

// How the stored event stands for me.
fn standing(kept: &str, me: &Mailbox) -> Option<Standing> {
    let ical = ICalendar::parse(kept).ok()?;
    let event = expand(by_uid(&ical).first()?, "", "", "", i64::MIN, i64::MAX, 1).into_iter().next()?;
    let mine = |guest: &&Attendee| guest.mailbox.address.eq_ignore_ascii_case(&me.address);
    let answer = event.attendees.iter().find(mine).map(|guest| guest.reply).unwrap_or_default();
    Some(Standing { answer, at: None, attendees: event.attendees })
}

fn partstat(answer: Reply) -> ICalendarParticipationStatus {
    match answer {
        Reply::Accepted => ICalendarParticipationStatus::Accepted,
        Reply::Tentative => ICalendarParticipationStatus::Tentative,
        Reply::Declined => ICalendarParticipationStatus::Declined,
        Reply::Waiting => ICalendarParticipationStatus::NeedsAction,
    }
}

// My ATTENDEE line in each VEVENT says `answer`; added where the invitation came through a list or alias.
fn set_answer(ical: &mut ICalendar, answer: Reply, me: &Mailbox) {
    let answered = ICalendarParameter {
        name: ICalendarParameterName::Partstat,
        value: ICalendarParameterValue::Partstat(partstat(answer)),
    };
    for at in events(ical).collect::<Vec<_>>() {
        let component = &mut ical.components[at];
        let mine = |entry: &ICalendarEntry| {
            entry.name == ICalendarProperty::Attendee
                && mailbox(entry).is_some_and(|found| found.address.eq_ignore_ascii_case(&me.address))
        };
        if !component.entries.iter().any(mine) {
            let mut params = Vec::new();
            if !me.name.is_empty() {
                params.push(ICalendarParameter::cn(me.name.clone()));
            }
            let address = format!("mailto:{}", me.address);
            component.entries.push(entry(ICalendarProperty::Attendee, params, ICalendarValue::Text(address)));
        }
        for entry in component.entries.iter_mut().filter(|entry| mine(entry)) {
            entry
                .params
                .retain(|param| !matches!(param.name, ICalendarParameterName::Partstat | ICalendarParameterName::Rsvp));
            entry.params.push(answered.clone());
        }
    }
}

// The iMIP REPLY for the organizer: the event with only me among its people.
pub fn reply_text(invitation: &str, answer: Reply, me: &Mailbox) -> Option<String> {
    let mut ical = ICalendar::parse(invitation).ok()?;
    set_answer(&mut ical, answer, me);
    let keep = [
        ICalendarProperty::Uid,
        ICalendarProperty::Dtstart,
        ICalendarProperty::Dtend,
        ICalendarProperty::Duration,
        ICalendarProperty::Summary,
        ICalendarProperty::Organizer,
        ICalendarProperty::Sequence,
        ICalendarProperty::RecurrenceId,
        ICalendarProperty::Rrule,
        ICalendarProperty::Attendee,
    ];
    for at in events(&ical).collect::<Vec<_>>() {
        let component = &mut ical.components[at];
        component.entries.retain(|entry| {
            keep.contains(&entry.name)
                && (entry.name != ICalendarProperty::Attendee
                    || mailbox(entry).is_some_and(|found| found.address.eq_ignore_ascii_case(&me.address)))
        });
        component.entries.push(entry(ICalendarProperty::Dtstamp, Vec::new(), PartialDateTime::now().into()));
        component.component_ids.clear();
    }
    let method = entry(ICalendarProperty::Method, Vec::new(), ICalendarValue::Method(ICalendarMethod::Reply));
    replace(&mut ical.components[0], &[ICalendarProperty::Method], [method]);
    Some(ical.to_string())
}

pub fn request_text(mut ical: ICalendar) -> String {
    let method = entry(ICalendarProperty::Method, Vec::new(), ICalendarValue::Method(ICalendarMethod::Request));
    replace(&mut ical.components[0], &[ICalendarProperty::Method], [method]);
    ical.to_string()
}

// What the attendees get when the organizer drops the event.
pub fn cancel_text(mut ical: ICalendar) -> String {
    bump(&mut ical);
    let at: Vec<usize> = events(&ical).collect();
    for at in at {
        let status = entry(ICalendarProperty::Status, Vec::new(), ICalendarValue::Status(ICalendarStatus::Cancelled));
        replace(&mut ical.components[at], &[ICalendarProperty::Status], [status]);
    }
    let method = entry(ICalendarProperty::Method, Vec::new(), ICalendarValue::Method(ICalendarMethod::Cancel));
    replace(&mut ical.components[0], &[ICalendarProperty::Method], [method]);
    ical.to_string()
}

// Those the organizer took off hear that the event is off for them.
fn dropped_cancel(ical: &ICalendar, before: &CalendarEvent, event: &CalendarEvent) -> Option<String> {
    let kept = |mailbox: &Mailbox| {
        event.attendees.iter().any(|attendee| attendee.mailbox.address.eq_ignore_ascii_case(&mailbox.address))
    };
    let dropped: Vec<&Mailbox> =
        before.attendees.iter().map(|attendee| &attendee.mailbox).filter(|m| !kept(m)).collect();
    if dropped.is_empty() {
        return None;
    }
    let mut ical = ical.clone();
    for at in events(&ical).collect::<Vec<_>>() {
        let lines = dropped.iter().map(|mailbox| {
            let params = (!mailbox.name.is_empty()).then(|| ICalendarParameter::cn(mailbox.name.clone()));
            entry(
                ICalendarProperty::Attendee,
                params.into_iter().collect(),
                format!("mailto:{}", mailbox.address).into(),
            )
        });
        replace(&mut ical.components[at], &[ICalendarProperty::Attendee], lines);
    }
    Some(cancel_text(ical))
}

// The invitation as kept in my calendar: my answer in it, without the mail's METHOD.
fn sequence(ical: &ICalendar) -> i64 {
    events(ical)
        .filter_map(|at| ical.components[at].property(&ICalendarProperty::Sequence)?.values.first()?.as_integer())
        .max()
        .unwrap_or(0)
}

fn answered_copy(invitation: &str, answer: Reply, me: &Mailbox) -> Option<ICalendar> {
    let mut ical = ICalendar::parse(invitation).ok()?;
    set_answer(&mut ical, answer, me);
    replace(&mut ical.components[0], &[ICalendarProperty::Method], []);
    Some(ical)
}

const WEEKDAYS: [ICalendarWeekday; 5] = [
    ICalendarWeekday::Monday,
    ICalendarWeekday::Tuesday,
    ICalendarWeekday::Wednesday,
    ICalendarWeekday::Thursday,
    ICalendarWeekday::Friday,
];

// The rule, how often and its last day: the plain rules the editor offers; anything more is kept as it is.
type Rule = (Repeat, u16, Option<NaiveDate>);

fn repeat(rule: &ICalendarRecurrenceRule) -> Rule {
    let plain = rule.count.is_none()
        && [rule.bysecond.len(), rule.byminute.len(), rule.byhour.len()].iter().all(|len| *len == 0)
        && [rule.byyearday.len(), rule.byweekno.len(), rule.bysetpos.len()].iter().all(|len| *len == 0)
        && rule.byday.iter().all(|day| day.ordwk.is_none());
    let days: Vec<ICalendarWeekday> = rule.byday.iter().map(|day| day.weekday).collect();
    let (month_days, months) = (rule.bymonthday.len(), rule.bymonth.len());
    let repeat = match rule.freq {
        _ if !plain => Repeat::Other,
        ICalendarFrequency::Daily | ICalendarFrequency::Weekly if days == WEEKDAYS && month_days + months == 0 => {
            Repeat::Weekdays
        }
        ICalendarFrequency::Daily if days.is_empty() && month_days + months == 0 => Repeat::Daily,
        ICalendarFrequency::Weekly if days.len() <= 1 && month_days + months == 0 => Repeat::Weekly,
        ICalendarFrequency::Monthly if days.is_empty() && month_days <= 1 && months == 0 => Repeat::Monthly,
        ICalendarFrequency::Yearly if days.is_empty() && month_days <= 1 && months <= 1 => Repeat::Yearly,
        _ => Repeat::Other,
    };
    match repeat {
        Repeat::Other => (Repeat::Other, 1, None),
        _ => (repeat, rule.interval.unwrap_or(1).max(1), rule.until.as_ref().and_then(last_day)),
    }
}

// A UTC end is the local day it falls on; a date or a floating time is that day.
fn last_day(until: &PartialDateTime) -> Option<NaiveDate> {
    match until.has_time() && until.tz_hour.is_some() {
        true => local(until.to_timestamp()?).map(|time| time.date()),
        false => NaiveDate::from_ymd_opt(until.year?.into(), until.month?.into(), until.day?.into()),
    }
}

fn rule(event: &CalendarEvent) -> Option<ICalendarRecurrenceRule> {
    let (freq, byday) = match event.repeat {
        Repeat::Never | Repeat::Other => return None,
        Repeat::Daily => (ICalendarFrequency::Daily, Vec::new()),
        Repeat::Weekdays => {
            (ICalendarFrequency::Weekly, WEEKDAYS.map(|weekday| ICalendarDay { ordwk: None, weekday }).to_vec())
        }
        Repeat::Weekly => (ICalendarFrequency::Weekly, Vec::new()),
        Repeat::Monthly => (ICalendarFrequency::Monthly, Vec::new()),
        Repeat::Yearly => (ICalendarFrequency::Yearly, Vec::new()),
    };
    let interval = (event.every > 1).then_some(event.every);
    // A timed series ends at the last moment of its last local day, in UTC as RFC 5545 asks.
    let until = event.until.and_then(|day| match event.all_day {
        true => Some(PartialDateTime::from_date_timestamp(day.and_time(Default::default()).and_utc().timestamp())),
        false => local_time(day.succ_opt()?.and_time(Default::default()))
            .map(|next| PartialDateTime::from_utc_timestamp(next - 1)),
    });
    Some(ICalendarRecurrenceRule { freq, byday, interval, until, ..Default::default() })
}

// An `.ics` file's events, each series once, from its first time; none in a cancellation or a guest's reply.
pub fn file_events(text: &str) -> Vec<CalendarEvent> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.lines().any(|line| ["METHOD:CANCEL", "METHOD:REPLY"].contains(&line.trim())) {
        return Vec::new();
    }
    let Ok(ical) = ICalendar::parse(text) else { return Vec::new() };
    by_uid(&ical).iter().filter_map(|one| expand(one, "", "", "", i64::MIN, i64::MAX, 1).into_iter().next()).collect()
}

// In UTC, so no zone rules need to travel with it.
pub fn file_text(events: &[CalendarEvent]) -> Result<String> {
    let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Sirona Mail//EN\r\n");
    for (at, event) in events.iter().enumerate() {
        let named = event.id.rsplit(['#', '/']).next().map(|name| name.trim_end_matches(".ics")).unwrap_or_default();
        let uid = if named.is_empty() { format!("sironamail-{at}") } else { named.to_string() };
        let mut ical = new_calendar(&uid)?;
        change(&mut ical, None, event, true, None)?;
        let written = ical.to_string();
        let (from, to) = (written.find("BEGIN:VEVENT"), written.rfind("END:VEVENT"));
        if let (Some(from), Some(to)) = (from, to) {
            text.push_str(&written[from..to + "END:VEVENT".len()]);
            text.push_str("\r\n");
        }
    }
    text.push_str("END:VCALENDAR\r\n");
    Ok(text)
}

// A subscribed feed's events: many UIDs in one file, each event its own id.
pub fn feed_events(calendar: &str, text: &str, start: i64, end: i64) -> Vec<CalendarEvent> {
    occurrences(calendar, calendar, "", text, start, end)
}

// The name a feed gives itself (X-WR-CALNAME), if any.
pub fn feed_name(text: &str) -> Option<String> {
    let line = text.lines().find_map(|line| line.strip_prefix("X-WR-CALNAME"))?;
    let name = line.split_once(':')?.1.trim().replace("\\,", ",").replace("\\;", ";");
    (!name.is_empty()).then_some(name)
}

// An `.ics` link's text; webcal:// is https:// as Apple's and Google's links mean it.
pub async fn fetch_feed(url: &str) -> Result<String> {
    let url = match url.trim().strip_prefix("webcal://") {
        Some(rest) => format!("https://{rest}"),
        None => url.trim().to_string(),
    };
    let url = Url::parse(&url).map_err(|_| other("that is not a web address"))?;
    if !["https", "http"].contains(&url.scheme()) {
        return Err(other("the link must start with https://, http:// or webcal://"));
    }
    let client = Client::builder().timeout(Duration::from_secs(60)).build().map_err(other)?;
    let response =
        client.get(url.clone()).send().await.map_err(|error| match error.is_connect() || error.is_timeout() {
            true => Error::Offline(error.to_string()),
            false => other(error),
        })?;
    if !response.status().is_success() {
        return Err(other(format!("{url}: {}", response.status())));
    }
    if response.content_length().is_some_and(|length| length > FEED_MOST) {
        return Err(other("the calendar is too large"));
    }
    let (mut response, mut bytes) = (response, Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(other)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > FEED_MOST {
            return Err(other("the calendar is too large"));
        }
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    match text.trim_start().starts_with("BEGIN:VCALENDAR") {
        true => Ok(text),
        false => Err(other("the link does not give a calendar")),
    }
}

// Each UID on its own, as calcard's expansion limit is shared by the whole calendar.
fn by_uid(ical: &ICalendar) -> Vec<ICalendar> {
    let Some(root) = ical.components.first() else { return Vec::new() };
    let (mut groups, mut at) = (Vec::<ICalendar>::new(), HashMap::new());
    for component in
        ical.components.iter().filter(|component| component.component_type == ICalendarComponentType::VEvent)
    {
        let uid = component.property(&ICalendarProperty::Uid).and_then(|entry| entry.values.first()?.as_text());
        let group = *at.entry(uid.unwrap_or_default()).or_insert_with(|| {
            groups
                .push(ICalendar { components: vec![ICalendarComponent { component_ids: Vec::new(), ..root.clone() }] });
            groups.len() - 1
        });
        let group = &mut groups[group];
        let id = group.components.len() as u32;
        group.components[0].component_ids.push(id);
        group.components.push(ICalendarComponent { component_ids: Vec::new(), ..component.clone() });
        for child in &component.component_ids {
            let child_id = group.components.len() as u32;
            group.components[id as usize].component_ids.push(child_id);
            group
                .components
                .push(ICalendarComponent { component_ids: Vec::new(), ..ical.components[*child as usize].clone() });
        }
    }
    for group in &mut groups {
        group.copy_timezones(ical);
    }
    groups
}

fn occurrences(calendar: &str, href: &str, etag: &str, text: &str, start: i64, end: i64) -> Vec<CalendarEvent> {
    let Ok(ical) = ICalendar::parse(text) else { return Vec::new() };
    by_uid(&ical).iter().flat_map(|one| expand(one, calendar, href, etag, start, end, OCCURRENCES)).collect()
}

fn expand(
    ical: &ICalendar,
    calendar: &str,
    href: &str,
    etag: &str,
    start: i64,
    end: i64,
    limit: usize,
) -> Vec<CalendarEvent> {
    let mut vevents =
        ical.components.iter().filter(|component| component.component_type == ICalendarComponentType::VEvent);
    let series = vevents.find_map(|component| match component.property(&ICalendarProperty::Rrule) {
        Some(entry) => match entry.values.first() {
            Some(ICalendarValue::RecurrenceRule(rule)) => Some(repeat(rule)),
            _ => Some((Repeat::Other, 1, None)),
        },
        None => component.property(&ICalendarProperty::Rdate).map(|_| (Repeat::Other, 1, None)),
    });
    ical.expand_dates(Tz::Floating, limit)
        .events
        .into_iter()
        .filter_map(|occurrence| {
            let component = ical.component_by_id(occurrence.comp_id)?;
            if component.component_type != ICalendarComponentType::VEvent {
                return None;
            }
            let from = start_of(ical, occurrence.comp_id, &occurrence.start)?;
            let to = match occurrence.end {
                TimeOrDelta::Time(time) => timestamp(&time)?,
                TimeOrDelta::Delta(delta) => from + delta.num_seconds(),
            };
            if from >= end || to.max(from + 1) <= start {
                return None;
            }
            let value = |property| component.property(&property).and_then(|entry| entry.values.first());
            let own_rule = match value(ICalendarProperty::Rrule) {
                Some(ICalendarValue::RecurrenceRule(rule)) => Some(repeat(rule)),
                _ => None,
            };
            // A feed holds many events: each by its UID; a CalDAV file is one, by its address.
            let id = match etag.is_empty() && href == calendar {
                true => format!("{href}#{}", value(ICalendarProperty::Uid).and_then(ICalendarValue::as_text).unwrap_or_default()),
                false => href.to_string(),
            };
            let text = |property| value(property).and_then(ICalendarValue::as_text).unwrap_or_default().trim().to_string();
            let all_day = matches!(value(ICalendarProperty::Dtstart), Some(ICalendarValue::PartialDateTime(date)) if !date.has_time());
            let (location, notes) = (text(ICalendarProperty::Location), text(ICalendarProperty::Description));
            let conference = [ICalendarProperty::Conference, ICalendarProperty::Other("X-GOOGLE-CONFERENCE".into())];
            let links: Vec<&str> = conference
                .iter()
                .flat_map(|property| component.properties(property))
                .filter_map(|entry| entry.values.first()?.as_text())
                .collect();
            let join = links.iter().find(|link| link.starts_with("https://")).map(|link| link.to_string());
            let url = text(ICalendarProperty::Url);
            let reminder = reminder(ical, component, from);
            let transparent = matches!(
                value(ICalendarProperty::Transp),
                Some(ICalendarValue::Transparency(ICalendarTransparency::Transparent))
            );
            let show_as = match text(ICalendarProperty::Other(BUSY_STATUS.into())).to_ascii_uppercase().as_str() {
                "OOF" => ShowAs::Away,
                "TENTATIVE" => ShowAs::Tentative,
                "FREE" => ShowAs::Free,
                _ if transparent => ShowAs::Free,
                _ => ShowAs::Busy,
            };
            let private = matches!(
                value(ICalendarProperty::Class),
                Some(ICalendarValue::Classification(ICalendarClassification::Private | ICalendarClassification::Confidential))
            );
            let (repeat, every, until) = match component.is_recurrent_or_override() {
                true => own_rule.or(series).unwrap_or((Repeat::Other, 1, None)),
                false => (Repeat::Never, 1, None),
            };
            let zone = component.property(&ICalendarProperty::Dtstart).and_then(|entry| entry.tz_id());
            let zone = zone.filter(|zone| zone.parse::<Tz>().is_ok()).map(str::to_string);
            Some(CalendarEvent {
                id,
                calendar: calendar.into(),
                zone,
                title: text(ICalendarProperty::Summary),
                start: from,
                end: to,
                all_day,
                repeat,
                every,
                until,
                organizer: component.property(&ICalendarProperty::Organizer).and_then(mailbox),
                attendees: component.properties(&ICalendarProperty::Attendee).filter_map(attendee).collect(),
                join: join.or_else(|| meeting_link([location.as_str(), notes.as_str(), url.as_str()])),
                location,
                notes,
                reminder,
                show_as,
                private,
                version: etag.into(),
            })
        })
        .collect()
}

// The first alarm's minutes before the start; one after it counts as at the start.
fn reminder(ical: &ICalendar, component: &ICalendarComponent, start: i64) -> Option<i64> {
    let alarms = component.component_ids.iter().filter_map(|id| ical.component_by_id(*id));
    alarms.filter(|alarm| alarm.component_type == ICalendarComponentType::VAlarm).find_map(|alarm| {
        let trigger = alarm.property(&ICalendarProperty::Trigger)?;
        let before = match trigger.values.first()? {
            ICalendarValue::Duration(duration) => -duration.as_seconds(),
            ICalendarValue::PartialDateTime(date) => start - timestamp(&date.to_date_time_with_tz(Tz::UTC)?)?,
            _ => return None,
        };
        Some((before / 60).max(0))
    })
}

// The event's alarms replaced by one, or by none.
fn write_reminder(ical: &mut ICalendar, at: usize, reminder: Option<i64>) {
    let alarms: Vec<u32> = ical.components[at]
        .component_ids
        .iter()
        .copied()
        .filter(|id| {
            ical.components.get(*id as usize).is_some_and(|c| c.component_type == ICalendarComponentType::VAlarm)
        })
        .collect();
    ical.components[at].component_ids.retain(|id| !alarms.contains(id));
    let Some(minutes) = reminder else { return };
    let alarm = ICalendarComponent {
        component_type: ICalendarComponentType::VAlarm,
        entries: vec![
            entry(ICalendarProperty::Action, Vec::new(), ICalendarValue::Action(ICalendarAction::Display)),
            entry(
                ICalendarProperty::Trigger,
                Vec::new(),
                ICalendarValue::Duration(ICalendarDuration::from_seconds(-minutes * 60)),
            ),
            entry(ICalendarProperty::Description, Vec::new(), "Reminder".to_string().into()),
        ],
        component_ids: Vec::new(),
    };
    ical.components.push(alarm);
    let id = (ical.components.len() - 1) as u32;
    ical.components[at].component_ids.push(id);
}

fn local(time: i64) -> Option<NaiveDateTime> {
    Local.timestamp_opt(time, 0).earliest().map(|time| time.naive_local())
}

fn date_time(all_day: bool, time: i64, zone: Option<&str>) -> (Vec<ICalendarParameter>, ICalendarValue) {
    let zoned = zone.and_then(|zone| Some((zone, zone.parse::<Tz>().ok()?.timestamp_opt(time, 0).single()?)));
    match (all_day, zoned) {
        // The local day, as a date without a zone.
        (true, _) => {
            let midnight = local(time).map(|time| time.date().and_time(Default::default()).and_utc().timestamp());
            let date = PartialDateTime::from_date_timestamp(midnight.unwrap_or(time));
            (vec![ICalendarParameter::value(ICalendarValueType::Date)], date.into())
        }
        (false, Some((zone, time))) => {
            let wall = PartialDateTime::from_naive_timestamp(time.naive_local().and_utc().timestamp());
            (vec![ICalendarParameter::tzid(zone.to_string())], wall.into())
        }
        (false, None) => (Vec::new(), PartialDateTime::from_utc_timestamp(time).into()),
    }
}

fn entry(name: ICalendarProperty, params: Vec<ICalendarParameter>, value: ICalendarValue) -> ICalendarEntry {
    ICalendarEntry { name, params, values: vec![value] }
}

fn replace(
    component: &mut ICalendarComponent,
    names: &[ICalendarProperty],
    entries: impl IntoIterator<Item = ICalendarEntry>,
) {
    component.entries.retain(|entry| !names.contains(&entry.name));
    component.entries.extend(entries);
}

// One revision for all of the event's VEVENTs: calcard pairs a changed event with its series by it.
fn bump(ical: &mut ICalendar) {
    let at: Vec<usize> = events(ical).collect();
    let sequence = at
        .iter()
        .filter_map(|at| ical.components[*at].property(&ICalendarProperty::Sequence)?.values.first()?.as_integer())
        .max();
    for at in at {
        let entries = [
            entry(ICalendarProperty::Dtstamp, Vec::new(), PartialDateTime::now().into()),
            entry(ICalendarProperty::Sequence, Vec::new(), ICalendarValue::Integer(sequence.map_or(0, |at| at + 1))),
        ];
        replace(&mut ical.components[at], &[ICalendarProperty::Dtstamp, ICalendarProperty::Sequence], entries);
    }
}

// The texts that differ from `before`; all of them for a new event.
// Outlook's own: TRANSP knows only busy or free.
const BUSY_STATUS: &str = "X-MICROSOFT-CDO-BUSYSTATUS";

fn write_texts(component: &mut ICalendarComponent, before: Option<&CalendarEvent>, event: &CalendarEvent) {
    let people = |event: &CalendarEvent| (event.organizer.clone(), event.attendees.clone());
    if before.map_or(!event.attendees.is_empty(), |before| people(before) != people(event)) {
        let person = |name, mailbox: &Mailbox, mut params: Vec<ICalendarParameter>| {
            if !mailbox.name.is_empty() {
                params.push(ICalendarParameter::cn(mailbox.name.clone()));
            }
            entry(name, params, ICalendarValue::Text(format!("mailto:{}", mailbox.address)))
        };
        let organizer = event.organizer.iter().map(|me| person(ICalendarProperty::Organizer, me, Vec::new()));
        let attendees = event.attendees.iter().map(|attendee| {
            let asked = vec![ICalendarParameter::partstat(partstat(attendee.reply)), ICalendarParameter::rsvp(true)];
            person(ICalendarProperty::Attendee, &attendee.mailbox, asked)
        });
        let entries: Vec<ICalendarEntry> = organizer.chain(attendees).collect();
        replace(component, &[ICalendarProperty::Organizer, ICalendarProperty::Attendee], entries);
    }
    if before.is_none_or(|before| before.show_as != event.show_as) {
        let transparency = match event.show_as {
            ShowAs::Free => ICalendarTransparency::Transparent,
            _ => ICalendarTransparency::Opaque,
        };
        let transp = entry(ICalendarProperty::Transp, Vec::new(), ICalendarValue::Transparency(transparency));
        replace(component, &[ICalendarProperty::Transp], [transp]);
        let status = match event.show_as {
            ShowAs::Busy => None,
            ShowAs::Free => Some("FREE"),
            ShowAs::Tentative => Some("TENTATIVE"),
            ShowAs::Away => Some("OOF"),
        };
        let status = status
            .map(|status| entry(ICalendarProperty::Other(BUSY_STATUS.into()), Vec::new(), status.to_string().into()));
        replace(component, &[ICalendarProperty::Other(BUSY_STATUS.into())], status);
    }
    if before.is_none_or(|before| before.private != event.private) {
        let class = event.private.then(|| {
            entry(
                ICalendarProperty::Class,
                Vec::new(),
                ICalendarValue::Classification(ICalendarClassification::Private),
            )
        });
        replace(component, &[ICalendarProperty::Class], class);
    }
    let changed = |field: fn(&CalendarEvent) -> &String| before.is_none_or(|before| field(before) != field(event));
    // A title stays even when empty; an empty place or note goes.
    let kept =
        |name, value: &str| (!value.trim().is_empty()).then(|| entry(name, Vec::new(), value.to_string().into()));
    if changed(|event| &event.title) {
        let title = entry(ICalendarProperty::Summary, Vec::new(), event.title.clone().into());
        replace(component, &[ICalendarProperty::Summary], [title]);
    }
    if changed(|event| &event.location) {
        replace(component, &[ICalendarProperty::Location], kept(ICalendarProperty::Location, &event.location));
    }
    if changed(|event| &event.notes) {
        // Outlook's HTML copy of the notes would no longer match.
        let names = [ICalendarProperty::Description, ICalendarProperty::Other("X-ALT-DESC".into())];
        replace(component, &names, kept(ICalendarProperty::Description, &event.notes));
    }
}

fn write_times(component: &mut ICalendarComponent, all_day: bool, start: i64, end: i64, zone: Option<&str>) {
    let entries = [(ICalendarProperty::Dtstart, start), (ICalendarProperty::Dtend, end)].map(|(name, time)| {
        let (params, value) = date_time(all_day, time, zone);
        entry(name, params, value)
    });
    replace(component, &[ICalendarProperty::Dtstart, ICalendarProperty::Dtend, ICalendarProperty::Duration], entries);
}

// A new rule drops the dates the old one added or left out.
// A rule kept as it was, moved by `days`: its weekdays go with it, a single day of the month and month
// become `first`'s.
fn shift_rule(component: &mut ICalendarComponent, days: i64, first: NaiveDate) {
    const ORDER: [ICalendarWeekday; 7] = [
        ICalendarWeekday::Sunday,
        ICalendarWeekday::Monday,
        ICalendarWeekday::Tuesday,
        ICalendarWeekday::Wednesday,
        ICalendarWeekday::Thursday,
        ICalendarWeekday::Friday,
        ICalendarWeekday::Saturday,
    ];
    let Some(entry) = component.property_mut(&ICalendarProperty::Rrule) else { return };
    let Some(ICalendarValue::RecurrenceRule(rule)) = entry.values.first_mut() else { return };
    for day in &mut rule.byday {
        let at = ORDER.iter().position(|weekday| *weekday == day.weekday).unwrap_or(0) as i64;
        day.weekday = ORDER[(at + days).rem_euclid(7) as usize];
    }
    if let [day] = rule.bymonthday.as_mut_slice()
        && *day > 0
    {
        *day = first.day() as i8;
    }
    if let [month] = rule.bymonth.as_mut_slice() {
        *month = ICalendarMonth::new(first.month() as u8, false);
    }
}

fn write_rule(component: &mut ICalendarComponent, event: &CalendarEvent) {
    let rule = rule(event)
        .map(|rule| entry(ICalendarProperty::Rrule, Vec::new(), ICalendarValue::RecurrenceRule(Box::new(rule))));
    replace(component, &[ICalendarProperty::Rrule, ICalendarProperty::Rdate, ICalendarProperty::Exdate], rule);
}

fn events(ical: &ICalendar) -> impl Iterator<Item = usize> + '_ {
    (ical.components.iter().enumerate())
        .filter(|(_, component)| component.component_type == ICalendarComponentType::VEvent)
        .map(|(at, _)| at)
}

// The VEVENT that is not one changed event of a series.
fn master(ical: &ICalendar) -> Result<usize> {
    events(ical)
        .find(|at| !ical.components[*at].is_recurrence_override())
        .ok_or_else(|| other("the event on the server could not be read"))
}

// Where the event shown at `start` comes from, with its RECURRENCE-ID in the series' own form.
fn occurrence(ical: &ICalendar, start: i64) -> Result<(usize, ICalendarEntry)> {
    let found = ical.expand_dates(Tz::Floating, OCCURRENCES).events.into_iter().find(|found| {
        let component = &ical.components[found.comp_id as usize];
        component.component_type == ICalendarComponentType::VEvent
            && start_of(ical, found.comp_id, &found.start) == Some(start)
    });
    let found = found.ok_or_else(changed_elsewhere)?;
    let (at, component) = (found.comp_id as usize, &ical.components[found.comp_id as usize]);
    if let Some(id) = component.property(&ICalendarProperty::RecurrenceId) {
        return Ok((at, id.clone()));
    }
    let first = component.property(&ICalendarProperty::Dtstart).ok_or_else(changed_elsewhere)?;
    let wall = found.start.naive_local().and_utc().timestamp();
    let value = match first.values.first().and_then(ICalendarValue::as_partial_date_time) {
        Some(date) if !date.has_time() => PartialDateTime::from_date_timestamp(wall),
        Some(date) if date.tz_hour.is_some() => PartialDateTime::from_utc_timestamp(found.start.timestamp()),
        _ => PartialDateTime::from_naive_timestamp(wall),
    };
    Ok((at, entry(ICalendarProperty::RecurrenceId, first.params.clone(), value.into())))
}

// Out of the file: the writer only follows the calendar's list.
fn unlink(ical: &mut ICalendar, at: usize) {
    ical.components[0].component_ids.retain(|id| *id as usize != at);
}

// What changed since `before` written into the event's VEVENTs; the rest stays as it was.
fn change(
    ical: &mut ICalendar,
    before: Option<&CalendarEvent>,
    event: &CalendarEvent,
    series: bool,
    zone: Option<&str>,
) -> Result<()> {
    let times = before
        .is_none_or(|before| (before.start, before.end, before.all_day) != (event.start, event.end, event.all_day));
    let ruled = before.map_or(event.repeats(), |before| !before.same_rule(event));
    let master = master(ical)?;
    let repeating = events(ical).any(|at| ical.components[at].is_recurrent_or_override());
    match before {
        Some(before) if repeating && !series => {
            let (mut at, id) = occurrence(ical, before.start)?;
            if at == master {
                // The one event becomes a copy of the series' own, at its own time.
                let mut copy = ical.components[master].clone();
                let series_only = [ICalendarProperty::Rrule, ICalendarProperty::Rdate, ICalendarProperty::Exdate];
                replace(&mut copy, &series_only, [id]);
                write_times(&mut copy, event.all_day, event.start, event.end, zone);
                ical.components.push(copy);
                at = ical.components.len() - 1;
                ical.components[0].component_ids.push(at as u32);
            } else if times {
                write_times(&mut ical.components[at], event.all_day, event.start, event.end, zone);
            }
            write_texts(&mut ical.components[at], Some(before), event);
        }
        Some(before) if repeating => {
            let all: Vec<usize> = events(ical).collect();
            for at in all {
                write_texts(&mut ical.components[at], Some(before), event);
            }
            if times || ruled {
                // As Outlook: a new time or rule drops the events changed or left out one by one.
                for at in events(ical).filter(|at| *at != master).collect::<Vec<_>>() {
                    unlink(ical, at);
                }
                replace(&mut ical.components[master], &[ICalendarProperty::Exdate], []);
            }
            if times {
                // The series moves as the shown event did, in local time.
                let resolver = ical.build_tz_resolver();
                let first = ical.components[master].property(&ICalendarProperty::Dtstart);
                let first = first.and_then(|entry| {
                    let date = entry.values.first()?.as_partial_date_time()?;
                    timestamp(&date.to_date_time_with_tz(resolver.resolve_or_default(entry.tz_id()))?)
                });
                let shift = local(event.start).zip(local(before.start)).map(|(to, from)| to - from);
                let start = first.and_then(local).zip(shift).and_then(|(first, shift)| local_time(first + shift));
                let start = start.ok_or_else(changed_elsewhere)?;
                let end = start + (event.end - event.start);
                write_times(&mut ical.components[master], event.all_day, start, end, zone);
                let days =
                    local(event.start).zip(local(before.start)).map(|(to, from)| (to.date() - from.date()).num_days());
                if let (Repeat::Other, Some(days), Some(first)) = (event.repeat, days, local(start)) {
                    shift_rule(&mut ical.components[master], days, first.date());
                }
            }
            if event.repeat != Repeat::Other && (times || ruled) {
                write_rule(&mut ical.components[master], event);
            }
        }
        _ => {
            let component = &mut ical.components[master];
            write_texts(component, before, event);
            if times {
                write_times(component, event.all_day, event.start, event.end, zone);
            }
            if ruled {
                write_rule(component, event);
            }
        }
    }
    if before.is_none_or(|before| before.reminder != event.reminder) {
        let at = match before {
            Some(before) if repeating && !series => {
                occurrence(ical, event.start).or_else(|_| occurrence(ical, before.start))?.0
            }
            _ => master,
        };
        write_reminder(ical, at, event.reminder);
    }
    bump(ical);
    ical.add_missing_timezones();
    Ok(())
}

// Leaves the event shown at `start` out of its series.
fn skip(ical: &mut ICalendar, start: i64) -> Result<()> {
    let (at, id) = occurrence(ical, start)?;
    let master = master(ical)?;
    if at != master {
        unlink(ical, at);
    }
    ical.components[master].entries.push(ICalendarEntry { name: ICalendarProperty::Exdate, ..id });
    bump(ical);
    Ok(())
}

// Only over the version read; none when the server gave none.
fn matching(event: &CalendarEvent) -> impl Iterator<Item = (HeaderName, &str)> {
    (!event.version.is_empty()).then_some((IF_MATCH, event.version.as_str())).into_iter()
}

// A file's address in the calendar's collection.
fn in_calendar(calendar: &str, name: &str) -> Result<Url> {
    let mut calendar = Url::parse(calendar).map_err(other)?;
    if !calendar.path().ends_with('/') {
        calendar.set_path(&format!("{}/", calendar.path()));
    }
    calendar.join(name).map_err(other)
}

fn new_calendar(uid: &str) -> Result<ICalendar> {
    let text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Sirona Mail//EN\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    ICalendar::parse(&text).map_err(|_| other("the new event could not be written"))
}

// RFC 6638: one VFREEBUSY request for everyone.
fn free_busy_request(me: &Mailbox, addresses: &[String], start: i64, end: i64) -> String {
    let attendees: String = addresses.iter().map(|address| format!("ATTENDEE:mailto:{address}\r\n")).collect();
    let uid = format!("{:016x}", getrandom::u64().unwrap_or_default());
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Sirona Mail//EN\r\nMETHOD:REQUEST\r\nBEGIN:VFREEBUSY\r\nUID:{uid}\r\n\
         DTSTAMP:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nORGANIZER:mailto:{}\r\n{attendees}END:VFREEBUSY\r\nEND:VCALENDAR\r\n",
        stamp(chrono::Utc::now().timestamp()),
        stamp(start),
        stamp(end),
        me.address
    )
}

// An iCalendar UTC time or a duration after `from`, in seconds.
fn period_end(from: i64, text: &str) -> Option<i64> {
    if let Some(duration) = text.strip_prefix('P') {
        let (mut seconds, mut number) = (0i64, 0i64);
        for c in duration.chars() {
            match c {
                '0'..='9' => number = number * 10 + i64::from(c as u8 - b'0'),
                'W' => (seconds, number) = (seconds + number * 604_800, 0),
                'D' => (seconds, number) = (seconds + number * 86_400, 0),
                'H' => (seconds, number) = (seconds + number * 3600, 0),
                'M' => (seconds, number) = (seconds + number * 60, 0),
                'S' => (seconds, number) = (seconds + number, 0),
                _ => {}
            }
        }
        return Some(from + seconds);
    }
    utc_stamp(text)
}

fn utc_stamp(text: &str) -> Option<i64> {
    NaiveDateTime::parse_from_str(text.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok().map(|at| at.and_utc().timestamp())
}

fn free_busy_response(text: &str, start: i64, end: i64) -> Vec<Busy> {
    let Ok(document) = Document::parse(text) else { return Vec::new() };
    let answers = document.descendants().filter(|node| node.has_tag_name((CALDAV, "response")));
    answers
        .filter_map(|answer| {
            let child = |name: &str| answer.descendants().find(|node| node.has_tag_name((CALDAV, name)));
            let recipient = child("recipient")?
                .descendants()
                .find_map(|node| node.text().filter(|text| !text.trim().is_empty()))?;
            let address = recipient.trim().trim_start_matches("mailto:").trim_start_matches("MAILTO:").to_string();
            let ok = child("request-status")
                .and_then(|node| node.text())
                .is_some_and(|status| status.trim().starts_with('2'));
            let data = child("calendar-data").and_then(|node| node.text()).filter(|_| ok);
            let spans = data.map(|data| {
                let unfolded = data.replace("\r\n ", "").replace("\n ", "");
                let lines =
                    unfolded.lines().filter(|line| line.starts_with("FREEBUSY") && !line.contains("FBTYPE=FREE"));
                lines
                    .filter_map(|line| line.split_once(':').map(|(_, value)| value.trim().to_string()))
                    .flat_map(|value| value.split(',').map(str::to_string).collect::<Vec<_>>())
                    .filter_map(|period| {
                        let (from, to) = period.split_once('/')?;
                        let from = utc_stamp(from)?;
                        Some((from.max(start), period_end(from, to)?.min(end)))
                    })
                    .filter(|(from, to)| from < to)
                    .collect()
            });
            Some((address, spans))
        })
        .collect()
}

fn items(found: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    found["items"].as_array().into_iter().flatten()
}

// Google's freeBusy answer; someone it can't see into (another domain's, unshared) is unknown.
fn google_busy(found: &serde_json::Value, addresses: &[String]) -> Vec<Busy> {
    let at = |value: &serde_json::Value| {
        chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok().map(|time| time.timestamp())
    };
    let busy = |address: &String| {
        let calendar = &found["calendars"][address.as_str()];
        if calendar["errors"].as_array().is_some_and(|errors| !errors.is_empty()) {
            return None;
        }
        let times = calendar["busy"].as_array()?;
        Some(times.iter().filter_map(|time| Some((at(&time["start"])?, at(&time["end"])?))).collect())
    };
    addresses.iter().map(|address| (address.clone(), busy(address))).collect()
}

fn google_task(list: &str, found: &serde_json::Value) -> Option<Task> {
    Some(Task {
        id: found["id"].as_str()?.into(),
        list: list.into(),
        title: found["title"].as_str().unwrap_or_default().into(),
        notes: found["notes"].as_str().unwrap_or_default().into(),
        // Google keeps only the day, as midnight UTC.
        due: found["due"].as_str().and_then(|due| due.get(..10)).map(str::to_string),
        done: found["status"] == "completed",
        version: String::new(),
    })
}

fn google_task_body(task: &Task) -> serde_json::Value {
    serde_json::json!({
        "title": task.title,
        "notes": task.notes,
        "due": task.due.as_ref().map(|day| format!("{day}T00:00:00.000Z")),
        "status": if task.done { "completed" } else { "needsAction" },
    })
}

fn task(list: &str, id: String, version: String, text: &str) -> Option<Task> {
    let ical = ICalendar::parse(text).ok()?;
    let todo = ical.components.iter().find(|component| component.component_type == ICalendarComponentType::VTodo)?;
    let value = |name: ICalendarProperty| todo.entries.iter().find(|entry| entry.name == name)?.values.first();
    let text = |name| value(name).and_then(|value| value.as_text()).unwrap_or_default().to_string();
    let due = match value(ICalendarProperty::Due) {
        Some(ICalendarValue::PartialDateTime(due)) => {
            Some(format!("{:04}-{:02}-{:02}", due.year?, due.month?, due.day?))
        }
        _ => None,
    };
    let done = matches!(value(ICalendarProperty::Status), Some(ICalendarValue::Status(ICalendarStatus::Completed)))
        || value(ICalendarProperty::Completed).is_some();
    let (title, notes) = (text(ICalendarProperty::Summary), text(ICalendarProperty::Description));
    Some(Task { id, list: list.to_string(), title, notes, due, done, version })
}

// The task's own lines; the file's other lines stay as they were.
fn task_lines(task: &Task) -> String {
    let mut lines = format!("SUMMARY:{}\r\n", card_text(&task.title));
    if !task.notes.trim().is_empty() {
        lines += &format!("DESCRIPTION:{}\r\n", card_text(&task.notes));
    }
    if let Some(due) = &task.due {
        lines += &format!("DUE;VALUE=DATE:{}\r\n", due.replace('-', ""));
    }
    let status = if task.done { "COMPLETED" } else { "NEEDS-ACTION" };
    lines += &format!("STATUS:{status}\r\n");
    if task.done {
        lines += &format!("COMPLETED:{}\r\nPERCENT-COMPLETE:100\r\n", stamp(chrono::Utc::now().timestamp()));
    }
    lines
}

fn new_task_text(uid: &str, task: &Task) -> String {
    let now = stamp(chrono::Utc::now().timestamp());
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Sirona Mail//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\nDTSTAMP:{now}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
        task_lines(task)
    )
}

fn changed_task_text(text: &str, task: &Task) -> Result<String> {
    let mut ical = ICalendar::parse(text).map_err(|_| other("the task could not be read"))?;
    let fresh = ICalendar::parse(new_task_text("x", task)).map_err(|_| other("the task could not be written"))?;
    let owned = [
        ICalendarProperty::Summary,
        ICalendarProperty::Description,
        ICalendarProperty::Due,
        ICalendarProperty::Status,
        ICalendarProperty::Completed,
        ICalendarProperty::PercentComplete,
    ];
    let is_todo = |component: &&ICalendarComponent| component.component_type == ICalendarComponentType::VTodo;
    let lines = fresh.components.iter().find(is_todo).map(|todo| todo.entries.clone()).unwrap_or_default();
    let todo = ical.components.iter_mut().find(|component| component.component_type == ICalendarComponentType::VTodo);
    let todo = todo.ok_or_else(|| other("the file holds no task"))?;
    replace(todo, &owned, lines.into_iter().filter(|line| owned.contains(&line.name)));
    Ok(ical.to_string())
}

fn contact(id: String, version: String, text: &str) -> Option<Contact> {
    let card = VCard::parse(text).ok()?;
    let values = |property: VCardProperty| -> Vec<String> {
        card.properties(&property)
            .filter_map(|entry| entry.values.first()?.as_text())
            .map(|value| value.trim().trim_start_matches("tel:").to_string())
            .filter(|value| !value.is_empty())
            .collect()
    };
    let group = card.entries.iter().any(|entry| {
        let kind = match &entry.name {
            VCardProperty::Kind => true,
            VCardProperty::Other(name) => name.eq_ignore_ascii_case("X-ADDRESSBOOKSERVER-KIND"),
            _ => false,
        };
        kind && entry
            .values
            .first()
            .and_then(|value| value.as_text())
            .is_some_and(|kind| kind.eq_ignore_ascii_case("group"))
    });
    if group {
        return None;
    }
    let organization = values(VCardProperty::Org).into_iter().next().unwrap_or_default();
    let emails = values(VCardProperty::Email);
    let phones = values(VCardProperty::Tel);
    let name = values(VCardProperty::Fn)
        .into_iter()
        .next()
        .or_else(|| (!organization.is_empty()).then(|| organization.clone()))
        .or_else(|| emails.first().cloned())
        .or_else(|| phones.first().cloned())?;
    let photo = card.properties(&VCardProperty::Photo).find_map(|entry| match entry.values.first()? {
        calcard::vcard::VCardValue::Binary(data) => Some(data.data.clone()),
        _ => None,
    });
    let birthday = card.properties(&VCardProperty::Bday).find_map(|entry| match entry.values.first()? {
        calcard::vcard::VCardValue::PartialDateTime(date) => {
            let (month, day) = (date.month?, date.day?);
            Some(match date.year {
                Some(year) => format!("{year:04}-{month:02}-{day:02}"),
                None => format!("--{month:02}-{day:02}"),
            })
        }
        value => value.as_text().and_then(sm_core::birthdays::parse).map(|(year, month, day)| match year {
            Some(year) => format!("{year:04}-{month:02}-{day:02}"),
            None => format!("--{month:02}-{day:02}"),
        }),
    });
    Some(Contact {
        id,
        name,
        organization,
        emails,
        phones,
        version,
        photo: photo.unwrap_or_default(),
        members: Vec::new(),
        book: String::new(),
        birthday: birthday.unwrap_or_default(),
    })
}

// A group card's name and members: UIDs, `urn:uuid:`s or `mailto:`s.
fn group(text: &str) -> Option<(String, Vec<String>)> {
    let card = VCard::parse(text).ok()?;
    let text_of =
        |entry: &calcard::vcard::VCardEntry| entry.values.first()?.as_text().map(|value| value.trim().to_string());
    let is_group = card.entries.iter().any(|entry| {
        let kind = match &entry.name {
            VCardProperty::Kind => true,
            VCardProperty::Other(name) => name.eq_ignore_ascii_case("X-ADDRESSBOOKSERVER-KIND"),
            _ => false,
        };
        kind && text_of(entry).is_some_and(|kind| kind.eq_ignore_ascii_case("group"))
            || matches!(entry.values.first(), Some(calcard::vcard::VCardValue::Kind(calcard::vcard::VCardKind::Group)))
    });
    if !is_group {
        return None;
    }
    let name = card.properties(&VCardProperty::Fn).find_map(text_of).unwrap_or_default();
    let members = card.entries.iter().filter(|entry| match &entry.name {
        VCardProperty::Member => true,
        VCardProperty::Other(name) => name.eq_ignore_ascii_case("X-ADDRESSBOOKSERVER-MEMBER"),
        _ => false,
    });
    Some((name, members.filter_map(text_of).collect()))
}

fn card_uid(text: &str) -> Option<String> {
    let card = VCard::parse(text).ok()?;
    card.properties(&VCardProperty::Uid)
        .find_map(|entry| entry.values.first()?.as_text().map(|uid| uid.trim().to_string()))
}

// Cards (id, version, text) as contacts, groups with their members found among the others.
fn cards_contacts(cards: Vec<(String, String, String)>) -> Vec<Contact> {
    let mut people: Vec<(Option<String>, Contact)> = Vec::new();
    let mut groups = Vec::new();
    for (id, version, text) in cards {
        match group(&text) {
            Some((name, members)) => groups.push((id, version, name, members)),
            None => people.extend(contact(id, version, &text).map(|contact| (card_uid(&text), contact))),
        }
    }
    let member = |reference: &String| -> Option<Mailbox> {
        if let Some(address) = reference.strip_prefix("mailto:") {
            return Some(Mailbox { name: String::new(), address: address.to_string() });
        }
        let uid = reference.strip_prefix("urn:uuid:").unwrap_or(reference);
        let (_, person) = people.iter().find(|(own, _)| own.as_deref() == Some(uid))?;
        Some(Mailbox { name: person.name.clone(), address: person.emails.first()?.clone() })
    };
    let groups: Vec<Contact> = groups
        .iter()
        .filter(|(.., name, _)| !name.is_empty())
        .map(|(id, version, name, members)| Contact {
            id: id.clone(),
            name: name.clone(),
            version: version.clone(),
            members: members.iter().filter_map(member).collect(),
            ..Contact::default()
        })
        .collect();
    people.into_iter().map(|(_, contact)| contact).chain(groups).collect()
}

// A `.vcf` file's people; groups are left out.
pub fn file_contacts(text: &str) -> Vec<Contact> {
    let cards = text.split("BEGIN:VCARD").skip(1);
    cards.filter_map(|card| contact(String::new(), String::new(), &format!("BEGIN:VCARD{card}"))).collect()
}

pub fn contacts_text(contacts: &[Contact]) -> String {
    let uid = |at: usize, contact: &Contact| {
        let named = contact.id.rsplit('/').next().map(|name| name.trim_end_matches(".vcf")).unwrap_or_default();
        if named.is_empty() { format!("sironamail-{at}") } else { named.to_string() }
    };
    contacts.iter().enumerate().map(|(at, contact)| new_card(&uid(at, contact), contact)).collect()
}

fn card_text(value: &str) -> String {
    value.trim().replace('\\', "\\\\").replace(',', "\\,").replace(';', "\\;").replace('\n', "\\n")
}

// The card lines of these properties; N puts the family name, the last word, first.
fn card_lines(contact: &Contact, names: &[&str]) -> Vec<String> {
    let name = contact.name.trim();
    let n = match name.rsplit_once(' ') {
        Some((given, family)) => format!("N:{};{};;;", card_text(family), card_text(given)),
        None => format!("N:{};;;;", card_text(name)),
    };
    let mut lines = Vec::new();
    for property in names {
        match *property {
            "FN" => lines.push(format!("FN:{}", card_text(name))),
            "N" => lines.push(n.clone()),
            "ORG" if !contact.organization.trim().is_empty() => {
                lines.push(format!("ORG:{}", card_text(&contact.organization)))
            }
            "EMAIL" => {
                lines.extend(contact.emails.iter().map(|email| format!("EMAIL;TYPE=INTERNET:{}", card_text(email))))
            }
            "TEL" => lines.extend(contact.phones.iter().map(|phone| format!("TEL:{}", card_text(phone)))),
            _ => {}
        }
    }
    lines
}

const CARD_PROPERTIES: [&str; 5] = ["FN", "N", "ORG", "EMAIL", "TEL"];

// vCard 3.0's inline picture, folded at 75 octets.
fn photo_line(photo: &[u8]) -> Option<String> {
    use base64::Engine;
    let kind = sm_core::preview::picture_kind(photo)?.to_uppercase();
    let line = format!("PHOTO;ENCODING=b;TYPE={kind}:{}", base64::engine::general_purpose::STANDARD.encode(photo));
    let pieces: Vec<&str> =
        line.as_bytes().chunks(74).map(|piece| std::str::from_utf8(piece).unwrap_or_default()).collect();
    Some(pieces.join("\r\n "))
}

fn new_card(uid: &str, contact: &Contact) -> String {
    let mut lines = card_lines(contact, &CARD_PROPERTIES);
    lines.extend(photo_line(&contact.photo));
    let lines = lines.join("\r\n");
    format!("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{uid}\r\n{lines}\r\nEND:VCARD\r\n")
}

// The changed properties written anew; every other line stays as it was.
fn rewrite_card(text: &str, before: &Contact, contact: &Contact) -> String {
    let changed: Vec<&str> = CARD_PROPERTIES
        .into_iter()
        .filter(|property| match *property {
            "FN" | "N" => before.name != contact.name,
            "ORG" => before.organization != contact.organization,
            "EMAIL" => before.emails != contact.emails,
            _ => before.phones != contact.phones,
        })
        .collect();
    let unfolded = text.replace("\r\n ", "").replace("\r\n\t", "").replace("\n ", "").replace("\n\t", "");
    let name = |line: &str| {
        let name = line.split([';', ':']).next().unwrap_or_default();
        name.rsplit('.').next().unwrap_or_default().to_ascii_uppercase()
    };
    let mut lines: Vec<String> = unfolded
        .lines()
        .filter(|line| !line.is_empty() && name(line) != "END" && !changed.contains(&name(line).as_str()))
        .filter(|line| before.photo == contact.photo || name(line) != "PHOTO")
        .map(str::to_string)
        .collect();
    lines.extend(card_lines(contact, &changed));
    if before.photo != contact.photo {
        lines.extend(photo_line(&contact.photo));
    }
    lines.push("END:VCARD".into());
    lines.join("\r\n") + "\r\n"
}

// A group's member lines: each person's card by its UID where one has the address, else the address.
// Apple's groups hold cards only; the addresses without one come back as the error.
fn member_lines(apple: bool, members: &[Mailbox], uids: &HashMap<String, String>) -> Result<Vec<String>> {
    let (mut lines, mut cardless) = (Vec::new(), Vec::new());
    for member in members {
        match (apple, uids.get(&member.address.to_lowercase())) {
            (true, Some(uid)) => lines.push(format!("X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:{uid}")),
            (true, None) => cardless.push(member.address.clone()),
            (false, Some(uid)) => lines.push(format!("MEMBER:urn:uuid:{uid}")),
            (false, None) => lines.push(format!("MEMBER:mailto:{}", member.address)),
        }
    }
    match cardless.is_empty() {
        true => Ok(lines),
        false => Err(other(sm_core::t!("contacts.group.no_card", addresses = cardless.join(", ")))),
    }
}

fn new_group(uid: &str, contact: &Contact, apple: bool, members: &[String]) -> String {
    let (version, kind) = if apple { ("3.0", "X-ADDRESSBOOKSERVER-KIND") } else { ("4.0", "KIND") };
    let lines = [card_lines(contact, &["FN", "N"]), members.to_vec()].concat().join("\r\n");
    format!("BEGIN:VCARD\r\nVERSION:{version}\r\nUID:{uid}\r\n{kind}:group\r\n{lines}\r\nEND:VCARD\r\n")
}

// The name as for a person; the member lines all written anew.
fn rewrite_group(text: &str, before: &Contact, contact: &Contact, members: &[String]) -> String {
    let member = |line: &str| {
        let name = line.split([';', ':']).next().unwrap_or_default().to_ascii_uppercase();
        name == "MEMBER" || name == "X-ADDRESSBOOKSERVER-MEMBER" || name == "END"
    };
    let kept = rewrite_card(text, before, contact);
    let lines = kept.lines().filter(|line| !member(line)).map(str::to_string);
    lines.chain(members.iter().cloned()).chain(["END:VCARD".to_string()]).collect::<Vec<_>>().join("\r\n") + "\r\n"
}

impl DavBackend {
    pub fn new(settings: DavSettings) -> Self {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|error| error.to_string());
        Self { settings, password: None, client, home: None, invitation: Vec::new() }
    }

    pub fn set_secret(&mut self, secret: String) {
        self.password = Some(secret);
    }

    async fn dav(&self, method: &str, url: Url, depth: &str, body: String) -> Result<(Url, String)> {
        self.send(method, url, &[(HeaderName::from_static("depth"), depth), (CONTENT_TYPE, XML)], body).await
    }

    async fn send(
        &self,
        method: &str,
        mut url: Url,
        headers: &[(HeaderName, &str)],
        body: String,
    ) -> Result<(Url, String)> {
        let password = self.password.as_deref().ok_or(Error::Auth(None))?;
        let client = self.client.as_ref().map_err(other)?;
        let method = Method::from_bytes(method.as_bytes()).map_err(other)?;
        let configured = Url::parse(&self.settings.url).map_err(other)?;
        for _ in 0..5 {
            if self.settings.url.starts_with("https:") && url.scheme() != "https" {
                return Err(other(format!("refusing to send the password over plain HTTP to {url}")));
            }
            if self.settings.oauth && url.host_str() != configured.host_str() {
                return Err(other(format!("refusing to send the sign-in to another server: {url}")));
            }
            let request = client.request(method.clone(), url.clone());
            let request = match self.settings.oauth {
                true => request.bearer_auth(password),
                false => request.basic_auth(&self.settings.username, Some(password)),
            };
            let request = headers.iter().fold(request, |request, (name, value)| request.header(name, *value));
            let response = request.body(body.clone()).send().await.map_err(other)?;
            let status = response.status();
            if status.is_redirection() {
                let location = response.headers().get(LOCATION).and_then(|value| value.to_str().ok());
                url = url
                    .join(location.ok_or_else(|| other(format!("{url}: {status} without a location")))?)
                    .map_err(other)?;
            } else if status == StatusCode::UNAUTHORIZED {
                let host = url.host_str().unwrap_or_default();
                let what = if self.settings.oauth { "the sign-in" } else { "the user name or password" };
                return Err(Error::Auth(Some(format!("{host} did not accept {what}"))));
            } else if status.is_success() {
                return Ok((url, response.text().await.map_err(other)?));
            } else if status == StatusCode::NOT_FOUND && method == Method::DELETE {
                return Ok((url, String::new()));
            } else if status == StatusCode::PRECONDITION_FAILED
                || (status == StatusCode::NOT_FOUND && [Method::GET, Method::PUT].contains(&method))
            {
                return Err(changed_elsewhere());
            } else {
                let json = response.headers().get(CONTENT_TYPE).is_some_and(|kind| kind.as_bytes().ends_with(b"json"));
                let text = if json { response.text().await.unwrap_or_default() } else { String::new() };
                if self.settings.oauth && status == StatusCode::FORBIDDEN && text.contains("insufficient") {
                    let host = url.host_str().unwrap_or_default();
                    return Err(Error::Auth(Some(format!(
                        "{host} needs more access. Sign in again and allow calendar and contacts."
                    ))));
                }
                let detail: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                return Err(other(format!("{method} {url}: {status} {detail}").trim_end().to_string()));
            }
        }
        Err(other(format!("too many redirects at {url}")))
    }

    async fn home(&mut self, namespace: &str, name: &str) -> Result<Url> {
        if let Some((_, home)) = self.home.as_ref().filter(|(found, _)| found == name) {
            return Ok(home.clone());
        }
        let home = self.principal_href(namespace, name).await?;
        self.home = Some((name.to_string(), home.clone()));
        Ok(home)
    }

    // A property of the user's principal that names a collection.
    async fn principal_href(&self, namespace: &str, name: &str) -> Result<Url> {
        let mut next = Some(Url::parse(&self.settings.url).map_err(other)?);
        let props = format!(r#"<d:prop><d:current-user-principal/><x:{name} xmlns:x="{namespace}"/></d:prop>"#);
        let mut asked = Vec::new();
        while let Some(url) = next.take().filter(|url| asked.len() < 3 && !asked.contains(url)) {
            let (url, text) = self.dav("PROPFIND", url, "0", xml("d:propfind", &props)).await?;
            let document = Document::parse(&text).map_err(other)?;
            let find = |namespace, name| -> Result<Option<Url>> {
                let href = responses(&document).find_map(|(_, response)| inner_href(prop(response, namespace, name)?));
                href.map(|href| url.join(href).map_err(other)).transpose()
            };
            if let Some(home) = find(namespace, name)? {
                return Ok(home);
            }
            next = find(DAV, "current-user-principal")?;
            asked.push(url);
        }
        Err(other(format!("{} has no {name}", asked.last().map_or(&self.settings.url[..], Url::as_str))))
    }

    async fn multiget(&self, url: &Url, root: &str, data: &str, hrefs: &[String]) -> Result<String> {
        let body = xml(root, &format!("<d:prop>{data}</d:prop>{}", hrefs_xml(hrefs)));
        Ok(self.dav("REPORT", url.clone(), "1", body).await?.1)
    }

    fn after<T>(&mut self, result: Result<T>) -> Result<T> {
        if result.is_err() {
            self.home = None;
        }
        result
    }

    async fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
        let home = self.home(CALDAV, "calendar-home-set").await?;
        let props = "<d:prop><d:resourcetype/><d:displayname/><a:calendar-color/><c:supported-calendar-component-set/><d:current-user-privilege-set/></d:prop>";
        let (url, text) = self.dav("PROPFIND", home, "1", xml("d:propfind", props)).await?;
        calendars(&url, &text)
    }

    async fn ask_free_busy(&mut self, me: &Mailbox, addresses: &[String], start: i64, end: i64) -> Result<Vec<Busy>> {
        if self.settings.url.contains(GOOGLE_DAV) {
            let time = |at: i64| chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().to_rfc3339();
            let items: Vec<_> = addresses.iter().map(|address| serde_json::json!({ "id": address })).collect();
            let body = serde_json::json!({ "timeMin": time(start), "timeMax": time(end), "items": items });
            return Ok(google_busy(&self.google(Method::POST, "freeBusy", Some(body)).await?, addresses));
        }
        let outbox = self.principal_href(CALDAV, "schedule-outbox-URL").await.map_err(|error| match error {
            Error::Other(_) => other("this calendar server does not tell when others are free"),
            error => error,
        })?;
        let body = free_busy_request(me, addresses, start, end);
        let headers = [(CONTENT_TYPE, ICS)];
        let (_, text) = self.send("POST", outbox, &headers, body).await?;
        Ok(free_busy_response(&text, start, end))
    }

    async fn list_tasks(&mut self) -> Result<sm_core::Tasks> {
        let home = self.home(CALDAV, "calendar-home-set").await?;
        let props = "<d:prop><d:resourcetype/><d:displayname/><c:supported-calendar-component-set/></d:prop>";
        let (url, text) = self.dav("PROPFIND", home, "1", xml("d:propfind", props)).await?;
        let (lists, said) = (collections(&url, &text, "VTODO", false)?, collections(&url, &text, "VTODO", true)?);
        let mut tasks = Vec::new();
        for list in &lists {
            let query = r#"<d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VTODO"/></c:comp-filter></c:filter>"#;
            let url = Url::parse(&list.id).map_err(other)?;
            let (url, text) = self.dav("REPORT", url, "1", xml("c:calendar-query", query)).await?;
            for (href, etag, data) in data(&text, CALDAV, "calendar-data")? {
                let href = url.join(&href).map_or(href, |url| url.to_string());
                tasks.extend(task(&list.id, href, etag, &data));
            }
        }
        // Calendars that don't say what they take count when they hold tasks.
        // iCloud marks lists moved to the new Reminders with ⚠ and leaves only a note in them.
        let upgraded = |list: &Calendar| list.name.trim_end().ends_with('⚠');
        let kept =
            |list: &Calendar| !upgraded(list) && (said.contains(list) || tasks.iter().any(|task| task.list == list.id));
        let lists: Vec<TaskList> = lists
            .iter()
            .filter(|list| kept(list))
            .map(|list| TaskList { id: list.id.clone(), name: list.name.clone() })
            .collect();
        let tasks = tasks.into_iter().filter(|task| lists.iter().any(|list| list.id == task.list)).collect();
        Ok((lists, tasks))
    }

    async fn write_task(&mut self, before: Option<&Task>, task: &Task) -> Result<()> {
        let Some(before) = before.filter(|before| !before.id.is_empty()) else {
            let uid = format!("{:016x}{:016x}", getrandom::u64().map_err(other)?, getrandom::u64().map_err(other)?);
            let url = in_calendar(&task.list, &format!("{uid}.ics"))?;
            let headers = [(CONTENT_TYPE, ICS), (IF_NONE_MATCH, "*")];
            return self.send("PUT", url, &headers, new_task_text(&uid, task)).await.map(drop);
        };
        let url = Url::parse(&before.id).map_err(other)?;
        let (_, text) = self.send("GET", url.clone(), &[], String::new()).await?;
        let version = (!before.version.is_empty()).then_some((IF_MATCH, before.version.as_str()));
        let headers: Vec<_> = [(CONTENT_TYPE, ICS)].into_iter().chain(version).collect();
        self.send("PUT", url, &headers, changed_task_text(&text, task)?).await.map(drop)
    }

    async fn list_events(&mut self, calendar: &str, start: i64, end: i64) -> Result<Vec<CalendarEvent>> {
        let url = Url::parse(calendar).map_err(other)?;
        let filter = format!(
            r#"<d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{}" end="{}"/></c:comp-filter></c:comp-filter></c:filter>"#,
            stamp(start),
            stamp(end)
        );
        let (url, text) = self.dav("REPORT", url, "1", xml("c:calendar-query", &filter)).await?;
        let mut events = Vec::new();
        for batch in members(&text)?.chunks(BATCH) {
            let text = self.multiget(&url, "c:calendar-multiget", "<d:getetag/><c:calendar-data/>", batch).await?;
            for (href, etag, data) in data(&text, CALDAV, "calendar-data")? {
                let href = url.join(&href).map_or(href, |url| url.to_string());
                events.extend(occurrences(calendar, &href, &etag, &data, start, end));
            }
        }
        Ok(events)
    }

    // The calendar file holding the event with this UID, with its version and text.
    async fn find_uid(&mut self, uid: &str) -> Result<Option<(Url, String, String)>> {
        let filter = format!(
            r#"<d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:prop-filter name="UID"><c:text-match collation="i;octet">{}</c:text-match></c:prop-filter></c:comp-filter></c:comp-filter></c:filter>"#,
            escaped(uid)
        );
        for calendar in self.list_calendars().await?.into_iter().filter(|calendar| calendar.writable) {
            let url = Url::parse(&calendar.id).map_err(other)?;
            let (url, text) = self.dav("REPORT", url, "1", xml("c:calendar-query", &filter)).await?;
            if let Some((href, etag, data)) = data(&text, CALDAV, "calendar-data")?.into_iter().next() {
                return Ok(Some((url.join(&href).map_err(other)?, etag, data)));
            }
        }
        Ok(None)
    }

    // Already in a calendar: changed there, and the organizer told by mail unless the server schedules itself.
    // Otherwise it is added (unless declined), and the organizer is to be told by mail.
    async fn answer(&mut self, text: &str, answer: Option<Reply>, me: &Mailbox) -> Result<bool> {
        let found = invitation(text).ok_or_else(|| other("the invitation could not be read"))?;
        let kept = self.find_uid(&found.uid).await?;
        let unreadable = || other("the invitation could not be read");
        let incoming = ICalendar::parse(text).map_err(|_| unreadable())?;
        let one =
            events(&incoming).any(|at| incoming.components[at].property(&ICalendarProperty::RecurrenceId).is_some());
        match (kept, answer) {
            (Some((url, etag, kept)), None) => {
                let headers: Vec<_> = (!etag.is_empty()).then_some((IF_MATCH, etag.as_str())).into_iter().collect();
                if !one {
                    return self.send("DELETE", url, &headers, String::new()).await.map(|_| false);
                }
                let mut ical = ICalendar::parse(&kept).map_err(|_| unreadable())?;
                skip(&mut ical, found.event.start)?;
                let headers: Vec<_> = [(CONTENT_TYPE, ICS)].into_iter().chain(headers).collect();
                self.send("PUT", url, &headers, ical.to_string()).await.map(|_| false)
            }
            (Some((url, etag, kept)), Some(answer)) => {
                let kept = ICalendar::parse(&kept).map_err(|_| unreadable())?;
                // A newer whole invitation replaces the stored copy; one changed occurrence doesn't.
                let mut ical = match !one && sequence(&incoming) >= sequence(&kept) {
                    true => answered_copy(text, answer, me).ok_or_else(unreadable)?,
                    false => kept,
                };
                set_answer(&mut ical, answer, me);
                let headers: Vec<_> = [(CONTENT_TYPE, ICS)]
                    .into_iter()
                    .chain((!etag.is_empty()).then_some((IF_MATCH, etag.as_str())))
                    .collect();
                self.send("PUT", url, &headers, ical.to_string()).await?;
                Ok(!self.schedules().await)
            }
            (None, None) => Ok(false),
            (None, Some(Reply::Declined)) => Ok(true),
            (None, Some(answer)) => {
                let ical = answered_copy(text, answer, me).ok_or_else(unreadable)?;
                let calendars = self.list_calendars().await?;
                let calendar = calendars
                    .iter()
                    .find(|calendar| calendar.writable)
                    .ok_or_else(|| other("no calendar takes new events"))?;
                let name: String = found.uid.chars().filter(char::is_ascii_alphanumeric).take(60).collect();
                let name = if name.is_empty() { format!("{:016x}", getrandom::u64().map_err(other)?) } else { name };
                let url = in_calendar(&calendar.id, &format!("{name}.ics"))?;
                self.send("PUT", url, &[(CONTENT_TYPE, ICS), (IF_NONE_MATCH, "*")], ical.to_string())
                    .await
                    .map(|_| true)
            }
        }
    }

    // RFC 6638 servers tell the organizer themselves.
    async fn schedules(&self) -> bool {
        let (Some(password), Ok(client), Ok(url)) =
            (self.password.as_deref(), self.client.as_ref(), Url::parse(&self.settings.url))
        else {
            return false;
        };
        let request = client.request(Method::OPTIONS, url);
        let request = match self.settings.oauth {
            true => request.bearer_auth(password),
            false => request.basic_auth(&self.settings.username, Some(password)),
        };
        let Ok(response) = request.send().await else { return false };
        response
            .headers()
            .get_all("dav")
            .iter()
            .any(|value| value.as_bytes().windows(22).any(|word| word == b"calendar-auto-schedule"))
    }

    async fn read(&self, url: Url) -> Result<ICalendar> {
        let (_, text) = self.send("GET", url, &[], String::new()).await?;
        ICalendar::parse(&text).map_err(|_| other("the event on the server could not be read"))
    }

    async fn save_google_calendar(&mut self, before: Option<&Calendar>, calendar: &Calendar) -> Result<()> {
        let summary = serde_json::json!({ "summary": calendar.name });
        let id = match before {
            None => {
                let made = self.google(Method::POST, "calendars", Some(summary)).await?;
                let id = made["id"].as_str().ok_or_else(|| other("Google gave the new calendar no id"))?;
                id.replace('%', "%25").replace('#', "%23").replace('?', "%3F").replace('/', "%2F")
            }
            Some(before) => {
                let url = Url::parse(&before.id).map_err(other)?;
                let id = google_id(&url).ok_or_else(|| other("not a Google calendar"))?;
                if before.name != calendar.name {
                    self.google(Method::PATCH, &format!("calendars/{id}"), Some(summary)).await?;
                }
                id
            }
        };
        let Some(color) = calendar.color.filter(|_| before.is_none_or(|before| before.color != calendar.color)) else {
            return Ok(());
        };
        // The colour is the user's own, in their calendar list; the text on it is asked with it.
        let colors = serde_json::json!({ "backgroundColor": format!("#{color:06x}"), "foregroundColor": "#ffffff" });
        let path = format!("users/me/calendarList/{id}?colorRgbFormat=true");
        self.google(Method::PATCH, &path, Some(colors)).await.map(drop)
    }

    // Google's Calendar API with the account's token, only at its own address.
    async fn google(&self, method: Method, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value> {
        self.google_at(GOOGLE_API, method, path, body).await
    }

    async fn google_at(
        &self,
        api: &str,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let token = self.password.as_deref().ok_or(Error::Auth(None))?;
        let client = self.client.as_ref().map_err(other)?;
        let url = Url::parse(api).and_then(|api| api.join(path)).map_err(other)?;
        let request = client.request(method.clone(), url).bearer_auth(token);
        let request = match body {
            Some(body) => request.header(CONTENT_TYPE, "application/json").body(body.to_string()),
            None => request,
        };
        let response = request.send().await.map_err(other)?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let reply: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        match status {
            _ if status.is_success() => Ok(reply),
            StatusCode::NOT_FOUND | StatusCode::GONE if method == Method::DELETE => Ok(reply),
            StatusCode::UNAUTHORIZED => Err(Error::Auth(Some("Google did not accept the sign-in".into()))),
            // Signed in before tasks needed their scope.
            StatusCode::FORBIDDEN if api == GOOGLE_TASKS => {
                Err(Error::Unoffered("Google did not allow the tasks".into()))
            }
            _ => Err(other(format!("Google: {}", reply["error"]["message"].as_str().unwrap_or(status.as_str())))),
        }
    }

    async fn google_tasks(&self) -> Result<sm_core::Tasks> {
        let found = self.google_at(GOOGLE_TASKS, Method::GET, "users/@me/lists?maxResults=100", None).await?;
        let lists: Vec<TaskList> = items(&found)
            .filter_map(|list| Some(TaskList { id: list["id"].as_str()?.into(), name: list["title"].as_str()?.into() }))
            .collect();
        let mut tasks = Vec::new();
        for list in &lists {
            // shortcut: the first 100 of a list, done ones too.
            let path = format!("lists/{}/tasks?showCompleted=true&showHidden=true&maxResults=100", list.id);
            let found = self.google_at(GOOGLE_TASKS, Method::GET, &path, None).await?;
            tasks.extend(items(&found).filter_map(|task| google_task(&list.id, task)));
        }
        Ok((lists, tasks))
    }

    async fn save_google_task(&self, before: Option<&Task>, task: &Task) -> Result<()> {
        let body = Some(google_task_body(task));
        let (method, path) = match before.filter(|before| !before.id.is_empty()) {
            Some(before) => (Method::PATCH, format!("lists/{}/tasks/{}", before.list, before.id)),
            None => (Method::POST, format!("lists/{}/tasks", task.list)),
        };
        self.google_at(GOOGLE_TASKS, method, &path, body).await.map(drop)
    }

    // Each address book and its name.
    async fn address_books(&mut self) -> Result<Vec<(Url, String)>> {
        let home = self.home(CARDDAV, "addressbook-home-set").await?;
        let props = xml("d:propfind", "<d:prop><d:resourcetype/><d:displayname/></d:prop>");
        let (url, text) = self.dav("PROPFIND", home, "1", props).await?;
        let document = Document::parse(&text).map_err(other)?;
        Ok(responses(&document)
            .filter(|(_, response)| is_collection(*response, CARDDAV, "addressbook"))
            .filter_map(|(href, response)| {
                let name = prop(response, DAV, "displayname").and_then(|node| node.text()).unwrap_or(href);
                Some((url.join(href).ok()?, name.trim().to_string()))
            })
            .collect())
    }

    // Every address in `book` with its card's UID, for a group's members.
    async fn card_uids(&self, book: Url) -> Result<HashMap<String, String>> {
        let props = xml("d:propfind", "<d:prop><d:getetag/></d:prop>");
        let (url, text) = self.dav("PROPFIND", book, "1", props).await?;
        let mut uids = HashMap::new();
        for batch in members(&text)?.chunks(BATCH) {
            let text = self.multiget(&url, "r:addressbook-multiget", "<r:address-data/>", batch).await?;
            for (_, _, card) in data(&text, CARDDAV, "address-data")? {
                let (Some(uid), Some(person)) = (card_uid(&card), contact(String::new(), String::new(), &card)) else {
                    continue;
                };
                uids.extend(person.emails.iter().map(|email| (email.to_lowercase(), uid.clone())));
            }
        }
        Ok(uids)
    }

    async fn write_group(&mut self, before: Option<&Contact>, contact: &Contact) -> Result<()> {
        let Some(before) = before.filter(|before| !before.id.is_empty()) else {
            let books = self.address_books().await?;
            let named = books.iter().find(|(_, name)| !contact.book.is_empty() && *name == contact.book);
            let book = named.or(books.first()).map(|(url, _)| url.clone());
            let book = book.ok_or_else(|| other("there is no address book to add the group to"))?;
            let apple = book.host_str().is_some_and(|host| host.ends_with("icloud.com"));
            let lines = member_lines(apple, &contact.members, &self.card_uids(book.clone()).await?)?;
            let uid = format!("{:016x}{:016x}", getrandom::u64().map_err(other)?, getrandom::u64().map_err(other)?);
            let url = in_calendar(book.as_str(), &format!("{uid}.vcf"))?;
            let headers = [(CONTENT_TYPE, VCF), (IF_NONE_MATCH, "*")];
            return self.send("PUT", url, &headers, new_group(&uid, contact, apple, &lines)).await.map(drop);
        };
        let url = Url::parse(&before.id).map_err(other)?;
        let (_, text) = self.send("GET", url.clone(), &[], String::new()).await?;
        let apple = text.to_ascii_uppercase().contains("X-ADDRESSBOOKSERVER-KIND");
        let lines = member_lines(apple, &contact.members, &self.card_uids(url.join(".").map_err(other)?).await?)?;
        let version = (!before.version.is_empty()).then_some((IF_MATCH, before.version.as_str()));
        let headers: Vec<_> = [(CONTENT_TYPE, VCF)].into_iter().chain(version).collect();
        self.send("PUT", url, &headers, rewrite_group(&text, before, contact, &lines)).await.map(drop)
    }

    // A new contact goes into its book, else the first.
    async fn write_contact(&mut self, before: Option<&Contact>, contact: &Contact) -> Result<()> {
        if !contact.members.is_empty() || before.is_some_and(|before| !before.members.is_empty()) {
            return self.write_group(before, contact).await;
        }
        let Some(before) = before.filter(|before| !before.id.is_empty()) else {
            let books = self.address_books().await?;
            let named = books.iter().find(|(_, name)| !contact.book.is_empty() && *name == contact.book);
            let book = named.or(books.first()).map(|(url, _)| url.clone());
            let book = book.ok_or_else(|| other("there is no address book to add the contact to"))?;
            let uid = format!("{:016x}{:016x}", getrandom::u64().map_err(other)?, getrandom::u64().map_err(other)?);
            let url = in_calendar(book.as_str(), &format!("{uid}.vcf"))?;
            let headers = [(CONTENT_TYPE, VCF), (IF_NONE_MATCH, "*")];
            return self.send("PUT", url, &headers, new_card(&uid, contact)).await.map(drop);
        };
        let url = Url::parse(&before.id).map_err(other)?;
        let (_, text) = self.send("GET", url.clone(), &[], String::new()).await?;
        let version = (!before.version.is_empty()).then_some((IF_MATCH, before.version.as_str()));
        let headers: Vec<_> = [(CONTENT_TYPE, VCF)].into_iter().chain(version).collect();
        self.send("PUT", url, &headers, rewrite_card(&text, before, contact)).await.map(drop)
    }

    async fn list_contacts(&mut self) -> Result<Vec<Contact>> {
        let books = self.address_books().await?;
        let named = books.len() > 1;
        let mut contacts = Vec::new();
        for (book, name) in books {
            let mut cards = Vec::new();
            let props = xml("d:propfind", "<d:prop><d:getetag/></d:prop>");
            let (url, text) = self.dav("PROPFIND", book, "1", props).await?;
            for batch in members(&text)?.chunks(BATCH) {
                let text = self.multiget(&url, "r:addressbook-multiget", "<r:address-data/>", batch).await?;
                cards.extend(
                    data(&text, CARDDAV, "address-data")?
                        .into_iter()
                        .map(|(href, etag, card)| (url.join(&href).map_or(href, |url| url.to_string()), etag, card)),
                );
            }
            let book = if named { name } else { String::new() };
            contacts.extend(cards_contacts(cards).into_iter().map(|contact| Contact { book: book.clone(), ..contact }));
        }
        contacts.sort_by_key(|contact| contact.name.to_lowercase());
        Ok(contacts)
    }
}

impl CalendarBackend for DavBackend {
    fn set_secret(&mut self, secret: String) {
        self.password = Some(secret);
    }

    async fn calendars(&mut self) -> Result<Vec<Calendar>> {
        let result = self.list_calendars().await;
        self.after(result)
    }

    async fn events(&mut self, calendar: &str, start: i64, end: i64) -> Result<Vec<CalendarEvent>> {
        let result = self.list_events(calendar, start, end).await;
        self.after(result)
    }

    async fn save_event(&mut self, before: Option<&CalendarEvent>, event: &CalendarEvent, series: bool) -> Result<()> {
        // A zone, so a weekly 9:00 stays at 9:00 across summer time.
        let zone = event.zone.clone().or_else(sm_core::dates::local_zone);
        let new = [(CONTENT_TYPE, ICS), (IF_NONE_MATCH, "*")];
        let Some(before) = before else {
            let uid = format!("{:016x}{:016x}", getrandom::u64().map_err(other)?, getrandom::u64().map_err(other)?);
            let mut ical = new_calendar(&uid)?;
            change(&mut ical, None, event, series, zone.as_deref())?;
            let url = in_calendar(&event.calendar, &format!("{uid}.ics"))?;
            self.send("PUT", url, &new, ical.to_string()).await?;
            if !event.attendees.is_empty() && !self.schedules().await {
                self.invitation = vec![request_text(ical)];
            }
            return Ok(());
        };
        let url = Url::parse(&before.id).map_err(other)?;
        let mut ical = self.read(url.clone()).await?;
        let moved = before.calendar != event.calendar;
        change(&mut ical, Some(before), event, series || moved, zone.as_deref())?;
        // The app mails it only when the account organizes the event.
        let update = (!event.attendees.is_empty()).then(|| request_text(ical.clone()));
        let dropped = dropped_cancel(&ical, before, event);
        if !moved {
            let headers: Vec<_> = [(CONTENT_TYPE, ICS)].into_iter().chain(matching(before)).collect();
            self.send("PUT", url, &headers, ical.to_string()).await?;
            if (update.is_some() || dropped.is_some()) && !self.schedules().await {
                self.invitation = update.into_iter().chain(dropped).collect();
            }
            return Ok(());
        }
        // The whole file into the other calendar under its own name, then out of this one.
        let name = url.path_segments().and_then(|mut segments| segments.next_back()).unwrap_or_default();
        let name = if name.is_empty() { format!("{}.ics", getrandom::u64().map_err(other)?) } else { name.to_string() };
        let copy = in_calendar(&event.calendar, &name)?;
        self.send("PUT", copy.clone(), &new, ical.to_string()).await?;
        let moved = self.send("DELETE", url, &matching(before).collect::<Vec<_>>(), String::new()).await;
        if moved.is_err() {
            let _ = self.send("DELETE", copy, &[], String::new()).await;
        }
        moved.map(drop)
    }

    async fn delete_event(&mut self, event: &CalendarEvent, series: bool) -> Result<()> {
        let url = Url::parse(&event.id).map_err(other)?;
        let mut headers: Vec<_> = matching(event).collect();
        let invited = !event.attendees.is_empty() && !self.schedules().await;
        if series || !event.repeats() {
            let cancel = if invited { self.read(url.clone()).await.ok().map(cancel_text) } else { None };
            self.send("DELETE", url, &headers, String::new()).await?;
            self.invitation = cancel.into_iter().collect();
            return Ok(());
        }
        let mut ical = self.read(url.clone()).await?;
        skip(&mut ical, event.start)?;
        headers.push((CONTENT_TYPE, ICS));
        self.send("PUT", url, &headers, ical.to_string()).await?;
        // The people get the series again without that day, as an update.
        self.invitation = invited.then(|| request_text(ical)).into_iter().collect();
        Ok(())
    }

    async fn save_calendar(&mut self, before: Option<&Calendar>, calendar: &Calendar) -> Result<()> {
        if self.settings.url.contains(GOOGLE_DAV) {
            return self.save_google_calendar(before, calendar).await;
        }
        let props = calendar_props(before, calendar);
        let Some(before) = before else {
            let home = self.home(CALDAV, "calendar-home-set").await?;
            let url = home.join(&format!("{:016x}/", getrandom::u64().map_err(other)?)).map_err(other)?;
            let only_events =
                r#"<c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>"#;
            let body = xml("c:mkcalendar", &format!("<d:set><d:prop>{props}{only_events}</d:prop></d:set>"));
            self.dav("MKCALENDAR", url.clone(), "0", body).await?;
            // grommunio names the new folder after its address, and takes the name only from a PROPPATCH.
            let body = xml("d:propertyupdate", &format!("<d:set><d:prop>{props}</d:prop></d:set>"));
            return self.dav("PROPPATCH", url, "0", body).await.map(drop);
        };
        if props.is_empty() {
            return Ok(());
        }
        let url = Url::parse(&before.id).map_err(other)?;
        let body = xml("d:propertyupdate", &format!("<d:set><d:prop>{props}</d:prop></d:set>"));
        let (_, text) = self.dav("PROPPATCH", url, "0", body).await?;
        match refusal(&text) {
            Some(status) => Err(other(format!("the server refused the change ({status})"))),
            None => Ok(()),
        }
    }

    fn take_invitation(&mut self) -> Option<String> {
        (!self.invitation.is_empty()).then(|| self.invitation.remove(0))
    }

    async fn free_busy(&mut self, me: &Mailbox, addresses: &[String], start: i64, end: i64) -> Result<Vec<Busy>> {
        let result = self.ask_free_busy(me, addresses, start, end).await;
        self.after(result)
    }

    async fn tasks(&mut self) -> Result<sm_core::Tasks> {
        if self.settings.url.contains(GOOGLE_DAV) {
            return self.google_tasks().await;
        }
        let result = self.list_tasks().await;
        self.after(result)
    }

    async fn save_task(&mut self, before: Option<&Task>, task: &Task) -> Result<()> {
        if self.settings.url.contains(GOOGLE_DAV) {
            return self.save_google_task(before, task).await;
        }
        let result = self.write_task(before, task).await;
        self.after(result)
    }

    async fn delete_task(&mut self, task: &Task) -> Result<()> {
        if self.settings.url.contains(GOOGLE_DAV) {
            let path = format!("lists/{}/tasks/{}", task.list, task.id);
            return self.google_at(GOOGLE_TASKS, Method::DELETE, &path, None).await.map(drop);
        }
        let url = Url::parse(&task.id).map_err(other)?;
        let headers: Vec<_> =
            (!task.version.is_empty()).then_some((IF_MATCH, task.version.as_str())).into_iter().collect();
        let result = self.send("DELETE", url, &headers, String::new()).await.map(drop);
        self.after(result)
    }

    async fn answer_invitation(&mut self, invitation: &str, answer: Option<Reply>, me: &Mailbox) -> Result<bool> {
        let result = self.answer(invitation, answer, me).await;
        self.after(result)
    }

    async fn standing(&mut self, invitation: &str, _: &str, me: &Mailbox) -> Result<Option<Standing>> {
        let Some(uid) = sm_core::ics_uid(invitation) else { return Ok(None) };
        let result = self.find_uid(&uid).await.map(|kept| kept.and_then(|(_, _, kept)| standing(&kept, me)));
        self.after(result)
    }

    async fn take_reply(&mut self, reply: &str, me: &Mailbox) -> Result<bool> {
        let Some(found) = invitation(reply) else { return Ok(false) };
        let Some((url, etag, kept)) = self.find_uid(&found.uid).await? else { return Ok(false) };
        let Some(changed) = with_reply(&kept, reply, me) else { return Ok(false) };
        let headers: Vec<_> =
            [(CONTENT_TYPE, ICS)].into_iter().chain((!etag.is_empty()).then_some((IF_MATCH, etag.as_str()))).collect();
        let result = self.send("PUT", url, &headers, changed).await.map(|_| true);
        self.after(result)
    }

    async fn delete_calendar(&mut self, calendar: &Calendar) -> Result<()> {
        let url = Url::parse(&calendar.id).map_err(other)?;
        if url.host_str() == Some(GOOGLE_DAV) {
            let id = google_id(&url).ok_or_else(|| other("not a Google calendar"))?;
            return self.google(Method::DELETE, &format!("calendars/{id}"), None).await.map(drop);
        }
        self.send("DELETE", url, &[], String::new()).await.map(drop)
    }
}

impl ContactBackend for DavBackend {
    fn set_secret(&mut self, secret: String) {
        self.password = Some(secret);
    }

    async fn contacts(&mut self) -> Result<Vec<Contact>> {
        let result = self.list_contacts().await;
        self.after(result)
    }

    async fn save_contact(&mut self, before: Option<&Contact>, contact: &Contact) -> Result<()> {
        let result = self.write_contact(before, contact).await;
        self.after(result)
    }

    async fn delete_contact(&mut self, contact: &Contact) -> Result<()> {
        let url = Url::parse(&contact.id).map_err(other);
        let version: Vec<_> =
            (!contact.version.is_empty()).then_some((IF_MATCH, contact.version.as_str())).into_iter().collect();
        let result = match url {
            Ok(url) => self.send("DELETE", url, &version, String::new()).await.map(drop),
            Err(error) => Err(error),
        };
        self.after(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_my_answer_in_the_stored_event() {
        let kept = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261216T090000Z\r\n\
DTEND:20261216T100000Z\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:Me@x.com\r\nATTENDEE:mailto:bob@x.com\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";
        let me = |address: &str| Mailbox { name: String::new(), address: address.into() };
        let found = standing(kept, &me("me@x.com")).unwrap();
        assert_eq!((found.answer, found.attendees.len()), (Reply::Accepted, 2));
        assert_eq!(standing(kept, &me("bob@x.com")).unwrap().answer, Reply::Waiting);
    }

    #[test]
    fn reads_googles_free_busy() {
        let found = serde_json::json!({ "calendars": {
            "ann@x.com": { "busy": [{ "start": "2026-12-02T15:00:00Z", "end": "2026-12-02T16:00:00+00:00" }] },
            "bob@y.com": { "errors": [{ "domain": "global", "reason": "notFound" }], "busy": [] },
        }});
        let addresses = ["ann@x.com".to_string(), "bob@y.com".to_string(), "cy@z.com".to_string()];
        let busy = google_busy(&found, &addresses);
        assert_eq!(busy[0], ("ann@x.com".to_string(), Some(vec![(1796223600, 1796227200)])));
        assert_eq!((busy[1].1.clone(), busy[2].1.clone()), (None, None));
    }

    const HOME: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<multistatus xmlns="DAV:">
  <response><href>/1234/calendars/</href>
    <propstat><prop><resourcetype><collection/></resourcetype><displayname>Home</displayname></prop><status>HTTP/1.1 200 OK</status></propstat>
  </response>
  <response><href>/1234/calendars/home/</href>
    <propstat><prop>
      <resourcetype><collection/><calendar xmlns="urn:ietf:params:xml:ns:caldav"/></resourcetype>
      <displayname>Home</displayname>
      <calendar-color xmlns="http://apple.com/ns/ical/">#34AADCFF</calendar-color>
      <supported-calendar-component-set xmlns="urn:ietf:params:xml:ns:caldav"><comp name="VEVENT"/></supported-calendar-component-set>
      <current-user-privilege-set><privilege><read/></privilege><privilege><write/></privilege></current-user-privilege-set>
    </prop><status>HTTP/1.1 200 OK</status></propstat>
  </response>
  <response><href>/1234/calendars/tasks/</href>
    <propstat><prop>
      <resourcetype><collection/><calendar xmlns="urn:ietf:params:xml:ns:caldav"/></resourcetype>
      <displayname>Reminders</displayname>
      <supported-calendar-component-set xmlns="urn:ietf:params:xml:ns:caldav"><comp name="VTODO"/></supported-calendar-component-set>
    </prop><status>HTTP/1.1 200 OK</status></propstat>
  </response>
  <response><href>https://p42-caldav.icloud.com/1234/calendars/work%20%26%20travel/</href>
    <propstat><prop><resourcetype><collection/><calendar xmlns="urn:ietf:params:xml:ns:caldav"/></resourcetype><displayname>Work &amp; travel</displayname><current-user-privilege-set><privilege><read/></privilege></current-user-privilege-set></prop><status>HTTP/1.1 200 OK</status></propstat>
    <propstat><prop><calendar-color xmlns="http://apple.com/ns/ical/"/><supported-calendar-component-set xmlns="urn:ietf:params:xml:ns:caldav"/></prop><status>HTTP/1.1 404 Not Found</status></propstat>
  </response>
</multistatus>"##;

    #[test]
    fn cancels_for_everyone() {
        let ical = ICalendar::parse(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:u\r\nSEQUENCE:2\r\nDTSTART:20270115T090000Z\r\n\
             ORGANIZER:mailto:me@x.com\r\nATTENDEE:mailto:ada@x.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        let text = cancel_text(ical);
        for line in ["METHOD:CANCEL", "STATUS:CANCELLED", "SEQUENCE:3", "ATTENDEE:mailto:ada@x.com"] {
            assert!(text.contains(line), "{text}");
        }
    }

    #[test]
    fn reads_and_writes_google_tasks() {
        let found = serde_json::json!({ "id": "t1", "title": "Call Ada", "status": "needsAction", "due": "2027-01-05T00:00:00.000Z" });
        let task = google_task("l1", &found).unwrap();
        assert_eq!((task.due.as_deref(), task.done, task.list.as_str()), (Some("2027-01-05"), false, "l1"));
        let body = google_task_body(&Task { done: true, ..task });
        assert_eq!(
            (body["status"].as_str(), body["due"].as_str()),
            (Some("completed"), Some("2027-01-05T00:00:00.000Z"))
        );
    }

    #[test]
    fn reads_who_is_busy() {
        let me = Mailbox { name: String::new(), address: "me@x.com".into() };
        let request = free_busy_request(&me, &["ada@x.com".into()], 1_800_000_000, 1_800_086_400);
        assert!(request.contains("ATTENDEE:mailto:ada@x.com") && request.contains("METHOD:REQUEST"), "{request}");
        let answer = r#"<C:schedule-response xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
<C:response><C:recipient><D:href>mailto:ada@x.com</D:href></C:recipient><C:request-status>2.0;Success</C:request-status>
<C:calendar-data>BEGIN:VCALENDAR
BEGIN:VFREEBUSY
FREEBUSY;FBTYPE=BUSY:20270115T080000Z/20270115T090000Z,20270115T120000Z/PT30M
FREEBUSY;FBTYPE=FREE:20270115T100000Z/20270115T110000Z
END:VFREEBUSY
END:VCALENDAR
</C:calendar-data></C:response>
<C:response><C:recipient><D:href>mailto:bob@y.com</D:href></C:recipient><C:request-status>3.7;Invalid user</C:request-status></C:response>
</C:schedule-response>"#;
        let day = utc_stamp("20270115T000000Z").unwrap();
        let found = free_busy_response(answer, day, day + 86_400);
        let eight = day + 8 * 3600;
        assert_eq!(
            found[0],
            ("ada@x.com".into(), Some(vec![(eight, eight + 3600), (eight + 4 * 3600, eight + 4 * 3600 + 1800)]))
        );
        assert_eq!(found[1], ("bob@y.com".into(), None));
    }

    #[test]
    fn reads_and_changes_a_task() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:t1\r\nSUMMARY:Pay rent\r\nDUE;VALUE=DATE:20270101\r\nX-KEEP:yes\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let read = task("list", "t1.ics".into(), "e1".into(), text).unwrap();
        assert_eq!((read.title.as_str(), read.due.as_deref(), read.done), ("Pay rent", Some("2027-01-01"), false));
        let done = Task { done: true, title: "Pay rent, now".into(), due: None, ..read };
        let changed = changed_task_text(text, &done).unwrap();
        assert!(
            changed.contains("X-KEEP:yes") && changed.contains("STATUS:COMPLETED") && !changed.contains("DUE"),
            "{changed}"
        );
        let again = task("list", String::new(), String::new(), &changed).unwrap();
        assert_eq!((again.title.as_str(), again.done), ("Pay rent, now", true));
        let fresh = task(
            "list",
            String::new(),
            String::new(),
            &new_task_text("n", &Task { title: "New".into(), due: Some("2027-02-03".into()), ..Task::default() }),
        )
        .unwrap();
        assert_eq!((fresh.title.as_str(), fresh.due.as_deref(), fresh.done), ("New", Some("2027-02-03"), false));
    }

    #[test]
    fn finds_a_groups_people() {
        let card = |text: &str| ("u".to_string(), String::new(), text.replace('|', "\r\n"));
        let cards = vec![
            card("BEGIN:VCARD|VERSION:4.0|UID:ada-1|FN:Ada|EMAIL:ada@x.com|END:VCARD|"),
            card(
                "BEGIN:VCARD|VERSION:4.0|KIND:group|FN:Team|MEMBER:urn:uuid:ada-1|MEMBER:mailto:bob@y.com|MEMBER:urn:uuid:gone|END:VCARD|",
            ),
            card(
                "BEGIN:VCARD|VERSION:3.0|FN:Family|X-ADDRESSBOOKSERVER-KIND:group|X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:ada-1|END:VCARD|",
            ),
        ];
        let found = cards_contacts(cards);
        assert_eq!(found.len(), 3);
        let team = found.iter().find(|contact| contact.name == "Team").unwrap();
        let addresses: Vec<&str> = team.members.iter().map(|member| member.address.as_str()).collect();
        assert_eq!(addresses, ["ada@x.com", "bob@y.com"]);
        assert_eq!(team.members[0].name, "Ada");
        assert!(team.emails.is_empty());
        let family = found.iter().find(|contact| contact.name == "Family").unwrap();
        assert_eq!(family.members.len(), 1);
    }

    #[test]
    fn invites_people_by_request() {
        let me = Mailbox { name: "Ada".into(), address: "ada@x.com".into() };
        let bob =
            Attendee { mailbox: Mailbox { name: String::new(), address: "bob@x.com".into() }, reply: Reply::Waiting };
        let event = CalendarEvent {
            title: "Plan".into(),
            start: 1_800_000_000,
            end: 1_800_003_600,
            organizer: Some(me.clone()),
            attendees: vec![bob],
            ..CalendarEvent::default()
        };
        let mut ical = new_calendar("plan-2").unwrap();
        change(&mut ical, None, &event, true, None).unwrap();
        let text = request_text(ical);
        let invitation = invitation(&text).unwrap();
        assert_eq!((invitation.method.as_str(), invitation.uid.as_str()), ("REQUEST", "plan-2"), "{text}");
        assert_eq!(invitation.event.organizer, Some(me));
        assert_eq!(invitation.event.attendees[0].mailbox.address, "bob@x.com");
        assert!(text.contains("RSVP=TRUE") && text.contains("PARTSTAT=NEEDS-ACTION"), "{text}");
    }

    #[test]
    fn contact_files_go_both_ways() {
        let ada = Contact {
            name: "Ada Lovelace".into(),
            organization: "Engines, Ltd".into(),
            emails: vec!["ada@example.com".into()],
            phones: vec!["+36 1 234".into()],
            ..Contact::default()
        };
        let text = contacts_text(&[ada.clone(), Contact { name: "Bob".into(), ..Contact::default() }]);
        let group = "BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nFN:Team\r\nEND:VCARD\r\n";
        let back = file_contacts(&format!("{text}{group}"));
        assert_eq!(back.len(), 2, "{text}");
        assert_eq!(back[0], ada);
    }

    #[test]
    fn calendar_files_go_both_ways() {
        let events = file_events(DAILY_AND_DAY);
        assert_eq!(events.len(), 2, "{events:?}");
        let text = file_text(&events).unwrap();
        assert_eq!(text.matches("BEGIN:VEVENT").count(), 2, "{text}");
        let back = file_events(&text);
        let fields = |event: &CalendarEvent| (event.title.clone(), event.start, event.end, event.all_day, event.repeat);
        assert_eq!(file_events(&format!("\u{feff}{text}")).len(), 2);
        let cancelled = text.replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:CANCEL\r\n");
        assert!(file_events(&cancelled).is_empty());
        assert_eq!(back.iter().map(fields).collect::<Vec<_>>(), events.iter().map(fields).collect::<Vec<_>>());
    }

    #[test]
    fn keeps_how_the_time_shows_and_privacy() {
        for show_as in ShowAs::ALL {
            let event = CalendarEvent {
                title: "Out".into(),
                start: 1_800_000_000,
                end: 1_800_003_600,
                show_as,
                private: true,
                ..CalendarEvent::default()
            };
            let text = file_text(std::slice::from_ref(&event)).unwrap();
            let back = &file_events(&text)[0];
            assert_eq!((back.show_as, back.private), (show_as, true), "{text}");
        }
        let plain = file_events(DAILY_AND_DAY);
        assert_eq!((plain[0].show_as, plain[0].private), (ShowAs::Busy, false));
    }

    const DAILY_AND_DAY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\n\
BEGIN:VEVENT\r\nUID:new-year\r\nDTSTART;VALUE=DATE:20270101\r\nDTEND;VALUE=DATE:20270102\r\nSUMMARY:New Year\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:standup\r\nDTSTART:20261228T090000Z\r\nDTEND:20261228T091500Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Stand-up\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

    #[test]
    fn reads_a_feed_of_many_events_each_by_its_uid() {
        let feed = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Holidays in Hungary\r\n\
BEGIN:VEVENT\r\nUID:new-year\r\nDTSTART;VALUE=DATE:20270101\r\nDTEND;VALUE=DATE:20270102\r\nSUMMARY:New Year\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:standup\r\nDTSTART:20261228T090000Z\r\nDTEND:20261228T091500Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Stand-up\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:review\r\nDTSTART:20261229T150000Z\r\nDTEND:20261229T160000Z\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:Review\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
        assert_eq!(feed_name(feed).as_deref(), Some("Holidays in Hungary"));
        let events = feed_events("subscribed:x", feed, utc("2026-12-28T00:00:00Z"), utc("2027-01-04T00:00:00Z"));
        let new_year = events.iter().find(|event| event.title == "New Year").expect("New Year");
        assert!(new_year.all_day && new_year.repeat == Repeat::Never && new_year.id == "subscribed:x#new-year");
        let standups: Vec<_> = events.iter().filter(|event| event.title == "Stand-up").collect();
        assert_eq!(standups.len(), 7);
        assert!(standups.iter().all(|event| event.repeat == Repeat::Daily && event.id == "subscribed:x#standup"));
        // The daily rule doesn't use up the expansion limit of the weekly one.
        assert_eq!(events.iter().filter(|event| event.title == "Review").count(), 1);
    }

    #[test]
    fn sends_only_the_calendars_changes_and_reads_refusals() {
        let home = Calendar { id: "x".into(), name: "Home & Co".into(), color: Some(0x4F9AE0), writable: true };
        assert_eq!(
            calendar_props(None, &home),
            "<d:displayname>Home &amp; Co</d:displayname><a:calendar-color>#4F9AE0FF</a:calendar-color>"
        );
        let renamed = Calendar { name: "Work".into(), ..home.clone() };
        assert_eq!(calendar_props(Some(&home), &renamed), "<d:displayname>Work</d:displayname>");
        assert_eq!(calendar_props(Some(&home), &home), "");
        let answer = |status: &str| {
            format!(
                r#"<multistatus xmlns="DAV:"><response><href>/c/</href><propstat><prop><displayname/></prop><status>{status}</status></propstat></response></multistatus>"#
            )
        };
        assert_eq!(refusal(&answer("HTTP/1.1 200 OK")), None);
        assert_eq!(refusal(&answer("HTTP/1.1 403 Forbidden")), Some("HTTP/1.1 403 Forbidden".into()));
        let google =
            Url::parse("https://apidata.googleusercontent.com/caldav/v2/abc%40group.calendar.google.com/events/")
                .unwrap();
        assert_eq!(google_id(&google).as_deref(), Some("abc%40group.calendar.google.com"));
        assert_eq!(google_id(&Url::parse("https://caldav.icloud.com/1/calendars/home/").unwrap()), None);
    }

    #[test]
    fn lists_event_calendars_only() {
        let base = Url::parse("https://p42-caldav.icloud.com/1234/calendars/").unwrap();
        let found = calendars(&base, HOME).unwrap();
        assert_eq!(
            found,
            [
                Calendar {
                    id: "https://p42-caldav.icloud.com/1234/calendars/home/".into(),
                    name: "Home".into(),
                    color: Some(0x34AADC),
                    writable: true,
                },
                Calendar {
                    id: "https://p42-caldav.icloud.com/1234/calendars/work%20%26%20travel/".into(),
                    name: "Work & travel".into(),
                    color: None,
                    writable: false,
                },
            ]
        );
        assert_eq!(members(HOME).unwrap(), Vec::<String>::new());
        assert_eq!(hrefs_xml(&["/a&b.ics".into()]), "<d:href>/a&amp;b.ics</d:href>");
    }

    const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\n\
BEGIN:VEVENT\r\nUID:standup\r\nDTSTAMP:20261101T000000Z\r\n\
DTSTART;TZID=Europe/Budapest:20261102T093000\r\nDTEND;TZID=Europe/Budapest:20261102T094500\r\n\
RRULE:FREQ=WEEKLY;BYDAY=MO,WE\r\nEXDATE;TZID=Europe/Budapest:20261202T093000\r\n\
SUMMARY:Stand-up\r\nLOCATION:Room 4\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:standup\r\nDTSTAMP:20261101T000000Z\r\nRECURRENCE-ID;TZID=Europe/Budapest:20261130T093000\r\n\
DTSTART;TZID=Europe/Budapest:20261130T110000\r\nDTEND;TZID=Europe/Budapest:20261130T111500\r\nSUMMARY:Stand-up (moved)\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

    const HOLIDAY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:holiday\r\n\
DTSTAMP:20261101T000000Z\r\nDTSTART;VALUE=DATE:20261203\r\nDTEND;VALUE=DATE:20261204\r\nSUMMARY:Holiday\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";

    fn utc(text: &str) -> i64 {
        DateTime::parse_from_rfc3339(text).unwrap().timestamp()
    }

    #[test]
    fn expands_recurrences_within_the_range() {
        let (start, end) = (utc("2026-11-30T00:00:00+01:00"), utc("2026-12-07T00:00:00+01:00"));
        let events = occurrences("home", "/w.ics", "", WEEKLY, start, end);
        let mut found: Vec<(i64, i64, &str, bool)> =
            events.iter().map(|event| (event.start, event.end, event.title.as_str(), event.all_day)).collect();
        found.sort();
        assert_eq!(
            found,
            [(utc("2026-11-30T11:00:00+01:00"), utc("2026-11-30T11:15:00+01:00"), "Stand-up (moved)", false)]
        );

        let holiday = occurrences("home", "/h.ics", "", HOLIDAY, start, end);
        assert_eq!(holiday.len(), 1);
        let day = Local.timestamp_opt(holiday[0].start, 0).unwrap();
        assert_eq!((day.format("%Y-%m-%d %H:%M").to_string(), holiday[0].all_day), ("2026-12-03 00:00".into(), true));
        assert_eq!(holiday[0].end - holiday[0].start, 86_400);
        assert!(occurrences("home", "/h.ics", "", HOLIDAY, end, end + 86_400).is_empty());
    }

    #[test]
    fn reads_who_comes_the_notes_and_the_meeting_link() {
        let meeting = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:review\r\n\
DTSTAMP:20261101T000000Z\r\nDTSTART:20261201T090000Z\r\nDTEND:20261201T100000Z\r\nSUMMARY:Review\r\n\
ORGANIZER;CN=Ada Weber:mailto:ada@example.com\r\n\
ATTENDEE;CN=Bob;PARTSTAT=ACCEPTED:MAILTO:bob@example.org\r\nATTENDEE;PARTSTAT=DECLINED:mailto:cy@example.org\r\n\
ATTENDEE:mailto:dee@example.org\r\n\
DESCRIPTION:Slides: https://example.com/s\\nJoin: https://teams.microsoft.com/l/meetup-join/1\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";
        let found = occurrences("work", "https://dav/work/review.ics", "", meeting, 0, i64::MAX);
        let [event] = found.as_slice() else { panic!("one event: {found:?}") };
        let person = |name: &str, address: &str| Mailbox { name: name.into(), address: address.into() };
        assert_eq!((event.id.as_str(), event.repeats()), ("https://dav/work/review.ics", false));
        assert_eq!(event.organizer, Some(person("Ada Weber", "ada@example.com")));
        assert_eq!(
            event.attendees,
            [
                Attendee { mailbox: person("Bob", "bob@example.org"), reply: Reply::Accepted },
                Attendee { mailbox: person("", "cy@example.org"), reply: Reply::Declined },
                Attendee { mailbox: person("", "dee@example.org"), reply: Reply::Waiting },
            ]
        );
        assert_eq!(event.notes, "Slides: https://example.com/s\nJoin: https://teams.microsoft.com/l/meetup-join/1");
        assert_eq!(event.join.as_deref(), Some("https://teams.microsoft.com/l/meetup-join/1"));
        let (start, end) = (utc("2026-11-30T00:00:00+01:00"), utc("2026-12-07T00:00:00+01:00"));
        assert!(occurrences("home", "/w.ics", "", WEEKLY, start, end).iter().all(|event| event.repeats()));
    }

    #[test]
    fn reads_an_invitation_and_answers_only_for_me() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:plan-1\r\n\
DTSTAMP:20261201T000000Z\r\nSEQUENCE:1\r\nDTSTART:20261202T150000Z\r\nDTEND:20261202T160000Z\r\nSUMMARY:Planning\r\n\
DESCRIPTION:Long notes\r\nORGANIZER;CN=Ann:mailto:ann@example.com\r\n\
ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:ME@example.com\r\n\
ATTENDEE;PARTSTAT=ACCEPTED:mailto:bob@example.com\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let found = invitation(text).unwrap();
        assert_eq!(
            (found.method.as_str(), found.uid.as_str(), found.event.title.as_str()),
            ("REQUEST", "plan-1", "Planning")
        );
        assert_eq!(found.event.organizer.unwrap().address, "ann@example.com");
        let me = Mailbox { name: "Me".into(), address: "me@example.com".into() };
        let reply = reply_text(text, Reply::Tentative, &me).unwrap();
        assert!(reply.contains("METHOD:REPLY") && reply.contains("PARTSTAT=TENTATIVE"), "{reply}");
        for gone in ["bob@example.com", "Long notes", "VALARM", "RSVP", "NEEDS-ACTION"] {
            assert!(!reply.contains(gone), "{gone} in {reply}");
        }
        let kept = answered_copy(text, Reply::Accepted, &me).unwrap().to_string();
        assert!(
            !kept.contains("METHOD")
                && kept.contains("bob@example.com")
                && kept.contains("PARTSTAT=ACCEPTED:mailto:ME"),
            "{kept}"
        );
        let other = Mailbox { name: String::new(), address: "alias@example.com".into() };
        assert!(
            reply_text(text, Reply::Declined, &other).unwrap().contains("PARTSTAT=DECLINED:mailto:alias@example.com")
        );
        // Ann, the organizer, takes Me's answer into her copy once.
        let ann = Mailbox { name: "Ann".into(), address: "ann@example.com".into() };
        let stored = answered_copy(text, Reply::Waiting, &me).unwrap().to_string();
        let merged = with_reply(&stored, &reply, &ann).unwrap();
        assert!(
            merged.contains("PARTSTAT=TENTATIVE:mailto:ME@example.com") && merged.contains("bob@example.com"),
            "{merged}"
        );
        assert_eq!(with_reply(&merged, &reply, &ann), None);
        assert_eq!(with_reply(&stored, &reply, &me), None, "only the organizer's copy");
        let older = reply.replace("SEQUENCE:1", "SEQUENCE:0");
        assert_eq!(with_reply(&stored, &older, &ann), None);
    }

    #[test]
    fn reads_and_writes_the_reminder() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:dentist\r\n\
DTSTART:20261202T150000Z\r\nDURATION:PT1H\r\nSUMMARY:Dentist\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\n\
BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-P1D\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let read = |text: &str| occurrences("home", "/d.ics", "2", text, 0, i64::MAX).remove(0);
        let original = read(text);
        assert_eq!(original.reminder, Some(15));
        for (reminder, trigger) in [(Some(60), Some("TRIGGER:-PT1H")), (None, None)] {
            let mut ical = ICalendar::parse(text).unwrap();
            let event = CalendarEvent { reminder, ..original.clone() };
            change(&mut ical, Some(&original), &event, false, None).unwrap();
            let written = ical.to_string();
            assert_eq!(written.matches("BEGIN:VALARM").count(), usize::from(reminder.is_some()), "{written}");
            assert!(trigger.is_none_or(|trigger| written.contains(trigger)), "{written}");
            assert_eq!(read(&written).reminder, reminder);
        }
    }

    #[test]
    fn writes_the_edited_fields_and_keeps_the_rest() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:dentist\r\n\
DTSTAMP:20261101T000000Z\r\nSEQUENCE:2\r\nDTSTART;TZID=Europe/Budapest:20261202T160000\r\nDURATION:PT1H\r\n\
SUMMARY:Dentist\r\nLOCATION:Main Street 12\r\nX-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let read = |text: &str| occurrences("home", "/d.ics", "2", text, 0, i64::MAX);
        let original = read(text).remove(0);
        assert_eq!((original.start, original.end - original.start), (utc("2026-12-02T16:00:00+01:00"), 3600));
        let mut event = CalendarEvent { title: "Dentist, again".into(), ..original.clone() };
        let mut ical = ICalendar::parse(text).unwrap();
        change(&mut ical, Some(&original), &event, false, None).unwrap();
        let written = ical.to_string();
        for kept in ["DTSTART;TZID=Europe/Budapest:20261202T160000", "DURATION:PT1H", "LOCATION:Main Street 12"] {
            assert!(written.contains(kept), "{kept} in {written}");
        }

        event.location.clear();
        event.notes = "Bring the card".into();
        (event.start, event.end) = (event.start + 3600, event.end + 7200);
        let mut ical = ICalendar::parse(text).unwrap();
        change(&mut ical, Some(&original), &event, false, None).unwrap();
        let written = ical.to_string();
        for kept in ["UID:dentist", "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC", "TRIGGER:-PT15M", "SEQUENCE:3"] {
            assert!(written.contains(kept), "{kept} in {written}");
        }
        assert!(!written.contains("LOCATION") && !written.contains("DURATION"), "{written}");
        let again = read(&written).remove(0);
        assert_eq!(
            (again.title.as_str(), again.location.as_str(), again.notes.as_str(), again.start, again.end),
            ("Dentist, again", "", "Bring the card", event.start, event.end)
        );

        let day = Local
            .from_local_datetime(&chrono::NaiveDate::from_ymd_opt(2026, 12, 3).unwrap().and_hms_opt(0, 0, 0).unwrap());
        let start = day.unwrap().timestamp();
        let trip = CalendarEvent { title: "Trip".into(), all_day: true, start, end: start + 2 * 86_400, ..event };
        let mut ical = new_calendar("trip").unwrap();
        change(&mut ical, None, &trip, false, None).unwrap();
        let written = ical.to_string();
        assert!(written.contains("DTSTART;VALUE=DATE:20261203\r\n") && written.contains("UID:trip"), "{written}");
        let again = read(&written).remove(0);
        assert_eq!((again.start, again.end, again.all_day), (trip.start, trip.end, true));
    }

    fn week(text: &str, monday: &str) -> Vec<(i64, i64, String)> {
        let start = utc(&format!("{monday}T00:00:00+01:00"));
        let mut found: Vec<_> = occurrences("home", "/w.ics", "", text, start, start + 7 * 86_400)
            .into_iter()
            .map(|event| (event.start, event.end, event.title))
            .collect();
        found.sort();
        found
    }

    fn written(text: &str, change: impl FnOnce(&mut ICalendar)) -> String {
        let mut ical = ICalendar::parse(text).unwrap();
        change(&mut ical);
        ical.to_string()
    }

    #[test]
    fn reads_the_plain_rules_only() {
        let read = |rule: &str| {
            let text = WEEKLY.replace("FREQ=WEEKLY;BYDAY=MO,WE", rule);
            let event = occurrences("home", "/w.ics", "", &text, 0, i64::MAX).remove(0);
            (event.repeat, event.every, event.until)
        };
        let new_year = NaiveDate::from_ymd_opt(2026, 12, 31);
        assert_eq!(read("FREQ=WEEKLY;BYDAY=MO,WE").0, Repeat::Other);
        assert_eq!(read("FREQ=WEEKLY;BYDAY=MO"), (Repeat::Weekly, 1, None));
        assert_eq!(read("FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR").0, Repeat::Weekdays);
        assert_eq!(read("FREQ=MONTHLY;BYMONTHDAY=2").0, Repeat::Monthly);
        assert_eq!(read("FREQ=WEEKLY;INTERVAL=2"), (Repeat::Weekly, 2, None));
        assert_eq!(read("FREQ=WEEKLY;UNTIL=20261231"), (Repeat::Weekly, 1, new_year));
        assert_eq!(read("FREQ=DAILY;COUNT=3").0, Repeat::Other);
    }

    #[test]
    fn writes_how_often_and_until_when() {
        let event = CalendarEvent {
            repeat: Repeat::Weekly,
            every: 2,
            until: NaiveDate::from_ymd_opt(2026, 12, 31),
            start: utc("2026-11-02T09:30:00+01:00"),
            end: utc("2026-11-02T10:00:00+01:00"),
            ..CalendarEvent::default()
        };
        let written = rule(&event).unwrap();
        assert_eq!(written.interval, Some(2));
        assert_eq!(last_day(written.until.as_ref().unwrap()), event.until);
        let all_day = rule(&CalendarEvent { all_day: true, ..event.clone() }).unwrap();
        assert!(!all_day.until.unwrap().has_time());
        assert_eq!(rule(&CalendarEvent { every: 1, until: None, ..event }).unwrap().interval, None);
    }

    #[test]
    fn changes_one_event_of_a_series_or_all() {
        let zone = Some("Europe/Budapest");
        let wednesday = occurrences(
            "home",
            "/w.ics",
            "",
            WEEKLY,
            utc("2026-11-25T00:00:00+01:00"),
            utc("2026-11-26T00:00:00+01:00"),
        )
        .remove(0);
        let longer = CalendarEvent { title: "Planning".into(), end: wednesday.end + 900, ..wednesday.clone() };
        let text = written(WEEKLY, |ical| change(ical, Some(&wednesday), &longer, false, zone).unwrap());
        assert!(text.contains("RECURRENCE-ID;TZID=Europe/Budapest:20261125T093000"), "{text}");
        let (monday, ten) = (utc("2026-11-23T09:30:00+01:00"), utc("2026-11-25T10:00:00+01:00"));
        assert_eq!(
            week(&text, "2026-11-23"),
            [(monday, monday + 900, "Stand-up".into()), (wednesday.start, ten, "Planning".into())]
        );

        // The one already moved is changed where it is.
        let moved = occurrences(
            "home",
            "/w.ics",
            "",
            WEEKLY,
            utc("2026-11-30T00:00:00+01:00"),
            utc("2026-12-01T00:00:00+01:00"),
        )
        .remove(0);
        let renamed = CalendarEvent { title: "Retro".into(), ..moved.clone() };
        let text = written(WEEKLY, |ical| change(ical, Some(&moved), &renamed, false, zone).unwrap());
        assert_eq!(text.matches("BEGIN:VEVENT").count(), 2, "{text}");
        assert_eq!(week(&text, "2026-11-30"), [(moved.start, moved.end, "Retro".into())]);

        // All of them: a new title everywhere; a new time moves the series and drops what was changed one by one.
        let retro = CalendarEvent { title: "Retro".into(), ..wednesday.clone() };
        let text = written(WEEKLY, |ical| change(ical, Some(&wednesday), &retro, true, zone).unwrap());
        assert_eq!(week(&text, "2026-11-30"), [(moved.start, moved.end, "Retro".into())]);
        let later = CalendarEvent { start: wednesday.start + 3600, end: wednesday.end + 3600, ..wednesday.clone() };
        let text = written(WEEKLY, |ical| change(ical, Some(&wednesday), &later, true, zone).unwrap());
        assert!(text.contains("DTSTART;TZID=Europe/Budapest:20261102T103000"), "{text}");
        assert!(text.contains("RRULE:FREQ=WEEKLY;BYDAY=MO,WE") && !text.contains("EXDATE"), "{text}");
        let (monday, wednesday) = (utc("2026-11-30T10:30:00+01:00"), utc("2026-12-02T10:30:00+01:00"));
        assert_eq!(
            week(&text, "2026-11-30"),
            [(monday, monday + 900, "Stand-up".into()), (wednesday, wednesday + 900, "Stand-up".into())]
        );
        // A day later: the kept rule's weekdays go with it.
        let next_day = CalendarEvent { start: longer.start + 86_400, end: longer.end + 86_400, ..longer.clone() };
        let text = written(WEEKLY, |ical| change(ical, Some(&longer), &next_day, true, zone).unwrap());
        assert!(text.contains("DTSTART;TZID=Europe/Budapest:20261103T093000"), "{text}");
        assert!(text.contains("RRULE:FREQ=WEEKLY;BYDAY=TU,TH"), "{text}");
        // A plain rule picked takes the weekday of the new start.
        let weekly = CalendarEvent { repeat: Repeat::Weekly, ..later };
        let text = written(WEEKLY, |ical| change(ical, Some(&longer), &weekly, true, zone).unwrap());
        assert!(text.contains("RRULE:FREQ=WEEKLY\r\n"), "{text}");
    }

    #[test]
    fn leaves_one_event_out_of_its_series() {
        let read = |text: &str, day: &str| {
            let start = utc(&format!("{day}T00:00:00+01:00"));
            occurrences("home", "/w.ics", "", text, start, start + 86_400).remove(0)
        };
        let wednesday = read(WEEKLY, "2026-11-25");
        let text = written(WEEKLY, |ical| skip(ical, wednesday.start).unwrap());
        assert!(text.contains("EXDATE;TZID=Europe/Budapest:20261125T093000"), "{text}");
        assert_eq!(week(&text, "2026-11-23").len(), 1);
        let moved = read(WEEKLY, "2026-11-30");
        let text = written(WEEKLY, |ical| skip(ical, moved.start).unwrap());
        assert!(!text.contains("moved") && week(&text, "2026-11-30").is_empty(), "{text}");
        assert!(written(WEEKLY, |ical| assert!(skip(ical, wednesday.start + 60).is_err())).contains("Stand-up"));
    }

    #[test]
    fn keeps_a_series_set_in_utc_at_its_own_time() {
        let daily = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:daily\r\n\
DTSTAMP:20261101T000000Z\r\nDTSTART:20261201T090000Z\r\nDTEND:20261201T100000Z\r\nRRULE:FREQ=DAILY;COUNT=2\r\n\
SUMMARY:Daily\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let found = occurrences("home", "/d.ics", "", daily, 0, i64::MAX);
        let starts: Vec<i64> = found.iter().map(|event| event.start).collect();
        assert_eq!(starts, [utc("2026-12-01T09:00:00Z"), utc("2026-12-02T09:00:00Z")]);
        let text = written(daily, |ical| skip(ical, starts[1]).unwrap());
        assert!(text.contains("EXDATE:20261202T090000Z"), "{text}");
        assert_eq!(occurrences("home", "/d.ics", "", &text, 0, i64::MAX).len(), 1);
    }

    #[test]
    fn tells_those_taken_off_the_event_is_off_for_them() {
        let person = |address: &str| Attendee {
            mailbox: Mailbox { name: String::new(), address: address.into() },
            reply: Reply::Waiting,
        };
        let start = utc("2027-01-15T09:00:00+01:00");
        let me = Mailbox { name: String::new(), address: "me@x.com".into() };
        let before = CalendarEvent {
            title: "Plan".into(),
            start,
            end: start + 3600,
            organizer: Some(me),
            attendees: vec![person("ada@x.com"), person("bob@y.com")],
            ..Default::default()
        };
        let after = CalendarEvent { attendees: vec![person("ada@x.com")], ..before.clone() };
        let mut ical = new_calendar("plan").unwrap();
        change(&mut ical, None, &before, false, None).unwrap();
        change(&mut ical, Some(&before), &after, false, None).unwrap();
        let cancel = dropped_cancel(&ical, &before, &after).unwrap();
        assert!(cancel.contains("METHOD:CANCEL") && cancel.contains("ATTENDEE:mailto:bob@y.com"), "{cancel}");
        assert!(!cancel.contains("ada@x.com"), "{cancel}");
        assert_eq!(dropped_cancel(&ical, &after, &after), None);
    }

    #[test]
    fn writes_groups_as_standard_or_apple_cards() {
        let ada = Mailbox { name: "Ada".into(), address: "Ada@x.com".into() };
        let bob = Mailbox { name: String::new(), address: "bob@y.com".into() };
        let uids = HashMap::from([("ada@x.com".to_string(), "ada-1".to_string())]);
        let lines = member_lines(false, &[ada.clone(), bob.clone()], &uids).unwrap();
        assert_eq!(lines, ["MEMBER:urn:uuid:ada-1", "MEMBER:mailto:bob@y.com"]);
        assert!(member_lines(true, &[ada.clone(), bob.clone()], &uids).is_err());
        let team = Contact { name: "Team".into(), members: vec![ada.clone(), bob], ..Contact::default() };
        let card = new_group("t1", &team, false, &lines);
        let (name, read) = group(&card).unwrap();
        assert_eq!((name.as_str(), read.len()), ("Team", 2));
        let apple = new_group("t2", &team, true, &member_lines(true, std::slice::from_ref(&ada), &uids).unwrap());
        assert!(apple.contains("X-ADDRESSBOOKSERVER-KIND:group") && apple.contains("VERSION:3.0"), "{apple}");
        let renamed = Contact { name: "Core team".into(), members: vec![ada], ..team.clone() };
        let rewritten = rewrite_group(&card, &team, &renamed, &["MEMBER:urn:uuid:ada-1".to_string()]);
        assert_eq!(group(&rewritten), Some(("Core team".to_string(), vec!["urn:uuid:ada-1".to_string()])));
        assert!(rewritten.contains("UID:t1") && rewritten.ends_with("END:VCARD\r\n"), "{rewritten}");
    }

    #[test]
    fn an_event_keeps_the_zone_it_is_written_in() {
        let start = utc("2027-01-15T09:00:00-05:00");
        let event = CalendarEvent { title: "Call".into(), start, end: start + 1800, ..Default::default() };
        let mut ical = new_calendar("call").unwrap();
        change(&mut ical, None, &event, false, Some("America/New_York")).unwrap();
        let text = ical.to_string();
        assert!(text.contains("DTSTART;TZID=America/New_York:20270115T090000"), "{text}");
        let read = occurrences("home", "/c.ics", "", &text, start - 60, start + 60);
        assert_eq!((read[0].start, read[0].zone.as_deref()), (start, Some("America/New_York")));
    }

    #[test]
    fn writes_a_new_series_in_the_local_zone() {
        let start = utc("2026-12-07T09:00:00+01:00");
        let event = CalendarEvent {
            title: "Gym".into(),
            start,
            end: start + 3600,
            repeat: Repeat::Weekly,
            ..Default::default()
        };
        let mut ical = new_calendar("gym").unwrap();
        change(&mut ical, None, &event, false, Some("Europe/Budapest")).unwrap();
        let text = ical.to_string();
        for part in ["RRULE:FREQ=WEEKLY", "DTSTART;TZID=Europe/Budapest:20261207T090000", "BEGIN:VTIMEZONE"] {
            assert!(text.contains(part), "{part} in {text}");
        }
        // Summer time keeps the hour.
        let june = occurrences(
            "home",
            "/g.ics",
            "",
            &text,
            utc("2027-06-07T00:00:00+02:00"),
            utc("2027-06-08T00:00:00+02:00"),
        );
        assert_eq!((june[0].start, june[0].repeat), (utc("2027-06-07T09:00:00+02:00"), Repeat::Weekly));
    }

    #[test]
    fn reads_cards_and_skips_groups() {
        let person = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Kovács;Nina;;;\r\nFN:Nina Kovács\r\nORG:Wide World Importers;\r\n\
EMAIL;TYPE=INTERNET:nina@example.com\r\nTEL;TYPE=CELL:+36 30 123 4567\r\nBDAY:1988-04-12\r\nEND:VCARD\r\n";
        let group = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Family\r\nX-ADDRESSBOOKSERVER-KIND:group\r\nEND:VCARD\r\n";
        let unnamed = "BEGIN:VCARD\r\nVERSION:4.0\r\nTEL;VALUE=uri:tel:+1-555-0100\r\nEND:VCARD\r\n";
        assert_eq!(
            contact("a".into(), "e1".into(), person),
            Some(Contact {
                id: "a".into(),
                name: "Nina Kovács".into(),
                organization: "Wide World Importers".into(),
                emails: vec!["nina@example.com".into()],
                phones: vec!["+36 30 123 4567".into()],
                version: "e1".into(),
                photo: Vec::new(),
                members: Vec::new(),
                book: String::new(),
                birthday: "1988-04-12".into(),
            })
        );
        assert_eq!(contact("b".into(), String::new(), group), None);
        let yearless = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Y\r\nBDAY:--0412\r\nEND:VCARD\r\n";
        assert_eq!(contact("y".into(), String::new(), yearless).unwrap().birthday, "--04-12");
        let pictured = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:P\r\nPHOTO:data:image/png;base64,iVBORw==\r\nEND:VCARD\r\n";
        let old = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:P\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/\r\nEND:VCARD\r\n";
        assert_eq!(contact("p".into(), String::new(), pictured).unwrap().photo, [0x89, b'P', b'N', b'G']);
        assert_eq!(contact("p".into(), String::new(), old).unwrap().photo, [0xFF, 0xD8, 0xFF]);
        let unnamed = contact("c".into(), String::new(), unnamed);
        assert_eq!(unnamed.map(|contact| contact.name), Some("+1-555-0100".into()));
    }

    #[test]
    fn writes_only_the_changed_parts_of_a_card() {
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:n1\r\nN:Kovács;Nina;;;\r\nFN:Nina Kovács\r\n\
item1.EMAIL;TYPE=INTERNET:nina@example.com\r\nTEL;TYPE=CELL:+36 30 123 4567\r\nNOTE:Met at the fair\r\n  in Vienna\r\nEND:VCARD\r\n";
        let before = contact("a".into(), String::new(), card).unwrap();
        let after = Contact {
            name: "Nina K. Szabó".into(),
            emails: vec!["nina@x.org".into(), "n@y.hu".into()],
            ..before.clone()
        };
        let text = rewrite_card(card, &before, &after);
        for kept in ["UID:n1", "TEL;TYPE=CELL:+36 30 123 4567", "NOTE:Met at the fair in Vienna"] {
            assert!(text.contains(kept), "{text}");
        }
        for written in
            ["FN:Nina K. Szabó", "N:Szabó;Nina K.;;;", "EMAIL;TYPE=INTERNET:nina@x.org", "EMAIL;TYPE=INTERNET:n@y.hu"]
        {
            assert!(text.contains(written), "{text}");
        }
        assert!(!text.contains("Kovács") && text.ends_with("END:VCARD\r\n"), "{text}");
        let made = contact("b".into(), String::new(), &new_card("u2", &after)).unwrap();
        assert_eq!(Contact { id: "a".into(), ..made }, Contact { organization: String::new(), ..after });
        let odd = Contact { name: "A, B; C".into(), ..Contact::default() };
        assert!(new_card("u3", &odd).contains("FN:A\\, B\\; C"));
        let photo = [b"\x89PNG\r\n\x1a\n".as_slice(), &[7; 90]].concat();
        let pictured = new_card("u4", &Contact { name: "P".into(), photo: photo.clone(), ..Contact::default() });
        assert!(pictured.lines().all(|line| line.len() <= 76), "{pictured}");
        assert_eq!(contact("c".into(), String::new(), &pictured).map(|read| read.photo), Some(photo.clone()));
        let read = contact("c".into(), String::new(), &pictured).unwrap();
        let unpictured = rewrite_card(&pictured, &read, &Contact { photo: Vec::new(), ..read.clone() });
        assert!(!unpictured.contains("PHOTO") && unpictured.contains("FN:P"), "{unpictured}");
        let repictured = rewrite_card(card, &before, &Contact { photo: photo.clone(), ..before.clone() });
        assert_eq!(contact("d".into(), String::new(), &repictured).map(|read| read.photo), Some(photo));
    }
}
