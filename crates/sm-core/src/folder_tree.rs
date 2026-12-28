use std::collections::HashSet;

use crate::{Account, Folder, FolderRole};

pub type FolderKey = (usize, Vec<usize>);

pub struct Row<'a> {
    pub key: FolderKey,
    pub folder: &'a Folder,
    pub depth: usize,
    pub expanded: Option<bool>,
}

pub fn rows<'a>(account: usize, folders: &'a [Folder], collapsed: &HashSet<FolderKey>) -> Vec<Row<'a>> {
    let mut rows = Vec::new();
    push_folders(&mut rows, folders, &(account, Vec::new()), collapsed);
    rows
}

fn push_folders<'a>(
    rows: &mut Vec<Row<'a>>,
    folders: &'a [Folder],
    parent: &FolderKey,
    collapsed: &HashSet<FolderKey>,
) {
    for (index, folder) in folders.iter().enumerate() {
        let mut key = parent.clone();
        key.1.push(index);
        let open = !collapsed.contains(&key);
        let depth = key.1.len() - 1;
        rows.push(Row { key: key.clone(), folder, depth, expanded: (!folder.children.is_empty()).then_some(open) });
        if open {
            push_folders(rows, &folder.children, &key, collapsed);
        }
    }
}

// Opened on its own as a shared mailbox: the folder at one of `places`, what is inside it, and a folder
// holding nothing else (IMAP's "shared" or "Other Users").
pub fn shown_apart(folder: &Folder, places: &[String]) -> bool {
    let under = |place: &String| {
        folder.id.strip_prefix(place.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '.']))
    };
    let holder = |place: &String| place.starts_with(&folder.id) && place.len() > folder.id.len();
    places.iter().any(under)
        || (places.iter().any(holder)
            && !folder.children.is_empty()
            && folder.children.iter().all(|child| shown_apart(child, places)))
}

pub fn path(folders: &[Folder], id: &str) -> Option<Vec<usize>> {
    folders.iter().enumerate().find_map(|(index, folder)| {
        if folder.id == id {
            return Some(vec![index]);
        }
        let mut path = path(&folder.children, id)?;
        path.insert(0, index);
        Some(path)
    })
}

pub fn folder_mut<'a>(accounts: &'a mut [Account], key: &FolderKey) -> Option<&'a mut Folder> {
    let (first, rest) = key.1.split_first()?;
    let mut folder = accounts.get_mut(key.0)?.folders.get_mut(*first)?;
    for &index in rest {
        folder = folder.children.get_mut(index)?;
    }
    Some(folder)
}

pub fn folder<'a>(accounts: &'a [Account], key: &FolderKey) -> Option<&'a Folder> {
    let mut folders = &accounts.get(key.0)?.folders;
    let mut found = None;
    for &index in &key.1 {
        let folder = folders.get(index)?;
        folders = &folder.children;
        found = Some(folder);
    }
    found
}

pub fn inbox(account: &Account) -> usize {
    account.folders.iter().position(|folder| folder.role == Some(FolderRole::Inbox)).unwrap_or(0)
}

pub fn inbox_unread(account: &Account) -> u32 {
    account.folders.get(inbox(account)).map_or(0, |folder| folder.unread)
}

pub fn with_role(folders: &[Folder], role: FolderRole) -> Option<&Folder> {
    folders.iter().find_map(|folder| match folder.role == Some(role) {
        true => Some(folder),
        false => with_role(&folder.children, role),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, children: Vec<Folder>) -> Folder {
        Folder { id: name.into(), name: name.into(), role: None, unread: 0, total: 0, children }
    }

    fn accounts() -> Vec<Account> {
        let tree =
            vec![folder("Inbox", vec![folder("Projects", vec![folder("2026", vec![])])]), folder("Sent", vec![])];
        let account = |name: &str| Account {
            name: name.into(),
            address: format!("{name}@example.com"),
            color: 0,
            icon: "mail".into(),
            folders: tree.clone(),
        };
        vec![account("a"), account("b")]
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|row| format!("{}{}", " ".repeat(row.depth), row.folder.name)).collect()
    }

    #[test]
    fn a_shared_mailbox_leaves_its_owners_folders() {
        let shared = folder("shared", vec![folder("shared/anna", vec![folder("shared/anna/Sent", vec![])])]);
        let places = ["shared/anna".to_string()];
        assert!(shown_apart(&shared, &places) && shown_apart(&shared.children[0], &places));
        assert!(!shown_apart(&folder("shared/annabel", vec![]), &places));
        let mixed = folder("shared", vec![folder("shared/anna", vec![]), folder("shared/bob", vec![])]);
        assert!(!shown_apart(&mixed, &places));
        assert!(!shown_apart(&folder("Inbox", vec![]), &[]));
    }

    #[test]
    fn collapsing_hides_descendants_only() {
        let accounts = accounts();
        let collapsed = HashSet::from([(1, vec![0, 0])]);
        assert_eq!(names(&rows(1, &accounts[1].folders, &collapsed)), ["Inbox", " Projects", "Sent"]);
        assert_eq!(names(&rows(0, &accounts[0].folders, &collapsed)), ["Inbox", " Projects", "  2026", "Sent"]);
        assert_eq!(rows(1, &accounts[1].folders, &collapsed)[1].key, (1, vec![0, 0]));
    }

    #[test]
    fn finds_nested_folder() {
        let accounts = accounts();
        assert_eq!(super::folder(&accounts, &(1, vec![0, 0, 0])).map(|f| f.name.as_str()), Some("2026"));
        assert!(super::folder(&accounts, &(0, vec![])).is_none());
        assert!(super::folder(&accounts, &(2, vec![0])).is_none());
        assert_eq!(path(&accounts[1].folders, "2026"), Some(vec![0, 0, 0]));
        assert_eq!(path(&accounts[1].folders, "missing"), None);
    }
}
