use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveTime, TimeZone};

pub fn group_and_time(timestamp: i64, now: DateTime<Local>) -> (&'static str, String) {
    let Some(date) = Local.timestamp_opt(timestamp, 0).single() else { return ("Older", String::new()) };
    match (now.date_naive() - date.date_naive()).num_days() {
        ..=0 => ("Today", date.format("%H:%M").to_string()),
        1 => ("Yesterday", date.format("%a %H:%M").to_string()),
        2..=6 => ("Last 7 days", date.format("%a %H:%M").to_string()),
        _ => ("Older", date.format("%Y-%m-%d").to_string()),
    }
}

pub fn week_start(date: NaiveDate) -> NaiveDate {
    date - Days::new(date.weekday().num_days_from_monday().into())
}

pub fn midnight(date: NaiveDate) -> i64 {
    Local.from_local_datetime(&date.and_time(NaiveTime::MIN)).earliest().map_or(0, |time| time.timestamp())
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
    use super::*;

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
        assert_eq!(group_and_time(at(26, 0, 5), now), ("Today", "00:05".into()));
        assert_eq!(group_and_time(at(25, 23, 59), now), ("Yesterday", "Wed 23:59".into()));
        assert_eq!(group_and_time(at(20, 8, 0), now), ("Last 7 days", "Fri 08:00".into()));
        assert_eq!(group_and_time(at(19, 8, 0), now), ("Older", "2026-11-19".into()));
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
