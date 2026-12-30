use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU8, Ordering};

fn locale() -> chrono::Locale {
    locale_of(crate::l10n::language())
}

fn locale_of(tag: &str) -> chrono::Locale {
    use chrono::Locale::*;
    match tag {
        "bg" => bg_BG,
        "ca" => ca_ES,
        "cs" => cs_CZ,
        "da" => da_DK,
        "de" => de_DE,
        "el" => el_GR,
        "es" => es_ES,
        "et" => et_EE,
        "fi" => fi_FI,
        "fr" => fr_FR,
        "hi" => hi_IN,
        "hr" => hr_HR,
        "hu" => hu_HU,
        "id" => id_ID,
        "it" => it_IT,
        "ja" => ja_JP,
        "ko" => ko_KR,
        "lt" => lt_LT,
        "lv" => lv_LV,
        "nb" => nb_NO,
        "nl" => nl_NL,
        "pl" => pl_PL,
        "pt-BR" => pt_BR,
        "pt-PT" => pt_PT,
        "ro" => ro_RO,
        "sk" => sk_SK,
        "sl" => sl_SI,
        "sr" => sr_RS,
        "sv" => sv_SE,
        "th" => th_TH,
        "tr" => tr_TR,
        "uk" => uk_UA,
        "vi" => vi_VN,
        "zh-Hans" => zh_CN,
        "zh-Hant" => zh_TW,
        _ => en_US,
    }
}

// A day with names in the app's language; the strftime pattern comes from a translation too.
pub fn day(day: NaiveDate, pattern: &str) -> String {
    let pattern = standalone(pattern, day.month0(), locale());
    written(day.format_localized(&pattern, locale())).unwrap_or_else(|| day.format("%Y-%m-%d").to_string())
}

// As `day`, for a day and time.
pub fn at(at: chrono::NaiveDateTime, pattern: &str) -> String {
    let pattern = standalone(pattern, at.month0(), locale());
    let utc = chrono::Utc.from_utc_datetime(&at);
    written(utc.format_localized(&pattern, locale())).unwrap_or_else(|| at.format("%Y-%m-%d %H:%M").to_string())
}

// None for a pattern chrono can't write, which `to_string` would panic on.
fn written(formatted: impl std::fmt::Display) -> Option<String> {
    use std::fmt::Write;
    let mut text = String::new();
    write!(text, "{formatted}").ok().map(|()| text)
}

// %OB, which chrono can't write, is the month's own name ("gener", "styczeń"), where %B is the form
// after a day number in some languages ("de gener", "stycznia").
fn standalone(pattern: &str, month0: u32, locale: chrono::Locale) -> String {
    let names = pure_rust_locales::locale_match!(locale => LC_TIME::ALT_MON);
    let name = names.and_then(|names| names.get(month0 as usize)).copied().unwrap_or("%B");
    pattern.replace("%OB", name)
}

// The mail list's heading, as Outlook's (today, yesterday, this and last week and month, the year's months,
// then years), and the time shown on the row.
pub fn group_and_time(timestamp: i64, now: DateTime<Local>) -> (String, String) {
    let Some(date) = Local.timestamp_opt(timestamp, 0).single() else { return (String::new(), String::new()) };
    let (day, today) = (date.date_naive(), now.date_naive());
    let this_week = week_start(today);
    let this_month = today.with_day(1).unwrap_or(today);
    let group = match (today - day).num_days() {
        ..=0 => crate::t!("mail.group.today"),
        1 => crate::t!("mail.group.yesterday"),
        _ if day >= this_week => crate::t!("mail.group.this_week"),
        _ if day >= this_week - Days::new(7) => crate::t!("mail.group.last_week"),
        _ if day >= this_month => crate::t!("mail.group.this_month"),
        _ if day >= this_month - Months::new(1) => crate::t!("mail.group.last_month"),
        _ if day.year() == today.year() => capitalized(&self::day(day, "%OB")),
        _ => day.year().to_string(),
    };
    let time = match (today - day).num_days() {
        ..=0 => date.format("%H:%M").to_string(),
        1..=6 => at(date.naive_local(), &crate::t!("dates.weekday_time")),
        _ => date.format("%Y-%m-%d").to_string(),
    };
    (group, time)
}

// Hungarian month names are written small.
fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

// Days after Monday the week starts; set once from the settings.
static FIRST_DAY: AtomicU8 = AtomicU8::new(0);

pub fn set_first_day(days_after_monday: u8) {
    FIRST_DAY.store(days_after_monday % 7, Ordering::Relaxed);
}

pub fn week_start(date: NaiveDate) -> NaiveDate {
    week_start_on(date, FIRST_DAY.load(Ordering::Relaxed))
}

pub fn week_start_on(date: NaiveDate, days_after_monday: u8) -> NaiveDate {
    let back = (date.weekday().num_days_from_monday() + 7 - u32::from(days_after_monday % 7)) % 7;
    date - Days::new(back.into())
}

// How much of the calendar is shown; `first` is the first day shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Span {
    Day,
    // Two to seven days from the chosen one, Outlook's Day menu.
    Days(u8),
    WorkWeek,
    #[default]
    Week,
    Month,
    // The coming two weeks as a list.
    Agenda,
    Year,
}

const AGENDA_DAYS: u64 = 14;

impl Span {
    pub const ALL: [Span; 6] = [Span::Day, Span::WorkWeek, Span::Week, Span::Month, Span::Year, Span::Agenda];

    // Stays English: an id.
    pub fn name(self) -> &'static str {
        match self {
            Span::Day | Span::Days(_) => "Day",
            Span::WorkWeek => "Work week",
            Span::Week => "Week",
            Span::Month => "Month",
            Span::Agenda => "Agenda",
            Span::Year => "Year",
        }
    }

    // The name shown on its button.
    pub fn title(self) -> String {
        match self {
            Span::Day => crate::t!("calendar.span.day"),
            Span::Days(count) => crate::t!("calendar.span.days", count = count),
            Span::WorkWeek => crate::t!("calendar.span.work_week"),
            Span::Week => crate::t!("calendar.span.week"),
            Span::Month => crate::t!("calendar.span.month"),
            Span::Agenda => crate::t!("calendar.span.agenda"),
            Span::Year => crate::t!("calendar.span.year"),
        }
    }

    pub fn first(self, day: NaiveDate) -> NaiveDate {
        match self {
            Span::Day | Span::Days(_) | Span::Agenda => day,
            // Monday to Friday, whichever day weeks start on.
            Span::WorkWeek => week_start_on(day, 0),
            Span::Week => week_start(day),
            Span::Month => week_start(day.with_day(1).unwrap_or(day)),
            Span::Year => day.with_ordinal(1).unwrap_or(day),
        }
    }

    // Month: six whole weeks around it.
    pub fn days(self, first: NaiveDate) -> Vec<NaiveDate> {
        let count = match self {
            Span::Day => 1,
            Span::Days(count) => count.clamp(1, 7) as u64,
            Span::WorkWeek => 5,
            Span::Week => 7,
            Span::Month => 42,
            Span::Agenda => AGENDA_DAYS,
            Span::Year => (first + Months::new(12)).signed_duration_since(first).num_days() as u64,
        };
        (0..count).map(|offset| first + Days::new(offset)).collect()
    }

    // The month a view mostly shows: a month view's first week can start in the month before.
    pub fn month(first: NaiveDate) -> NaiveDate {
        let inside = first + Days::new(6);
        inside.with_day(1).unwrap_or(inside)
    }

    pub fn step(self, first: NaiveDate, forward: bool) -> NaiveDate {
        let by = |days: u64| if forward { first + Days::new(days) } else { first - Days::new(days) };
        match self {
            Span::Day => by(1),
            Span::Days(count) => by(count.clamp(1, 7) as u64),
            Span::Agenda => by(AGENDA_DAYS),
            Span::WorkWeek | Span::Week => by(7),
            Span::Year if forward => first + Months::new(12),
            Span::Year => first - Months::new(12),
            // The month's first day; its grid starts in the month before, which `first` would read back.
            Span::Month => {
                let month = Self::month(first);
                if forward { month + Months::new(1) } else { month - Months::new(1) }
            }
        }
    }

    pub fn in_month(self, first: NaiveDate, day: NaiveDate) -> bool {
        self != Span::Month || Self::month(first).month() == day.month()
    }

    pub fn label(self, first: NaiveDate) -> String {
        let days = self.days(first);
        let last = days[days.len() - 1];
        let range =
            |from: String, to: String| crate::t!("dates.range", first = day(first, &from), last = day(last, &to));
        match self {
            Span::Day => day(first, &crate::t!("dates.full")),
            Span::Month => day(Self::month(first), &crate::t!("dates.month_year")),
            Span::Year => first.format("%Y").to_string(),
            _ if first.year() != last.year() => range(crate::t!("dates.range.date"), crate::t!("dates.range.date")),
            _ if first.month() != last.month() => {
                range(crate::t!("dates.range.month_day"), crate::t!("dates.range.month_day_year"))
            }
            _ => range(crate::t!("dates.range.month_day"), crate::t!("dates.range.day_year")),
        }
    }
}

// The local days that events from `start` to `end` (seconds) touch, within `start..end`.
pub fn busy_days(events: impl Iterator<Item = (i64, i64)>, start: i64, end: i64) -> HashSet<NaiveDate> {
    let day = |at: i64| Local.timestamp_opt(at, 0).earliest().map(|time| time.date_naive());
    let mut busy = HashSet::new();
    for (from, to) in events.filter(|(from, to)| *from < end && (*to).max(from + 1) > start) {
        let (Some(first), Some(last)) = (day(from.max(start)), day((to.max(from + 1) - 1).min(end - 1))) else {
            continue;
        };
        busy.extend(first.iter_days().take_while(|day| *day <= last));
    }
    busy
}

// Every IANA zone's name, as `Europe/Budapest`.
pub fn zones() -> impl Iterator<Item = &'static str> {
    chrono_tz::TZ_VARIANTS.iter().map(|zone| zone.name())
}

// The computer's zone, as `Europe/Budapest`; none if not known.
pub fn local_zone() -> Option<String> {
    iana_time_zone::get_timezone().ok().filter(|zone| zone.parse::<chrono_tz::Tz>().is_ok())
}

// What the clock says at `time` in `zone`; the computer's zone when none or unknown.
pub fn wall(time: i64, zone: Option<&str>) -> NaiveDateTime {
    let shown = match zone.and_then(|zone| zone.parse::<chrono_tz::Tz>().ok()) {
        Some(zone) => zone.timestamp_opt(time, 0).earliest().map(|time| time.naive_local()),
        None => Local.timestamp_opt(time, 0).earliest().map(|time| time.naive_local()),
    };
    shown.unwrap_or_default()
}

// The moment a clock in `zone` shows `wall`; a time in a DST gap counts from the hour after it.
pub fn instant(wall: NaiveDateTime, zone: Option<&str>) -> Option<i64> {
    let at = |wall: NaiveDateTime| match zone.and_then(|zone| zone.parse::<chrono_tz::Tz>().ok()) {
        Some(zone) => zone.from_local_datetime(&wall).earliest().map(|time| time.timestamp()),
        None => Local.from_local_datetime(&wall).earliest().map(|time| time.timestamp()),
    };
    at(wall).or_else(|| at(wall + chrono::TimeDelta::hours(1)))
}

// What the clock says in `zone` at each local hour of `day`, and the zone's short name then.
pub fn zone_hours(zone: &str, day: NaiveDate) -> Option<(String, Vec<String>)> {
    let zone: chrono_tz::Tz = zone.parse().ok()?;
    let at = |hour: i64| DateTime::from_timestamp(midnight(day) + hour * 3600, 0).map(|time| time.with_timezone(&zone));
    let labels = (0..24)
        .map(|hour| {
            let time = at(hour)?;
            Some(if time.minute() == 0 { time.format("%H:00").to_string() } else { time.format("%H:%M").to_string() })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((at(12)?.format("%Z").to_string(), labels))
}

pub fn midnight(date: NaiveDate) -> i64 {
    Local.from_local_datetime(&date.and_time(NaiveTime::MIN)).earliest().map_or(0, |time| time.timestamp())
}

// Starts from `from`, every `step`, where an event of `length` before `to` meets no one's busy time;
// people whose times are not known don't count.
pub fn free_starts(busy: &[crate::Busy], from: i64, to: i64, length: i64, step: i64, most: usize) -> Vec<i64> {
    let taken = |start: i64| {
        let spans = busy.iter().filter_map(|(_, spans)| spans.as_ref()).flatten();
        spans.into_iter().any(|&(busy_from, busy_to)| busy_from < start + length && busy_to > start)
    };
    let first = from + (step - from.rem_euclid(step)) % step;
    (0..)
        .map(|at| first + at * step)
        .take_while(|start| start + length <= to)
        .filter(|start| !taken(*start))
        .take(most)
        .collect()
}

// Whole local days later (or earlier), at the same clock time.
pub fn days_later(time: i64, days: i64) -> i64 {
    let Some(local) = Local.timestamp_opt(time, 0).earliest() else { return time + days * 86_400 };
    let moved = local.naive_local() + chrono::TimeDelta::days(days);
    Local.from_local_datetime(&moved).earliest().map_or(time + days * 86_400, |moved| moved.timestamp())
}

// The local days from one time's to the other's.
pub fn days_between(from: i64, to: i64) -> i64 {
    let day = |time| Local.timestamp_opt(time, 0).earliest().map(|time| time.date_naive());
    day(from).zip(day(to)).map_or(0, |(from, to)| (to - from).num_days())
}

pub fn lanes(spans: &[(i64, i64)]) -> Vec<(usize, usize)> {
    let mut placed = vec![(0, 1); spans.len()];
    let mut ends: Vec<i64> = Vec::new();
    let (mut first, mut cluster_end) = (0, i64::MIN);
    for (index, &(start, end)) in spans.iter().enumerate() {
        if start >= cluster_end {
            placed[first..index].iter_mut().for_each(|item| item.1 = ends.len());
            ends.clear();
            first = index;
        }
        let lane = ends.iter().position(|&lane_end| lane_end <= start).unwrap_or(ends.len());
        if lane == ends.len() {
            ends.push(end);
        } else {
            ends[lane] = end;
        }
        placed[index].0 = lane;
        cluster_end = cluster_end.max(end);
    }
    placed[first..].iter_mut().for_each(|item| item.1 = ends.len());
    placed
}

// "At the start" still fires for a few minutes after it.
const LATE: i64 = 5 * 60;

// Due from its reminder until shortly after the start.
pub fn due(event: &crate::CalendarEvent, now: i64) -> bool {
    event.reminder.is_some_and(|minutes| event.start - minutes * 60 <= now) && now < event.start + LATE
}

// "2026-12-24" in local time, from Unix ms.
pub fn local_day(ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(ms).map(|at| at.with_timezone(&Local).format("%Y-%m-%d").to_string())
}

// A reminder's snooze buttons: action id, label, seconds.
pub const REMINDER_SNOOZE: [(&str, &str, i64); 2] =
    [("snooze-5", "Snooze 5 min", 300), ("snooze-15", "Snooze 15 min", 900)];

pub fn reminder_snooze(action: &str) -> Option<i64> {
    REMINDER_SNOOZE.iter().find(|(id, ..)| *id == action).map(|(.., seconds)| *seconds)
}

// What wakes now, taken out of `snoozed`.
pub fn woken<T>(snoozed: &mut Vec<(i64, T)>, now: i64) -> Vec<T> {
    let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(snoozed).into_iter().partition(|(until, _)| *until <= now);
    *snoozed = waiting;
    due.into_iter().map(|(_, item)| item).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_a_months_own_name() {
        let (january, polish) = (NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(), super::locale_of("pl"));
        let written = |pattern: &str, locale| {
            january.format_localized(&super::standalone(pattern, 0, locale), locale).to_string()
        };
        assert_eq!((written("%OB", polish), written("%-d %B", polish)), ("styczeń".into(), "15 stycznia".into()));
        assert_eq!(written("%OB %Y", chrono::Locale::en_US), "January 2027");
    }

    #[test]
    fn every_languages_date_patterns_are_written() {
        let date = NaiveDate::from_ymd_opt(2027, 1, 15).unwrap().and_hms_opt(9, 5, 0).unwrap();
        let file = |tag: &str| crate::l10n::FILES.iter().find(|(own, _)| *own == tag).map(|(_, text)| *text);
        let english: serde_json::Value = serde_json::from_str(file("en").unwrap()).unwrap();
        let named = ["print.date", "reading.date", "respond.quote.date", "snooze.when"];
        let patterns: Vec<&String> = english
            .as_object()
            .unwrap()
            .keys()
            .filter(|key| {
                key.starts_with("dates.") || key.starts_with("calendar.date.") || named.contains(&key.as_str())
            })
            .collect();
        for (tag, text) in crate::l10n::FILES {
            let own: serde_json::Value = serde_json::from_str(text).unwrap();
            for key in &patterns {
                let Some(pattern) = own[key.as_str()]["message"].as_str() else { continue };
                let locale = super::locale_of(tag);
                let pattern = super::standalone(pattern, 0, locale);
                let formatted = date.and_utc().format_localized(&pattern, locale);
                assert!(super::written(formatted).is_some(), "{tag}: {key}: {pattern}");
            }
        }
        assert_eq!(super::at(date, "%Q bad"), "2027-01-15 09:05");
    }

    #[test]
    fn every_language_has_its_dates() {
        let listed: serde_json::Value = serde_json::from_str(crate::l10n::LOCALES).unwrap();
        for locale in listed["locales"].as_array().unwrap() {
            let tag = locale["tag"].as_str().unwrap();
            assert!(tag == "en" || super::locale_of(tag) != chrono::Locale::en_US, "{tag} has no date names");
        }
    }

    #[test]
    fn reads_and_writes_a_clock_in_another_zone() {
        let wall = NaiveDate::from_ymd_opt(2027, 1, 15).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let at = super::instant(wall, Some("America/New_York")).unwrap();
        assert_eq!(at, 1_768_485_600 + 365 * 86_400);
        assert_eq!(super::wall(at, Some("America/New_York")), wall);
        assert_eq!(super::wall(at, Some("Asia/Tokyo")).format("%H:%M").to_string(), "23:00");
        let gap = NaiveDate::from_ymd_opt(2027, 3, 14).unwrap().and_hms_opt(2, 30, 0).unwrap();
        assert!(super::instant(gap, Some("America/New_York")).is_some());
    }

    #[test]
    fn finds_times_free_for_everyone() {
        let busy = vec![
            ("a@x".to_string(), Some(vec![(1000, 3000)])),
            ("b@x".to_string(), Some(vec![(3600, 5400)])),
            ("c@x".to_string(), None),
        ];
        assert_eq!(super::free_starts(&busy, 0, 9000, 900, 900, 3), [0, 5400, 6300]);
        assert_eq!(super::free_starts(&busy, 100, 1000, 900, 900, 3), Vec::<i64>::new());
        assert_eq!(super::free_starts(&[], 100, 2800, 900, 900, 5), [900, 1800]);
    }

    #[test]
    fn moves_by_whole_days() {
        let monday = super::midnight(chrono::NaiveDate::from_ymd_opt(2027, 3, 22).unwrap()) + 9 * 3600;
        let friday = super::days_later(monday, 4);
        assert_eq!(super::days_between(monday, friday), 4);
        // Across the change to summer time the clock time stays.
        let next = super::days_later(monday, 14);
        assert_eq!(
            chrono::Local.timestamp_opt(next, 0).unwrap().time(),
            chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap()
        );
        assert_eq!(super::days_later(friday, -4), monday);
    }

    use super::*;

    #[test]
    fn names_days_in_the_apps_language() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let hungarian = day.format_localized("%Y. %B %-d., %A", locale_of("hu")).to_string();
        let english = day.format_localized("%A, %B %-d", locale_of("en")).to_string();
        assert_eq!((hungarian.as_str(), english.as_str()), ("2026. december 21., hétfő", "Monday, December 21"));
    }

    #[test]
    fn weeks_start_on_the_chosen_day() {
        let tuesday = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        assert_eq!(week_start_on(tuesday, 0).day(), 21);
        assert_eq!(week_start_on(tuesday, 6).day(), 20);
        assert_eq!(week_start_on(tuesday, 5).day(), 19);
        assert_eq!(week_start_on(tuesday - Days::new(2), 6).day(), 20);
    }

    #[test]
    fn marks_the_days_events_touch() {
        let day = |year, month, date| NaiveDate::from_ymd_opt(year, month, date).unwrap();
        let at = |year, month, date, hour: i64| midnight(day(year, month, date)) + hour * 3600;
        let events = [
            (at(2026, 12, 1, 9), at(2026, 12, 1, 10)),
            (at(2026, 12, 30, 0), at(2027, 1, 2, 0)),
            (at(2026, 11, 1, 0), at(2026, 11, 2, 0)),
        ];
        let busy = busy_days(events.into_iter(), midnight(day(2026, 12, 1)), midnight(day(2027, 1, 1)));
        let mut busy: Vec<NaiveDate> = busy.into_iter().collect();
        busy.sort();
        assert_eq!(busy, [day(2026, 12, 1), day(2026, 12, 30), day(2026, 12, 31)]);
    }

    #[test]
    fn tells_the_hours_elsewhere() {
        let day = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
        let (_, utc) = zone_hours("UTC", day).unwrap();
        let (name, india) = zone_hours("Asia/Kolkata", day).unwrap();
        assert_eq!((utc.len(), name.as_str()), (24, "IST"));
        let minutes = |label: &String| label[3..].parse::<u32>().unwrap();
        assert!(utc.iter().zip(&india).all(|(utc, india)| minutes(india) == (minutes(utc) + 30) % 60), "{india:?}");
        assert!(zone_hours("Mars/Base", day).is_none() && zones().any(|zone| zone == "Europe/Budapest"));
    }

    #[test]
    fn spans_step_and_name_themselves() {
        let day = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let first = Span::Month.first(day(12, 22));
        assert_eq!(first, day(11, 30));
        assert_eq!(Span::Month.days(first).len(), 42);
        assert_eq!(Span::Month.label(first), "December 2026");
        let next = Span::Month.step(first, true);
        assert_eq!((next, Span::Month.first(next)), (NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(), day(12, 28)));
        assert_eq!(Span::Month.step(first, false), day(11, 1));
        assert!(Span::Month.in_month(first, day(12, 1)) && !Span::Month.in_month(first, day(11, 30)));
        assert_eq!(Span::WorkWeek.label(Span::WorkWeek.first(day(12, 22))), "December 21 – 25, 2026");
        assert_eq!(Span::Week.label(day(11, 30)), "November 30 – December 6, 2026");
        assert_eq!(Span::Day.step(day(12, 22), false), day(12, 21));
        assert_eq!(Span::Days(3).first(day(12, 22)), day(12, 22));
        assert_eq!(Span::Days(3).days(day(12, 22)), [day(12, 22), day(12, 23), day(12, 24)]);
        assert_eq!(Span::Days(3).step(day(12, 22), true), day(12, 25));
        assert_eq!(Span::Days(3).label(day(12, 22)), "December 22 – 24, 2026");
        assert_eq!(Span::Agenda.label(day(12, 22)), "December 22, 2026 – January 4, 2027");
        let year = Span::Year.first(day(12, 22));
        assert_eq!((year, Span::Year.days(year).len(), Span::Year.label(year)), (day(1, 1), 365, "2026".into()));
        assert_eq!(Span::Year.step(year, true), NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
    }

    #[test]
    fn wakes_snoozed_reminders_on_time() {
        let mut snoozed = vec![(100, "a"), (300, "b")];
        assert_eq!(woken(&mut snoozed, 200), ["a"]);
        assert_eq!(snoozed, [(300, "b")]);
        assert_eq!(reminder_snooze("snooze-15"), Some(900));
    }

    #[test]
    fn groups_by_calendar_day() {
        let now = Local.with_ymd_and_hms(2026, 11, 26, 9, 30, 0).unwrap();
        let at = |d, h, m| Local.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap().timestamp();
        let group = |timestamp| group_and_time(timestamp, now).0;
        assert_eq!(group_and_time(at(26, 0, 5), now), ("Today".into(), "00:05".into()));
        assert_eq!(group_and_time(at(25, 23, 59), now), ("Yesterday".into(), "Wed 23:59".into()));
        // Thursday 26th: the week began on Monday 23rd.
        assert_eq!(group(at(23, 8, 0)), "This week");
        assert_eq!(group_and_time(at(20, 8, 0), now), ("Last week".into(), "Fri 08:00".into()));
        assert_eq!(group(at(16, 8, 0)), "Last week");
        assert_eq!(group_and_time(at(15, 8, 0), now), ("This month".into(), "2026-11-15".into()));
        let month = |m, d| Local.with_ymd_and_hms(2026, m, d, 8, 0, 0).unwrap().timestamp();
        assert_eq!(group(month(10, 1)), "Last month");
        assert_eq!(group(month(9, 30)), "September");
        assert_eq!(group(Local.with_ymd_and_hms(2024, 5, 1, 8, 0, 0).unwrap().timestamp()), "2024");
        assert_eq!(capitalized("október"), "Október");
    }

    #[test]
    fn weeks_start_on_monday() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!(week_start(day(1)), NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert_eq!(week_start(day(6)), NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert_eq!(week_start(day(7)), day(7));
        assert_eq!(Local.timestamp_opt(midnight(day(7)), 0).unwrap().format("%d %H:%M").to_string(), "07 00:00");
    }

    #[test]
    fn overlapping_events_share_the_width() {
        assert_eq!(lanes(&[(0, 10), (5, 15), (20, 30)]), [(0, 2), (1, 2), (0, 1)]);
        assert_eq!(lanes(&[(0, 10), (5, 15), (12, 20)]), [(0, 2), (1, 2), (0, 2)]);
        assert_eq!(lanes(&[(0, 10), (10, 20)]), [(0, 1), (0, 1)]);
        assert!(lanes(&[]).is_empty());
    }

    #[test]
    fn is_due_from_its_reminder_until_just_after_the_start() {
        let event = crate::CalendarEvent { start: 10_000, reminder: Some(15), ..crate::CalendarEvent::default() };
        assert!(!super::due(&event, 10_000 - 15 * 60 - 1));
        assert!(super::due(&event, 10_000 - 15 * 60));
        assert!(super::due(&event, 10_000 + super::LATE - 1));
        assert!(!super::due(&event, 10_000 + super::LATE));
        assert!(!super::due(&crate::CalendarEvent { reminder: None, ..event }, 10_000));
    }
}
