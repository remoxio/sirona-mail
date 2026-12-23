// Search words: from:, to:, subject:, is:unread/read/flagged, has:attachment, after:, before:, "quoted words".
use chrono::NaiveDate;

use crate::MessageSummary;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub words: Vec<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    pub unread: Option<bool>,
    pub flagged: bool,
    pub attachment: bool,
    pub after: Option<NaiveDate>,
    pub before: Option<NaiveDate>,
}

fn tokens(text: &str) -> Vec<String> {
    let (mut found, mut word, mut quoted) = (Vec::new(), String::new(), false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => found.extend((!word.is_empty()).then(|| std::mem::take(&mut word))),
            c => word.push(c),
        }
    }
    found.extend((!word.is_empty()).then_some(word));
    found
}

fn day(text: &str) -> Option<NaiveDate> {
    ["%Y-%m-%d", "%Y/%m/%d", "%Y.%m.%d"].iter().find_map(|format| NaiveDate::parse_from_str(text, format).ok())
}

pub fn parse(text: &str) -> Query {
    let mut query = Query::default();
    for token in tokens(text) {
        let Some((name, value)) = token.split_once(':').filter(|(_, value)| !value.is_empty()) else {
            query.words.push(token);
            continue;
        };
        let value = value.to_string();
        match (name.to_ascii_lowercase().as_str(), value.to_ascii_lowercase().as_str()) {
            ("from", _) => query.from.push(value),
            ("to", _) => query.to.push(value),
            ("subject", _) => query.subject.push(value),
            ("is", "unread") => query.unread = Some(true),
            ("is", "read") => query.unread = Some(false),
            ("is", "flagged" | "starred") => query.flagged = true,
            ("has", "attachment" | "attachments") => query.attachment = true,
            ("after" | "since", _) if day(&value).is_some() => query.after = day(&value),
            ("before", _) if day(&value).is_some() => query.before = day(&value),
            _ => query.words.push(token),
        }
    }
    query
}

impl Query {
    // What a summary can tell; servers' text matching is left to them.
    pub fn keeps(&self, message: &MessageSummary) -> bool {
        self.unread.is_none_or(|unread| message.unread == unread)
            && (!self.flagged || message.flagged)
            && (!self.attachment || message.attachments)
            && self.after.is_none_or(|day| message.date >= crate::dates::midnight(day))
            && self.before.is_none_or(|day| message.date < crate::dates::midnight(day))
    }

    // For lists searched here: every part, words in the sender, subject or preview.
    pub fn matches(&self, message: &MessageSummary) -> bool {
        self.matches_in(message, "")
    }

    // As `matches`, words also in the body kept here.
    pub fn matches_in(&self, message: &MessageSummary, body: &str) -> bool {
        let has = |text: &str, part: &String| text.to_lowercase().contains(&part.to_lowercase());
        let from = format!("{} {}", message.from, message.from_address);
        let all = format!("{from} {} {} {body}", message.subject, message.preview);
        self.keeps(message)
            && self.words.iter().all(|word| has(&all, word))
            && self.from.iter().all(|part| has(&from, part))
            && self.to.iter().all(|part| message.to.iter().any(|to| has(to, part)))
            && self.subject.iter().all(|part| has(&message.subject, part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_search_words() {
        let query =
            parse(r#"from:ada "big plan" has:attachment is:unread before:2026-12-01 note:x subject:"Q4 review""#);
        assert_eq!(query.from, ["ada"]);
        assert_eq!(query.words, ["big plan", "note:x"]);
        assert_eq!(query.subject, ["Q4 review"]);
        assert_eq!((query.attachment, query.unread, query.flagged), (true, Some(true), false));
        assert_eq!(query.before, NaiveDate::from_ymd_opt(2026, 12, 1));
        assert_eq!(parse("before:soon").words, ["before:soon"]);
        assert_eq!(parse("  "), Query::default());
    }

    #[test]
    fn matches_a_list_by_every_part() {
        let message = MessageSummary {
            from: "Ada Weber".into(),
            from_address: "ada@example.com".into(),
            subject: "Q4 roadmap".into(),
            unread: true,
            attachments: true,
            date: crate::dates::midnight(NaiveDate::from_ymd_opt(2026, 11, 5).unwrap()) + 3600,
            ..MessageSummary::default()
        };
        assert!(parse("from:ada@example roadmap has:attachment after:2026-11-05").matches(&message));
        assert!(!parse("from:bob").matches(&message));
        assert!(!parse("is:read").matches(&message));
        assert!(!parse("before:2026-11-05").matches(&message));
        assert!(parse("").matches(&message));
    }
}
