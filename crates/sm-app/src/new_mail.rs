// New mail in an Inbox becomes a system notification; clicking it opens the message.
use gpui_kit::*;
use sm_core::{FolderRole, MessageSummary};

use crate::{MailWindow, View, folder_tree};

// More at once are told as one.
const MOST_SHOWN: usize = 3;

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
                tag: format!("mail:{account}:").into(),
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
                tag: format!("mail:{account}:{}", message.id).into(),
                title: message.from.clone().into(),
                body: format!("{subject}\n{}", message.preview).into(),
                actions: Vec::new(),
            });
        }
    }

    // From a click on the notification.
    pub fn open_new(&mut self, account: usize, id: &str, cx: &mut Context<Self>) {
        if account >= self.accounts.len() {
            return;
        }
        self.switch(account, cx);
        self.show(View::Mail, cx);
        self.select((account, vec![folder_tree::inbox(&self.accounts[account])]), cx);
        if !id.is_empty() {
            self.open(id.to_string(), cx);
        }
        cx.notify();
    }
}
