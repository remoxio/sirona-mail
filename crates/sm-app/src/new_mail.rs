// New mail in an Inbox becomes a system notification; clicking it opens the message.
use gpui_kit::*;
use sm_core::{FolderRole, MessageSummary};

use crate::{MailWindow, View, folder_tree};

// More at once are told as one.
const MOST_SHOWN: usize = 3;

// Folder ids and message ids may hold ':', never this.
const APART: char = '\u{1f}';

// What a click on the notification opens: the account's folder, and the message when one.
fn tag(account: usize, folder: &str, id: &str) -> String {
    format!("mail:{account}:{folder}{APART}{id}")
}

// The folder and message from what follows the account in a tag; an old tag's is the Inbox's message.
fn folder_and_id(rest: &str) -> (Option<&str>, &str) {
    match rest.split_once(APART) {
        Some((folder, id)) => (Some(folder), id),
        None => (None, rest),
    }
}

impl MailWindow {
    // The first list of a folder only tells what was there.
    pub fn announce(&mut self, account: usize, folder: &str, new: &[MessageSummary], window: &Window, cx: &mut App) {
        let inbox = self.accounts[account].folders.iter().find(|f| f.role == Some(FolderRole::Inbox));
        if inbox.is_none_or(|inbox| inbox.id != folder) {
            return;
        }
        let Some(old) = self.messages.get(&(account, folder.to_string())) else { return };
        let watched = account == self.selected.0 && self.current().is_some_and(|open| open.id == folder);
        if watched && window.is_window_active() {
            return;
        }
        let fresh = crate::list_filter::fresh(old, new);
        let name = self.accounts[account].name.clone();
        for message in &fresh {
            eprintln!("new mail: account {account}, {folder} {} of {}", message.id, message.date);
        }
        if fresh.len() > MOST_SHOWN {
            cx.show_system_notification(SystemNotification {
                tag: tag(account, folder, "").into(),
                title: sm_core::t!("mail.new.count", count = fresh.len()).into(),
                body: name.into(),
                actions: Vec::new(),
            });
            return;
        }
        for message in fresh {
            let subject =
                if message.subject.is_empty() { sm_core::t!("mail.no_subject") } else { message.subject.clone() };
            cx.show_system_notification(SystemNotification {
                tag: tag(account, folder, &message.id).into(),
                title: message.from.clone().into(),
                body: format!("{subject}\n{}", message.preview).into(),
                actions: Vec::new(),
            });
        }
    }

    // From a click on the notification: the account as the switcher picks it, its folder, the message in the list and reader.
    pub fn open_new(&mut self, account: usize, rest: &str, cx: &mut Context<Self>) {
        let Some(found) = self.accounts.get(account) else { return };
        let (folder, id) = folder_and_id(rest);
        let path = folder
            .and_then(|folder| folder_tree::path(&found.folders, folder))
            .unwrap_or_else(|| vec![folder_tree::inbox(found)]);
        self.switch(account, cx);
        self.show(View::Mail, cx);
        self.select((account, path), cx);
        if !id.is_empty() {
            self.open(id.to_string(), cx);
            self.scroll_to.set(Some(format!("row-{id}")));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{folder_and_id, tag};

    #[test]
    fn a_tag_names_the_folder_and_message() {
        let made = tag(2, "INBOX", "4:17");
        let rest = made.strip_prefix("mail:2:").unwrap();
        assert_eq!(folder_and_id(rest), (Some("INBOX"), "4:17"));
        assert_eq!(folder_and_id("4:17"), (None, "4:17"));
    }
}
