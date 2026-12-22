// Rules the app runs itself, and how one reads.
use crate::{MessageSummary, Rule, t};

// The first matching rule's reads and moves; deleting goes to Trash.
pub fn planned(
    rules: &[Rule],
    messages: &[&MessageSummary],
    trash: Option<&str>,
) -> (Vec<String>, Vec<(String, Vec<String>)>) {
    let (mut read, mut moves) = (Vec::new(), Vec::<(String, Vec<String>)>::new());
    for message in messages {
        let Some(rule) = rules.iter().find(|rule| rule.matches(message)) else { continue };
        if rule.read && message.unread {
            read.push(message.id.clone());
        }
        let to = match rule.delete {
            true => trash.unwrap_or_default(),
            false => &rule.move_to,
        };
        if to.is_empty() {
            continue;
        }
        match moves.iter_mut().find(|(target, _)| target == to) {
            Some((_, ids)) => ids.push(message.id.clone()),
            None => moves.push((to.to_string(), vec![message.id.clone()])),
        }
    }
    (read, moves)
}

pub fn summary(rule: &Rule, folder_name: impl Fn(&str) -> String) -> String {
    let contains = |key: &str, text: &str| crate::l10n::tr_args(key, &[("text", &text.trim())]);
    let mut when: Vec<String> =
        [("rules.summary.from", &rule.from), ("rules.summary.to", &rule.to), ("rules.summary.subject", &rule.subject)]
            .iter()
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(key, text)| contains(key, text))
            .collect();
    if when.is_empty() {
        when.push(t!("rules.summary.every"));
    }
    let mut then = Vec::new();
    if rule.read {
        then.push(t!("rules.summary.mark_read"));
    }
    if rule.delete {
        then.push(t!("rules.summary.delete"));
    } else if !rule.move_to.is_empty() {
        then.push(t!("rules.summary.move_to", folder = folder_name(&rule.move_to)));
    }
    format!("{} → {}", when.join(", "), then.join(", "))
}

// Mail from blocked senders, and the rest for the rules.
pub fn blocked<'a>(list: &[String], messages: &[&'a MessageSummary]) -> (Vec<String>, Vec<&'a MessageSummary>) {
    let (out, kept): (Vec<&MessageSummary>, _) =
        messages.iter().partition(|message| crate::checks::listed(list, &message.from_address));
    (out.into_iter().map(|message| message.id.clone()).collect(), kept)
}

#[cfg(test)]
mod tests {
    use super::planned;
    use crate::{MessageSummary, Rule};

    #[test]
    fn the_first_matching_rule_reads_and_moves() {
        let message = |id: &str, from: &str, subject: &str| MessageSummary {
            id: id.into(),
            from: from.into(),
            from_address: format!("{}@x.com", from.to_lowercase()),
            subject: subject.into(),
            unread: true,
            ..MessageSummary::default()
        };
        let rules = [
            Rule { from: "NEWS@x.com".into(), move_to: "Feeds".into(), read: true, ..Rule::default() },
            Rule { subject: "win".into(), delete: true, ..Rule::default() },
            Rule { subject: "Weekly".into(), move_to: "Other".into(), ..Rule::default() },
        ];
        let list = [
            message("1", "News", "Weekly"),
            message("2", "Ann", "You WIN"),
            message("3", "Bob", "Lunch"),
            message("4", "News", "Today"),
        ];
        let listed: Vec<&MessageSummary> = list.iter().collect();
        let (read, moves) = planned(&rules, &listed, Some("Trash"));
        assert_eq!(read, ["1", "4"]);
        assert_eq!(
            moves,
            [("Feeds".to_string(), vec!["1".to_string(), "4".into()]), ("Trash".into(), vec!["2".into()])]
        );
        assert!(planned(&rules[1..2], &listed, None).1.is_empty());
    }

    #[test]
    fn blocked_mail_is_kept_from_the_rules() {
        let from = |id: &str, address: &str| MessageSummary {
            id: id.into(),
            from_address: address.into(),
            ..MessageSummary::default()
        };
        let (spam, ok) = (from("1", "spam@example.com"), from("2", "joespam@example.com"));
        let (out, kept) = super::blocked(&["spam@example.com".into()], &[&spam, &ok]);
        assert_eq!(out, ["1"]);
        assert_eq!(kept.iter().map(|message| message.id.as_str()).collect::<Vec<_>>(), ["2"]);
    }
}
