use std::cmp::Reverse;
use std::collections::HashMap;

use sm_core::MessageSummary;

pub fn key(message: &MessageSummary) -> &str {
    if message.thread.is_empty() { &message.id } else { &message.thread }
}

// Replies known only by subject join the conversation that has it.
fn by_subject(list: &mut [MessageSummary]) {
    let mut topics = HashMap::new();
    for message in list.iter().rev().filter(|message| !message.thread.starts_with("subject:")) {
        topics
            .entry(format!("subject:{}", sm_core::topic(&message.subject).to_lowercase()))
            .or_insert(key(message).to_string());
    }
    for message in list.iter_mut() {
        if let Some(thread) = topics.get(&message.thread) {
            message.thread = thread.clone();
        }
    }
}

// Conversations by their newest message, each newest first.
pub fn grouped(list: &[MessageSummary]) -> Vec<MessageSummary> {
    let mut list = list.to_vec();
    by_subject(&mut list);
    let mut newest = HashMap::new();
    for (at, message) in list.iter().enumerate() {
        let (date, first) = newest.entry(key(message)).or_insert((message.date, at));
        *date = message.date.max(*date);
        *first = (*first).min(at);
    }
    let mut order: Vec<&MessageSummary> = list.iter().collect();
    order.sort_by_key(|message| {
        let (date, first) = newest[key(message)];
        (Reverse(date), first, Reverse(message.date))
    });
    let order: Vec<MessageSummary> = order.into_iter().cloned().collect();
    order
}

// The listed messages of each conversation, newest first.
pub fn members(list: &[MessageSummary]) -> HashMap<&str, Vec<&MessageSummary>> {
    let mut members: HashMap<&str, Vec<&MessageSummary>> = HashMap::new();
    for message in list {
        members.entry(key(message)).or_default().push(message);
    }
    members
}

// Who wrote in it, newest first, each once.
pub fn senders(members: &[&MessageSummary]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for message in members {
        if !names.contains(&message.from.as_str()) {
            names.push(&message.from);
        }
    }
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_each_conversation_under_its_newest_message() {
        let message = |id: &str, thread: &str, from: &str| MessageSummary {
            date: id.parse().unwrap(),
            id: id.into(),
            thread: thread.into(),
            from: from.into(),
            ..MessageSummary::default()
        };
        let list = [
            message("5", "a", "Ada"),
            message("4", "", "Cy"),
            message("3", "b", "Bob"),
            message("2", "a", "Bob"),
            message("1", "a", "Ada"),
        ];
        let ids: Vec<String> = grouped(&list).into_iter().map(|message| message.id).collect();
        assert_eq!(ids, ["5", "2", "1", "4", "3"]);
        let mut shuffled = list.clone();
        shuffled.reverse();
        assert_eq!(grouped(&shuffled), grouped(&list));
        let members = members(&list);
        assert_eq!((members["a"].len(), members["4"].len()), (3, 1));
        assert_eq!(senders(&members["a"]), "Ada, Bob");
    }

    #[test]
    fn joins_replies_without_references_by_subject() {
        let message = |id: &str, thread: &str, subject: &str| MessageSummary {
            date: id.parse().unwrap(),
            id: id.into(),
            thread: thread.into(),
            subject: subject.into(),
            ..MessageSummary::default()
        };
        let list = [
            message("3", "subject:plans", "AW: Plans"),
            message("2", "subject:lunch", "Re: Lunch"),
            message("1", "<p@x>", "Plans"),
        ];
        let threads: Vec<String> = grouped(&list).into_iter().map(|message| message.thread).collect();
        assert_eq!(threads, ["<p@x>", "<p@x>", "subject:lunch"]);
    }
}
