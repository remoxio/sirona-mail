// Contacts' birthdays as all-day events of a calendar the app makes up.
use chrono::{Datelike, Local, NaiveDate, TimeZone};

use crate::{Calendar, CalendarEvent, Contact, ShowAs};

pub const CALENDAR: &str = "sironamail:birthdays";

pub fn calendar(name: String) -> Calendar {
    Calendar { id: CALENDAR.into(), name, color: Some(0xd94f8c), writable: false }
}

// `YYYY-MM-DD`, `YYYYMMDD`, or without the year as `--MM-DD` / `--MMDD`; a time after it is left out.
pub fn parse(text: &str) -> Option<(Option<i32>, u32, u32)> {
    let date: String = text.trim().split('T').next()?.chars().filter(|c| *c != '-').collect();
    let yearless = text.trim().starts_with("--");
    let (year, rest) = match (yearless, date.len()) {
        (true, 4) => (None, date.as_str()),
        (false, 8) => (Some(date[..4].parse().ok()?), &date[4..]),
        _ => return None,
    };
    let (month, day) = (rest[..2].parse().ok()?, rest[2..].parse().ok()?);
    NaiveDate::from_ymd_opt(year.unwrap_or(2000), month, day)?;
    Some((year, month, day))
}

// Exchange's and Graph's dates are UTC times: local midnight east of Greenwich falls on the evening before.
pub fn from_utc(text: &str) -> String {
    let Ok(time) = chrono::DateTime::parse_from_rfc3339(text.trim()) else {
        return text.get(..10).filter(|day| parse(day).is_some()).unwrap_or_default().to_string();
    };
    let day = time.date_naive() + chrono::Days::new(u64::from(chrono::Timelike::hour(&time) >= 12));
    day.format("%Y-%m-%d").to_string()
}

// In a year without the 29th of February, the 28th.
fn day_in(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day).or_else(|| NaiveDate::from_ymd_opt(year, month, day - 1))
}

fn midnight(day: NaiveDate) -> Option<i64> {
    Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest().map(|time| time.timestamp())
}

// Those falling between `start` and `end`; `title` gets the name and the age turned, when the year is known.
pub fn events(
    contacts: &[Contact],
    start: i64,
    end: i64,
    title: impl Fn(&str, Option<i32>) -> String,
) -> Vec<CalendarEvent> {
    let year = |time: i64| Local.timestamp_opt(time, 0).single().map(|time| time.year());
    let (Some(first), Some(last)) = (year(start), year(end)) else { return Vec::new() };
    let mut found = Vec::new();
    for contact in contacts {
        let Some((born, month, day)) = parse(&contact.birthday) else { continue };
        for at in first..=last {
            let Some(date) = day_in(at, month, day) else { continue };
            let (Some(from), Some(to)) = (midnight(date), midnight(date + chrono::Days::new(1))) else { continue };
            if to <= start || from >= end {
                continue;
            }
            found.push(CalendarEvent {
                id: format!("{CALENDAR}:{}:{at}", contact.id),
                calendar: CALENDAR.into(),
                title: title(&contact.name, born.map(|born| at - born).filter(|age| *age > 0)),
                start: from,
                end: to,
                all_day: true,
                show_as: ShowAs::Free,
                ..CalendarEvent::default()
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_usual_forms() {
        assert_eq!(parse("1985-04-12"), Some((Some(1985), 4, 12)));
        assert_eq!(parse("19850412"), Some((Some(1985), 4, 12)));
        assert_eq!(parse("1985-04-12T00:00:00Z"), Some((Some(1985), 4, 12)));
        assert_eq!(parse("--04-12"), Some((None, 4, 12)));
        assert_eq!(parse("--0229"), Some((None, 2, 29)));
        assert_eq!(parse("1985-13-01"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn reads_exchanges_utc_times() {
        assert_eq!(from_utc("1990-05-01T22:00:00Z"), "1990-05-02");
        assert_eq!(from_utc("1990-05-02T11:59:00Z"), "1990-05-02");
        assert_eq!(from_utc("1990-05-02"), "1990-05-02");
        assert_eq!(from_utc(""), "");
    }

    #[test]
    fn finds_the_birthdays_in_a_span() {
        let contact = |name: &str, birthday: &str| Contact {
            id: name.into(),
            name: name.into(),
            birthday: birthday.into(),
            ..Contact::default()
        };
        let contacts = [contact("Ada", "1990-03-01"), contact("Leap", "--02-29"), contact("None", "")];
        let at = |y, m, d| midnight(NaiveDate::from_ymd_opt(y, m, d).unwrap()).unwrap();
        let found = events(&contacts, at(2027, 2, 1), at(2027, 3, 8), |name, age| format!("{name} {age:?}"));
        let titles: Vec<&str> = found.iter().map(|event| event.title.as_str()).collect();
        assert_eq!(titles, ["Ada Some(37)", "Leap None"]);
        assert_eq!(found[1].start, at(2027, 2, 28));
        assert!(found.iter().all(|event| event.all_day && event.end - event.start >= 23 * 3600));
    }
}
