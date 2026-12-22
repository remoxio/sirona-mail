// The organization's directory: LDAP from the settings, and each account's own (Outlook's People).

use std::collections::HashMap;

use gpui_kit::*;
use sm_core::Contact;
use sm_engine::Command;

use crate::MailWindow;

#[derive(Default)]
pub struct Directory {
    // The last query asked and what each source found for it.
    pub query: String,
    pub found: HashMap<usize, Vec<Contact>>,
}

// The LDAP answer's place in `found`; accounts count from 0.
const LDAP: usize = usize::MAX;

impl MailWindow {
    // Asks every source; answers for an older query are dropped.
    pub fn ask_directory(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_string();
        if query.chars().count() < 3 || query == self.directory.query {
            return;
        }
        self.directory = Directory { query: query.clone(), found: HashMap::new() };
        for account in 0..self.accounts.len() {
            self.engine.send(account, Command::Directory(query.clone()));
        }
        let password = self.vault.get(sm_engine::DIRECTORY_SECRET);
        let task = self.engine.search_directory(self.settings.directory.clone(), password, query.clone());
        cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_else(|error| Err(error.to_string()));
            this.update(cx, |this, cx| this.directory_found(LDAP, query, found, cx)).ok();
        })
        .detach();
    }

    pub fn directory_found(
        &mut self,
        from: usize,
        query: String,
        found: Result<Vec<Contact>, String>,
        cx: &mut Context<Self>,
    ) {
        if query != self.directory.query {
            return;
        }
        match found {
            Ok(found) => {
                self.directory.found.insert(from, found);
                cx.notify();
            }
            Err(reason) => eprintln!("the directory search failed: {reason}"),
        }
    }

    // Everyone found, each address once.
    pub fn directory_people(&self) -> Vec<Contact> {
        let mut seen = std::collections::HashSet::new();
        let mut people: Vec<Contact> = self.directory.found.values().flatten().cloned().collect();
        people.retain(|person| person.emails.first().is_none_or(|email| seen.insert(email.to_lowercase())));
        people.sort_by_key(|a| a.name.to_lowercase());
        people
    }
}
