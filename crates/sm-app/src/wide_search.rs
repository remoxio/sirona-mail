// Searching more than the open folder.
use sm_core::{Folder, FolderRole, MessageSummary};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Scope {
    #[default]
    Folder,
    Account,
    All,
}

// Each account's results with their folders.
pub type Results = std::collections::HashMap<usize, Vec<(String, MessageSummary)>>;

pub const SCOPES: [(Scope, &str); 3] =
    [(Scope::Folder, "This folder"), (Scope::Account, "All folders"), (Scope::All, "All accounts")];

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
}
