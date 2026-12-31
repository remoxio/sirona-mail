use std::time::Duration;

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable, WindowExt};
use gpui_kit::*;
use gpui_look::dialogs::window::question;
use sm_core::{FolderRole, MessageSummary};
use sm_engine::Command;

use crate::{MailWindow, folder_tree, list_changes, message_tabs};

const UNDO: Duration = Duration::from_secs(5);
const QUITTING: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Delete,
    Archive,
    Junk,
    Move(String),
    // Gmail's labels.
    Label(String),
    Unlabel,
}

// Gone from the list; the server hears of it once Undo's time is up.
pub struct Pending {
    number: u64,
    pub account: usize,
    folder: String,
    messages: Vec<MessageSummary>,
    // None deletes for good.
    to: Option<String>,
    pub sent: bool,
}

impl Pending {
    fn ids(&self) -> Vec<String> {
        self.messages.iter().map(|message| message.id.clone()).collect()
    }

    pub fn command(&self) -> Command {
        match &self.to {
            Some(to) => Command::Move(self.folder.clone(), self.ids(), to.clone()),
            None => Command::Delete(self.folder.clone(), self.ids()),
        }
    }
}

// The ids from `anchor` to `id` in the list, either way round.
pub fn range(list: &[MessageSummary], anchor: &str, id: &str) -> Option<Vec<String>> {
    let at = |id: &str| list.iter().position(|message| message.id == id);
    let (from, to) = (at(anchor)?, at(id)?);
    Some(list[from.min(to)..=from.max(to)].iter().map(|message| message.id.clone()).collect())
}

impl MailWindow {
    // What an action works on: the tab shown, else the list's selection.
    pub fn targets(&self) -> Option<(String, Vec<String>)> {
        if let Some(tab) = self.tab.checked_sub(1).and_then(|at| self.tabs.get(at)) {
            return Some((tab.folder.clone(), vec![tab.id.clone()]));
        }
        let folder = self.current()?.id.clone();
        let ids = match self.selection.is_empty() {
            true => self.message.clone().into_iter().collect(),
            false => self.selection.clone(),
        };
        (!ids.is_empty()).then_some((folder, ids))
    }

    pub fn known(&self, folder: &str, id: &str) -> Option<MessageSummary> {
        let account = self.selected.0;
        let found = self.found.as_ref().and_then(|found| found.list(account, folder));
        let lists = self.messages.get(&(account, folder.to_string())).into_iter().chain(found);
        let listed = lists.flatten().find(|message| message.id == id).cloned();
        listed.or_else(|| {
            let tab = self.tabs.iter().find(|tab| tab.folder == folder && tab.id == id);
            tab.map(message_tabs::summary)
        })
    }

    pub fn all_flagged(&self) -> bool {
        self.targets().is_some_and(|(folder, ids)| {
            ids.iter().all(|id| self.known(&folder, id).is_some_and(|message| message.flagged))
        })
    }

    fn with_role(&self, role: FolderRole) -> Option<&sm_core::Folder> {
        folder_tree::with_role(&self.accounts[self.selected.0].folders, role)
    }

    pub fn role_of(&self, folder: &str) -> Option<FolderRole> {
        let path = folder_tree::path(&self.accounts[self.selected.0].folders, folder)?;
        folder_tree::folder(&self.accounts, &(self.selected.0, path))?.role
    }

    pub fn folder_name(&self, folder: &str) -> String {
        let account = self.selected.0;
        let path = folder_tree::path(&self.accounts[account].folders, folder);
        let found = path.and_then(|path| folder_tree::folder(&self.accounts, &(account, path)));
        found.map_or_else(|| sm_core::t!("mail.folder.unknown"), |found| found.name.clone())
    }

    // Gmail: All Mail and labels, no Archive folder.
    pub fn labels(&self) -> bool {
        self.accounts.get(self.selected.0).is_some_and(|account| sm_core::labels(&account.folders))
    }

    pub fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((folder, ids)) = self.targets() {
            self.act_on(act, folder, ids, window, cx);
        }
    }

    pub fn act_on(&mut self, act: Act, folder: String, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let role = self.role_of(&folder);
        let found = |role: FolderRole| self.with_role(role).map(|found| found.id.clone());
        // Gmail archives by taking the Inbox label away; outside the Inbox the mail stays.
        let label = match &act {
            Act::Label(label) => Some((label.clone(), true)),
            Act::Archive if self.labels() && role != Some(FolderRole::Inbox) => {
                found(FolderRole::Inbox).zip(Some(false))
            }
            _ => None,
        };
        if let Some((label, add)) = label {
            let note = match add {
                true => sm_core::t!("mail.done.labelled", label = self.folder_name(&label)),
                false => sm_core::t!("mail.done.archived"),
            };
            self.engine.send(self.selected.0, Command::Label(folder, ids, label, add));
            return window.push_notification(Notification::info(note), cx);
        }
        let unlabel = act == Act::Unlabel;
        let (to, missing) = match act {
            Act::Delete if role == Some(FolderRole::Trash) => (None, String::new()),
            Act::Delete => (found(FolderRole::Trash), sm_core::t!("mail.missing.trash")),
            // Gmail archives into All Mail.
            Act::Archive => {
                (found(FolderRole::Archive).or_else(|| found(FolderRole::All)), sm_core::t!("mail.missing.archive"))
            }
            Act::Junk if role == Some(FolderRole::Junk) => {
                (found(FolderRole::Inbox), sm_core::t!("mail.missing.inbox"))
            }
            Act::Junk => (found(FolderRole::Junk), sm_core::t!("mail.missing.junk")),
            Act::Move(to) => (Some(to), String::new()),
            // Out of All Mail goes no label, out of this folder its own.
            Act::Unlabel => (found(FolderRole::All), sm_core::t!("mail.missing.all_mail")),
            Act::Label(_) => return,
        };
        if to.is_none() && !missing.is_empty() {
            return window.push_notification(Notification::warning(missing), cx);
        }
        if to.as_ref() == Some(&folder) {
            return;
        }
        let messages: Vec<MessageSummary> = ids.iter().filter_map(|id| self.known(&folder, id)).collect();
        if messages.is_empty() {
            return;
        }
        let note = match to.as_deref().map(|to| self.role_of(to)) {
            _ if unlabel => sm_core::t!("mail.done.unlabelled", label = self.folder_name(&folder)),
            None => sm_core::t!("mail.done.deleted"),
            Some(Some(FolderRole::Trash)) => sm_core::t!("mail.done.to_trash"),
            Some(Some(FolderRole::Archive | FolderRole::All)) => sm_core::t!("mail.done.archived"),
            Some(Some(FolderRole::Junk)) => sm_core::t!("mail.done.to_junk"),
            Some(_) => sm_core::t!("mail.done.moved", folder = self.folder_name(to.as_deref().unwrap_or_default())),
        };
        if to.is_some() {
            return self.take_away(folder, messages, to, note, window, cx);
        }
        let title = sm_core::t!("mail.delete_for_good.title", count = messages.len());
        let mail = cx.weak_entity();
        question(
            title,
            sm_core::t!("mail.delete_for_good.text"),
            sm_core::t!("mail.delete_for_good.button"),
            true,
            window,
            cx,
            move |window, cx| {
                let (folder, messages, note) = (folder.clone(), messages.clone(), note.clone());
                let _ = mail.update(cx, |this, cx| this.take_away(folder, messages, None, note, window, cx));
            },
        );
    }

    pub fn take_away(
        &mut self,
        folder: String,
        messages: Vec<MessageSummary>,
        to: Option<String>,
        note: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.selected.0;
        let ids: Vec<String> = messages.iter().map(|message| message.id.clone()).collect();
        let open = self.current().is_some_and(|open| open.id == folder);
        // The list's next message takes the place of one that goes.
        let next =
            self.listed().filter(|_| open && self.message.as_ref().is_some_and(|id| ids.contains(id))).map(|list| {
                let at = list.iter().position(|message| self.message.as_ref() == Some(&message.id)).unwrap_or_default();
                let stays = |message: &&MessageSummary| !ids.contains(&message.id);
                let after = list[at..].iter().find(stays).or_else(|| list[..at].iter().rev().find(stays));
                after.map(|message| message.id.clone())
            });
        self.shift(account, &folder, &ids, &[], cx);
        self.selection.retain(|id| !ids.contains(id));
        let gone: Vec<usize> = (1..=self.tabs.len())
            .filter(|at| self.tabs[at - 1].folder == folder && ids.contains(&self.tabs[at - 1].id))
            .collect();
        for at in gone.into_iter().rev() {
            self.close_tab(at, cx);
        }
        if let Some(next) = next {
            self.message = None;
            match next {
                Some(next) => self.open(next, cx),
                None => self.marking = None,
            }
        }
        self.count_unread(account, &folder, &messages, false);
        self.pended += 1;
        let number = self.pended;
        let undoable = to.is_some();
        self.pending.push(Pending { number, account, folder, messages, to, sent: false });
        if !undoable {
            return self.commit(number);
        }
        let mail = cx.weak_entity();
        let toast = Notification::info(note).id1::<Pending>(number).action(move |_, _, _| {
            let mail = mail.clone();
            crate::ribbon::sized("undo").ghost().small().label(sm_core::t!("mail.undo")).on_click(
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.undo(number, cx));
                    window.remove_notification1::<Pending>(number, cx);
                },
            )
        });
        window.push_notification(toast, cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UNDO).await;
            let _ = this.update_in(cx, |this, window, cx| {
                window.remove_notification1::<Pending>(number, cx);
                this.commit(number);
            });
        })
        .detach();
        cx.notify();
    }

    // Out of `folder`'s lists, or back into them, animated in the open one.
    fn shift(&mut self, account: usize, folder: &str, gone: &[String], back: &[MessageSummary], cx: &App) {
        let key = (account, folder.to_string());
        let changed = |list: &[MessageSummary]| {
            let returning = back.iter().filter(|message| list.iter().all(|kept| kept.id != message.id));
            let staying = list.iter().filter(|message| !gone.contains(&message.id));
            let mut list: Vec<MessageSummary> = staying.chain(returning).cloned().collect();
            list.sort_by_key(|message| std::cmp::Reverse(message.date));
            list
        };
        if let Some(list) = self.messages.get(&key) {
            let after = changed(list);
            let open = account == self.selected.0 && self.current().is_some_and(|open| open.id == folder);
            if open && self.query[0].is_empty() && !cx.reduce_motion() {
                let heights = self.heights.borrow();
                self.changes = list_changes::Changes::between(key.clone(), list, &after, &heights);
            }
            self.messages.insert(key.clone(), after);
        }
        if let Some(list) = self.found.as_mut().and_then(|found| found.list_mut(account, folder)) {
            *list = changed(list);
        }
    }

    fn count_unread(&mut self, account: usize, folder: &str, messages: &[MessageSummary], back: bool) {
        let unread = messages.iter().filter(|message| message.unread).count() as u32;
        let path = folder_tree::path(&self.accounts[account].folders, folder);
        if let Some(found) = path.and_then(|path| folder_tree::folder_mut(&mut self.accounts, &(account, path))) {
            found.unread = if back { found.unread + unread } else { found.unread.saturating_sub(unread) };
        }
    }

    fn commit(&mut self, number: u64) {
        let Some(pending) = self.pending.iter_mut().find(|pending| pending.number == number && !pending.sent) else {
            return;
        };
        pending.sent = true;
        self.engine.send(pending.account, pending.command());
    }

    fn undo(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(at) = self.pending.iter().position(|pending| pending.number == number && !pending.sent) else {
            return;
        };
        let pending = self.pending.remove(at);
        self.shift(pending.account, &pending.folder, &[], &pending.messages, cx);
        self.count_unread(pending.account, &pending.folder, &pending.messages, true);
        cx.notify();
    }

    pub fn moved(
        &mut self,
        account: usize,
        folder: String,
        ids: Vec<String>,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.pending.iter().position(|pending| {
            pending.sent && pending.account == account && pending.folder == folder && pending.ids() == ids
        });
        let pending = at.map(|at| self.pending.remove(at));
        match result {
            Ok(()) => {
                self.engine.send(account, Command::Refresh);
                if let Some(to) = pending.and_then(|pending| pending.to)
                    && self.messages.contains_key(&(account, to.clone()))
                {
                    self.engine.send(account, Command::Messages(to));
                }
            }
            Err(reason) => {
                if let Some(pending) = pending {
                    self.shift(account, &folder, &[], &pending.messages, cx);
                    self.count_unread(account, &folder, &pending.messages, true);
                }
                window.push_notification(Notification::error(sm_core::t!("mail.move_failed", reason = reason)), cx);
            }
        }
        if self.quitting && self.pending.is_empty() {
            self.save_session(cx);
            window.remove_window();
        }
    }

    // Opening where mail went sends it there at once, so its list brings it.
    pub fn send_waiting(&mut self, key: &folder_tree::FolderKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = folder_tree::folder(&self.accounts, key).map(|folder| folder.id.clone()) else { return };
        let going =
            |pending: &&Pending| pending.account == key.0 && !pending.sent && pending.to == Some(folder.clone());
        let waiting: Vec<u64> = self.pending.iter().filter(going).map(|pending| pending.number).collect();
        for number in waiting {
            window.remove_notification1::<Pending>(number, cx);
            self.commit(number);
        }
    }

    // Lists from the server still hold what waits for Undo or the server.
    pub fn without_pending(&self, account: usize, folder: &str, messages: Vec<MessageSummary>) -> Vec<MessageSummary> {
        let waiting = |id: &String| {
            self.pending.iter().any(|pending| {
                pending.account == account
                    && pending.folder == folder
                    && pending.messages.iter().any(|gone| gone.id == *id)
            })
        };
        messages.into_iter().filter(|message| !waiting(&message.id)).collect()
    }

    // Moves still waiting reach the server before the window goes.
    pub fn may_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let held = self.outbox.mail.iter().any(|kept| !kept.later);
        if (self.pending.is_empty() && !held) || self.quitting {
            self.save_session(cx);
            return true;
        }
        self.quitting = true;
        self.send_held(window, cx);
        let waiting: Vec<u64> = self.pending.iter().map(|pending| pending.number).collect();
        for number in waiting {
            self.commit(number);
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(QUITTING).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.save_session(cx);
                window.remove_window();
            });
        })
        .detach();
        false
    }

    pub fn flag(&mut self, cx: &mut Context<Self>) {
        if let Some((folder, ids)) = self.targets() {
            self.flag_on(folder, ids, cx);
        }
    }

    // Flags all unless all are flagged already.
    pub fn flag_on(&mut self, folder: String, ids: Vec<String>, cx: &mut Context<Self>) {
        let flagged = !ids.iter().all(|id| self.known(&folder, id).is_some_and(|message| message.flagged));
        let account = self.selected.0;
        let found = self.found.as_mut().and_then(|found| found.list_mut(account, &folder));
        let lists = self.messages.get_mut(&(account, folder.clone())).into_iter().chain(found);
        for message in lists.flatten().filter(|message| ids.contains(&message.id)) {
            message.flagged = flagged;
        }
        self.engine.send(account, Command::Flag(folder, ids, flagged));
        cx.notify();
    }

    // The account's and those already on this folder's mail; Gmail has labels instead.
    pub fn known_categories(&self) -> Vec<String> {
        if self.labels() {
            return Vec::new();
        }
        let mut names: Vec<String> =
            self.categories_of(self.selected.0).0.into_iter().map(|category| category.name).collect();
        // A server's list may still be empty.
        if names.is_empty() {
            names.extend(sm_core::TAGS.map(str::to_string));
        }
        for message in self.unfiltered().into_iter().flatten() {
            names.extend(message.categories.iter().filter(|name| !names.contains(name)).cloned().collect::<Vec<_>>());
        }
        names
    }

    pub fn categorize(&mut self, folder: String, ids: Vec<String>, name: String, cx: &mut Context<Self>) {
        let add =
            !ids.iter().all(|id| self.known(&folder, id).is_some_and(|message| message.categories.contains(&name)));
        let account = self.selected.0;
        let found = self.found.as_mut().and_then(|found| found.list_mut(account, &folder));
        let lists = self.messages.get_mut(&(account, folder.clone())).into_iter().chain(found);
        for message in lists.flatten().filter(|message| ids.contains(&message.id)) {
            message.categories.retain(|kept| *kept != name);
            if add {
                message.categories.push(name.clone());
            }
        }
        self.engine.send(account, Command::Categorize(folder, ids, name, add));
        cx.notify();
    }

    pub fn click_row(&mut self, id: String, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.list_focus, cx);
        match () {
            _ if modifiers.secondary(cx) => {
                if self.selection.is_empty() {
                    self.selection.extend(self.message.clone());
                }
                match self.selection.iter().position(|picked| *picked == id) {
                    Some(at) => drop(self.selection.remove(at)),
                    None => self.selection.push(id.clone()),
                }
                self.anchor = Some(id);
                self.show_selection(cx);
            }
            _ if modifiers.shift => {
                let anchor = self.anchor.clone().or_else(|| self.message.clone()).unwrap_or_else(|| id.clone());
                match self.listed().and_then(|list| range(&list, &anchor, &id)) {
                    Some(picked) => {
                        self.selection = picked;
                        self.show_selection(cx);
                    }
                    None => self.open(id, cx),
                }
            }
            _ => {
                self.open(id, cx);
                self.reading_open = self.settings.reading_pane == sm_engine::ReadingPane::Off;
            }
        }
    }

    // Up or down the list; with Shift the selection grows from the anchor.
    pub fn step(&mut self, by: isize, grow: bool, cx: &mut Context<Self>) {
        let Some(list) = self.listed().filter(|list| !list.is_empty()) else { return };
        let at = |id: &String| list.iter().position(|message| message.id == *id);
        let picked =
            if self.selection.is_empty() { self.message.iter().collect() } else { Vec::from_iter(&self.selection) };
        let picked: Vec<usize> = picked.into_iter().filter_map(at).collect();
        let anchor = self.anchor.as_ref().and_then(at);
        // The end away from the anchor moves.
        let next = match (picked.iter().min(), picked.iter().max()) {
            (Some(&low), Some(&high)) => {
                let end = if anchor == Some(low) { high } else { low };
                end.saturating_add_signed(by).min(list.len() - 1)
            }
            _ => 0,
        };
        let (id, anchor) = (list[next].id.clone(), anchor.map(|anchor| list[anchor].id.clone()));
        self.scroll_to.set(Some(format!("row-{id}")));
        match anchor.filter(|_| grow).and_then(|anchor| Some((range(&self.listed()?, &anchor, &id)?, anchor))) {
            Some((picked, anchor)) => {
                (self.selection, self.anchor) = (picked, Some(anchor));
                self.show_selection(cx);
            }
            None => self.open(id, cx),
        }
    }

    pub fn pick_all(&mut self, cx: &mut Context<Self>) {
        let Some(list) = self.listed() else { return };
        self.selection = list.iter().map(|message| message.id.clone()).collect();
        self.show_selection(cx);
    }

    // One picked shows it; several show their count in the first tab.
    fn show_selection(&mut self, cx: &mut Context<Self>) {
        if self.tab != 0 {
            self.keep_reading();
            self.tab = 0;
        }
        match self.selection.clone().as_slice() {
            [one] => {
                let anchor = self.anchor.clone();
                self.open(one.clone(), cx);
                self.anchor = anchor;
            }
            [] => {
                (self.message, self.marking) = (None, None);
                cx.notify();
            }
            _ => {
                self.marking = None;
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use sm_core::MessageSummary;

    use super::range;

    #[test]
    fn picks_a_range_either_way_round() {
        let message = |id: &str| MessageSummary {
            id: id.into(),
            from: String::new(),
            subject: String::new(),
            date: 0,
            preview: String::new(),
            unread: false,
            flagged: false,
            ..MessageSummary::default()
        };
        let list: Vec<MessageSummary> = ["a", "b", "c", "d"].map(message).into();
        assert_eq!(range(&list, "b", "d").unwrap(), ["b", "c", "d"]);
        assert_eq!(range(&list, "d", "b").unwrap(), ["b", "c", "d"]);
        assert_eq!(range(&list, "c", "c").unwrap(), ["c"]);
        assert_eq!(range(&list, "x", "c"), None);
    }
}
