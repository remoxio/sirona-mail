// Narrowing the message list: unread, flagged, with files, or sent to me.
use sm_core::MessageSummary;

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
    (Filter::All, "All"),
    (Filter::Unread, "Unread"),
    (Filter::Flagged, "Flagged"),
    (Filter::Attachments, "Has files"),
    (Filter::ToMe, "To me"),
];

pub fn name(filter: Filter) -> &'static str {
    FILTERS.iter().find(|(each, _)| *each == filter).map_or("All", |(_, name)| name)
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

#[cfg(test)]
mod tests {
    use super::{Filter, keeps};
    use sm_core::MessageSummary;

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
}
