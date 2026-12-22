// Snoozed mail waits in a folder of this name and goes back when its time comes.
use chrono::{DateTime, Datelike, Days, Local, NaiveTime, TimeZone, Timelike, Weekday};
use serde::{Deserialize, Serialize};

use crate::MessageSummary;

pub const FOLDER: &str = "Snoozed";
// Mail not found this long after its time was moved away by hand.
const GIVE_UP: i64 = 86_400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snoozed {
    pub key: String,
    // Unix seconds.
    pub until: i64,
    // The folder it came from.
    pub back_to: String,
}

// shortcut: moving changes a message's id, so it is known by date, sender and subject; two alike are taken as one.
pub fn key(message: &MessageSummary) -> String {
    format!("{}|{}|{}", message.date, message.from_address, message.subject)
}

fn at(day: chrono::NaiveDate, hour: u32) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&day.and_time(NaiveTime::from_hms_opt(hour, 0, 0)?)).earliest()
}

// Gmail's choices: three hours on while still today, tomorrow, the weekend, next week; mornings at 8.
pub fn presets(now: DateTime<Local>) -> Vec<(String, DateTime<Local>)> {
    let today = now.date_naive();
    let mut found = Vec::new();
    if let Some(later) = at(today, now.hour() + 3).filter(|_| now.hour() + 3 <= 21) {
        found.push((crate::t!("snooze.later_today"), later));
    }
    found.extend(
        today.checked_add_days(Days::new(1)).and_then(|day| at(day, 8)).map(|day| (crate::t!("snooze.tomorrow"), day)),
    );
    let ahead = |weekday: Weekday| {
        let days = (7 + weekday.num_days_from_monday() - today.weekday().num_days_from_monday()) % 7;
        today.checked_add_days(Days::new(if days == 0 { 7 } else { days.into() }))
    };
    if !matches!(today.weekday(), Weekday::Fri | Weekday::Sat | Weekday::Sun) {
        found.extend(ahead(Weekday::Sat).and_then(|day| at(day, 8)).map(|day| (crate::t!("snooze.this_weekend"), day)));
    }
    found.extend(ahead(Weekday::Mon).and_then(|day| at(day, 8)).map(|day| (crate::t!("snooze.next_week"), day)));
    found
}

// What goes back now: (folder, ids) moves, and the keys done with.
pub fn waking(snoozed: &[Snoozed], waiting: &[MessageSummary], now: i64) -> (Vec<(String, Vec<String>)>, Vec<String>) {
    let (mut moves, mut done) = (Vec::<(String, Vec<String>)>::new(), Vec::new());
    for entry in snoozed.iter().filter(|entry| entry.until <= now) {
        match waiting.iter().find(|message| key(message) == entry.key) {
            Some(message) => {
                match moves.iter_mut().find(|(to, _)| *to == entry.back_to) {
                    Some((_, ids)) => ids.push(message.id.clone()),
                    None => moves.push((entry.back_to.clone(), vec![message.id.clone()])),
                }
                done.push(entry.key.clone());
            }
            None if entry.until + GIVE_UP <= now => done.push(entry.key.clone()),
            None => {}
        }
    }
    (moves, done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_the_usual_times() {
        // A Wednesday afternoon.
        let now = Local.with_ymd_and_hms(2026, 12, 23, 14, 20, 0).unwrap();
        let shown: Vec<(String, String)> =
            presets(now).into_iter().map(|(name, at)| (name, at.format("%a %d %H:%M").to_string())).collect();
        assert_eq!(
            shown,
            [
                ("Later today".to_string(), "Wed 23 17:00".to_string()),
                ("Tomorrow".into(), "Thu 24 08:00".into()),
                ("This weekend".into(), "Sat 26 08:00".into()),
                ("Next week".into(), "Mon 28 08:00".into()),
            ]
        );
        let sunday_night = Local.with_ymd_and_hms(2026, 12, 27, 22, 0, 0).unwrap();
        let names: Vec<String> = presets(sunday_night).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Tomorrow", "Next week"]);
    }

    #[test]
    fn wakes_what_is_due_and_forgets_what_went_elsewhere() {
        let message = |id: &str, date| MessageSummary { id: id.into(), date, ..MessageSummary::default() };
        let waiting = [message("7", 1), message("8", 2)];
        let entry = |date, until| Snoozed { key: key(&message("", date)), until, back_to: "INBOX".into() };
        let snoozed = [entry(1, 100), entry(2, 500), entry(3, 100), entry(4, 100 - GIVE_UP)];
        let (moves, done) = waking(&snoozed, &waiting, 100);
        assert_eq!(moves, [("INBOX".to_string(), vec!["7".to_string()])]);
        assert_eq!(done, [snoozed[0].key.clone(), snoozed[3].key.clone()]);
    }
}
