// Trash and Junk emptied of mail that has sat there some days, counted from when it was first seen there.
use std::collections::BTreeMap;

use crate::MessageSummary;

// Message id → first seen, Unix seconds; one per folder.
pub type Seen = BTreeMap<String, i64>;

// Updates what was seen and gives the ids whose time is up.
pub fn expired(seen: &mut Seen, list: &[MessageSummary], now: i64, days: u32) -> Vec<String> {
    seen.retain(|id, _| list.iter().any(|message| message.id == *id));
    for message in list {
        seen.entry(message.id.clone()).or_insert(now);
    }
    if days == 0 {
        return Vec::new();
    }
    let limit = now - i64::from(days) * 86_400;
    seen.iter().filter(|(_, first)| **first <= limit).map(|(id, _)| id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_from_when_mail_was_first_seen() {
        let message = |id: &str| MessageSummary { id: id.into(), date: 0, ..MessageSummary::default() };
        let mut seen = Seen::from([("1".to_string(), 0), ("gone".to_string(), 0)]);
        let day = 86_400;
        assert_eq!(expired(&mut seen, &[message("1"), message("2")], 30 * day, 30), ["1"]);
        assert_eq!(seen.get("2"), Some(&(30 * day)));
        assert!(!seen.contains_key("gone"));
        assert!(expired(&mut seen, &[message("2")], 59 * day, 30).is_empty());
        assert_eq!(expired(&mut seen, &[message("2")], 60 * day, 30), ["2"]);
        assert!(expired(&mut seen, &[message("2")], 90 * day, 0).is_empty());
    }
}
