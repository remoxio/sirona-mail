// People written to, most written to first; kept beside the profile, not in the throwaway store.
use serde::{Deserialize, Serialize};

use crate::{Mailbox, Outgoing};

const KEEP: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collected {
    pub people: Vec<Person>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub address: String,
    pub times: u32,
}

impl Collected {
    pub fn wrote(&mut self, message: &Outgoing) {
        for mailbox in message.to.iter().chain(&message.cc).chain(&message.bcc) {
            let address = mailbox.address.trim().to_lowercase();
            if address.is_empty() {
                continue;
            }
            match self.people.iter_mut().find(|person| person.address == address) {
                Some(person) => {
                    person.times += 1;
                    if !mailbox.name.trim().is_empty() {
                        person.name = mailbox.name.trim().to_string();
                    }
                }
                None => self.people.push(Person { name: mailbox.name.trim().to_string(), address, times: 1 }),
            }
        }
        self.people.sort_by_key(|person| std::cmp::Reverse(person.times));
        self.people.truncate(KEEP);
    }

    pub fn mailboxes(&self) -> impl Iterator<Item = Mailbox> + '_ {
        self.people.iter().map(|person| Mailbox { name: person.name.clone(), address: person.address.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_people_by_how_often_they_were_written_to() {
        let to = |list: &[(&str, &str)]| Outgoing {
            to: list
                .iter()
                .map(|(name, address)| Mailbox { name: name.to_string(), address: address.to_string() })
                .collect(),
            ..Outgoing::default()
        };
        let mut collected = Collected::default();
        collected.wrote(&to(&[("", "Ada@X.com"), ("Bob", "bob@x.com")]));
        collected.wrote(&to(&[("Ada Weber", "ada@x.com")]));
        let names: Vec<(String, String)> =
            collected.mailboxes().map(|mailbox| (mailbox.name, mailbox.address)).collect();
        assert_eq!(names, [("Ada Weber".into(), "ada@x.com".into()), ("Bob".into(), "bob@x.com".into())]);
        assert_eq!(collected.people[0].times, 2);
    }
}
