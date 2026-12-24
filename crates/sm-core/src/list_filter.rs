// Narrowing and ordering the message list.
use crate::MessageSummary;
use crate::Sort;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Flagged,
    Attachments,
    ToMe,
}

pub const FILTERS: [(Filter, &str); 5] = [
    (Filter::All, "mail.filter.all"),
    (Filter::Unread, "mail.filter.unread"),
    (Filter::Flagged, "mail.filter.flagged"),
    (Filter::Attachments, "mail.filter.attachments"),
    (Filter::ToMe, "mail.filter.to_me"),
];

pub fn name(filter: Filter) -> String {
    crate::l10n::tr(FILTERS.iter().find(|(each, _)| *each == filter).map_or("mail.filter.all", |(_, key)| key))
}

// `own` are this account's addresses, lowercase.
pub fn keeps(filter: Filter, message: &MessageSummary, own: &[String]) -> bool {
    match filter {
        Filter::All => true,
        Filter::Unread => message.unread,
        Filter::Flagged => message.flagged,
        Filter::Attachments => message.attachments,
        Filter::ToMe => message.to.iter().any(|to| own.contains(to)),
    }
}

// By name or date; under one name the newest comes first either way.
pub fn sorted(mut list: Vec<MessageSummary>, sort: Sort, reversed: bool) -> Vec<MessageSummary> {
    let name = |message: &MessageSummary| match sort {
        Sort::Date => String::new(),
        Sort::From => message.from.to_lowercase(),
        Sort::Subject => crate::topic(&message.subject).to_lowercase(),
    };
    list.sort_by_cached_key(|message| (name(message), std::cmp::Reverse(message.date)));
    if reversed {
        list.reverse();
        if sort != Sort::Date {
            list.chunk_by_mut(|a, b| name(a) == name(b)).for_each(<[MessageSummary]>::reverse);
        }
    }
    list
}

// Unread, not in the list before, and newer than its oldest: a list holds only the newest few hundred,
// so an old message moving up into it when another leaves is not new mail.
pub fn fresh<'a>(old: &[MessageSummary], new: &'a [MessageSummary]) -> Vec<&'a MessageSummary> {
    let oldest = old.iter().map(|message| message.date).min().unwrap_or(i64::MIN);
    new.iter()
        .filter(|message| message.unread && message.date > oldest && !old.iter().any(|seen| seen.id == message.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Filter, keeps, sorted};
    use crate::MessageSummary;
    use crate::Sort;

    #[test]
    fn sorts_by_name_with_the_newest_first_under_each() {
        let message = |date: i64, from: &str, subject: &str| MessageSummary {
            id: date.to_string(),
            date,
            from: from.into(),
            subject: subject.into(),
            ..MessageSummary::default()
        };
        let list = vec![message(1, "bob", "Re: Lunch"), message(2, "Ada", "Plans"), message(3, "Bob", "lunch")];
        let ids = |sort, reversed| -> Vec<String> {
            sorted(list.clone(), sort, reversed).into_iter().map(|message| message.id).collect()
        };
        assert_eq!(ids(Sort::Date, false), ["3", "2", "1"]);
        assert_eq!(ids(Sort::Date, true), ["1", "2", "3"]);
        assert_eq!(ids(Sort::From, false), ["2", "3", "1"]);
        assert_eq!(ids(Sort::From, true), ["3", "1", "2"]);
        assert_eq!(ids(Sort::Subject, false), ["3", "1", "2"]);
    }

    #[test]
    fn keeps_what_the_filter_asks_for() {
        let own = ["me@x.org".to_string()];
        let message = MessageSummary { unread: true, to: vec!["team@x.org".into()], ..MessageSummary::default() };
        assert!(keeps(Filter::Unread, &message, &own));
        assert!(!keeps(Filter::Flagged, &message, &own));
        assert!(!keeps(Filter::ToMe, &message, &own));
        let mine = MessageSummary { to: vec!["me@x.org".into()], ..message };
        assert!(keeps(Filter::ToMe, &mine, &own));
    }

    #[test]
    fn tells_only_unread_mail_not_seen_before() {
        let message = |id: &str, unread| MessageSummary {
            id: id.into(),
            unread,
            date: id.parse().unwrap(),
            ..MessageSummary::default()
        };
        let old = [message("5", true), message("6", true)];
        let new = [message("4", true), message("6", true), message("7", false), message("8", true)];
        let ids: Vec<&str> = super::fresh(&old, &new).iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["8"], "4 moved up into the list as 5 left it");
        assert_eq!(super::fresh(&[], &new).len(), 3);
    }
}
