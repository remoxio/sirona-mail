// Searching the open folder or the whole account.
use std::collections::HashMap;

use crate::{Error, Folder, FolderRole, MailBackend, MessageSummary, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Scope {
    #[default]
    Folder,
    Account,
}

pub const SCOPES: [Scope; 2] = [Scope::Folder, Scope::Account];

// What each folder answered.
pub type Found = Vec<(String, Vec<MessageSummary>)>;
// Takes answers as they come; false once nobody waits for more.
pub type Finds<'a> = dyn FnMut(Found) -> bool + Send + 'a;

// The search on screen.
#[derive(Debug, Default, PartialEq)]
pub struct Search {
    pub account: usize,
    pub query: String,
    pub folders: Vec<String>,
    by: HashMap<String, Vec<MessageSummary>>,
    // The rows are still the last query's.
    old: bool,
    pub done: bool,
}

impl Search {
    // Rows of the same place stay until the first answer, so the list does not blink while typing.
    pub fn next(last: Option<Self>, account: usize, folders: Vec<String>, query: String) -> Self {
        let last = last.filter(|last| last.account == account && last.folders == folders);
        let by = last.map(|last| last.by).unwrap_or_default();
        Self { account, query, folders, old: !by.is_empty(), by, done: false }
    }

    pub fn is(&self, account: usize, folders: &[String], query: &str) -> bool {
        self.account == account && self.query == query && self.folders == folders
    }

    // Each folder's newer answer takes the place of its last.
    pub fn found(&mut self, account: usize, query: &str, found: Found) {
        if self.account != account || self.query != query {
            return;
        }
        if std::mem::take(&mut self.old) {
            self.by.clear();
        }
        self.by.extend(found);
    }

    pub fn finished(&mut self, account: usize, folders: &[String], query: &str) {
        if self.is(account, folders, query) {
            self.found(account, query, Vec::new());
            for folder in folders {
                self.by.entry(folder.clone()).or_default();
            }
            self.done = true;
        }
    }

    // None until the folder answered.
    pub fn list(&self, account: usize, folder: &str) -> Option<&Vec<MessageSummary>> {
        self.by.get(folder).filter(|_| self.account == account)
    }

    pub fn list_mut(&mut self, account: usize, folder: &str) -> Option<&mut Vec<MessageSummary>> {
        self.by.get_mut(folder).filter(|_| self.account == account)
    }

    // All folders' mail, newest first.
    pub fn rows(&self) -> Vec<(&str, &MessageSummary)> {
        let mut rows: Vec<_> =
            self.by.iter().flat_map(|(folder, list)| list.iter().map(move |mail| (folder.as_str(), mail))).collect();
        rows.sort_by(|(a, one), (b, other)| (other.date, a, &one.id).cmp(&(one.date, b, &other.id)));
        rows
    }
}

// Folder after folder; one that fails is left out, unless all do.
pub async fn search_each<B: MailBackend + ?Sized>(
    backend: &mut B,
    folders: &[String],
    query: &str,
    limit: u32,
    found: &mut Finds<'_>,
) -> Result<()> {
    let (mut any, mut failed) = (false, None);
    for folder in folders {
        match backend.search(folder, query, limit).await {
            Ok(list) => {
                any = true;
                if !found(vec![(folder.clone(), list)]) {
                    return Ok(());
                }
            }
            Err(error @ (Error::Auth(_) | Error::Offline(_))) => return Err(error),
            Err(error) => failed = Some(error),
        }
    }
    match failed {
        Some(error) if !any => Err(error),
        _ => Ok(()),
    }
}

// Gmail's All Mail holds every label; elsewhere all but Junk and Trash.
pub fn folders(tree: &[Folder]) -> Vec<String> {
    fn walk(tree: &[Folder], into: &mut Vec<String>) {
        for folder in tree {
            if !matches!(folder.role, Some(FolderRole::Junk | FolderRole::Trash)) {
                into.push(folder.id.clone());
            }
            walk(&folder.children, into);
        }
    }
    if let Some(all) = crate::folder_tree::with_role(tree, FolderRole::All) {
        return vec![all.id.clone()];
    }
    let mut ids = Vec::new();
    walk(tree, &mut ids);
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, role: Option<FolderRole>, children: Vec<Folder>) -> Folder {
        Folder { id: id.into(), name: id.into(), role, unread: 0, total: 0, children }
    }

    #[test]
    fn searches_all_mail_or_every_folder_but_junk_and_trash() {
        let tree = vec![
            folder("INBOX", Some(FolderRole::Inbox), vec![folder("INBOX/Work", None, Vec::new())]),
            folder("Junk", Some(FolderRole::Junk), Vec::new()),
            folder("Trash", Some(FolderRole::Trash), Vec::new()),
        ];
        assert_eq!(folders(&tree), ["INBOX", "INBOX/Work"]);
        let gmail = vec![
            folder("INBOX", Some(FolderRole::Inbox), Vec::new()),
            folder("[Gmail]/All Mail", Some(FolderRole::All), Vec::new()),
        ];
        assert_eq!(folders(&gmail), ["[Gmail]/All Mail"]);
    }

    #[test]
    fn shows_answers_as_they_come_and_drops_outdated_ones() {
        let mail = |id: &str, date| MessageSummary { id: id.into(), date, ..MessageSummary::default() };
        let ids = |search: &Search| search.rows().iter().map(|(_, mail)| mail.id.clone()).collect::<Vec<_>>();
        let places = vec!["A".to_string(), "B".to_string()];
        let mut search = Search::next(None, 0, places.clone(), "in".into());
        search.found(0, "in", vec![("A".into(), vec![mail("1", 1)]), ("B".into(), vec![mail("2", 2)])]);
        search.found(0, "in", vec![("A".into(), vec![mail("3", 3)])]);
        assert_eq!(ids(&search), ["3", "2"]);
        let mut search = Search::next(Some(search), 0, places.clone(), "inv".into());
        search.found(0, "in", vec![("A".into(), vec![mail("9", 9)])]);
        search.finished(0, &places, "in");
        assert_eq!((ids(&search), search.done), (vec!["3".to_string(), "2".into()], false));
        search.found(0, "inv", vec![("B".into(), vec![mail("2", 2)])]);
        assert_eq!((ids(&search), search.list(0, "A")), (vec!["2".to_string()], None));
        search.finished(0, &places, "inv");
        assert_eq!((search.list(0, "A"), search.done), (Some(&Vec::new()), true));
        assert!(ids(&Search::next(Some(search), 1, places, "inv".into())).is_empty());
    }
}
