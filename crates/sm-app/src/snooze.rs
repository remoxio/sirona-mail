// Snooze: mail waits in a "Snoozed" folder on the server; this app moves it back on time.
use chrono::{DateTime, Local, TimeZone};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::snooze::{self, FOLDER, Snoozed};
use sm_core::t;
use sm_core::{FolderChange, MessageSummary};
use sm_engine::Command;

use crate::MailWindow;

// Waiting for the folder to be made: account, from, ids, until.
pub type Waiting = (usize, String, Vec<String>, i64);

pub const SNOOZED: &str = "snoozed.toml";

pub fn shown(at: DateTime<Local>) -> String {
    sm_core::dates::at(at.naive_local(), &t!("snooze.when"))
}

impl MailWindow {
    fn snoozed_folder(&self, account: usize) -> Option<String> {
        let folders = &self.accounts.get(account)?.folders;
        folders.iter().find(|folder| folder.role.is_none() && folder.name == FOLDER).map(|folder| folder.id.clone())
    }

    pub fn snooze(&mut self, until: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((folder, ids)) = self.targets() else { return };
        let account = self.selected.0;
        if self.snoozed_folder(account).is_none() {
            self.engine
                .send(account, Command::ChangeFolder(FolderChange::Create { parent: None, name: FOLDER.into() }));
            self.snoozing = Some((account, folder, ids, until));
            return;
        }
        self.snooze_now(account, folder, ids, until, window, cx);
    }

    // Once the account's folders are read: the snooze that waited for its folder.
    pub fn snooze_waiting(&mut self, account: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, folder, ids, until)) = self.snoozing.take_if(|waiting| waiting.0 == account) {
            match self.snoozed_folder(account) {
                Some(_) => self.snooze_now(account, folder, ids, until, window, cx),
                None => window.push_notification(Notification::error(t!("snooze.folder_failed", folder = FOLDER)), cx),
            }
        }
    }

    fn snooze_now(
        &mut self,
        account: usize,
        folder: String,
        ids: Vec<String>,
        until: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(to) = self.snoozed_folder(account) else { return };
        let messages: Vec<MessageSummary> = ids.iter().filter_map(|id| self.known(&folder, id)).collect();
        if messages.is_empty() || account != self.selected.0 {
            return;
        }
        // Snoozed again from its folder: only the time changes.
        let back_to = self.snoozes.get(&self.address(account)).and_then(|list| {
            let keys: Vec<String> = messages.iter().map(snooze::key).collect();
            list.iter().find(|entry| keys.contains(&entry.key)).map(|entry| entry.back_to.clone())
        });
        let back_to = if folder == to { back_to.unwrap_or_else(|| self.inbox_id(account)) } else { folder.clone() };
        let list = self.snoozes.entry(self.address(account)).or_default();
        for message in &messages {
            let key = snooze::key(message);
            list.retain(|entry| entry.key != key);
            list.push(Snoozed { key, until, back_to: back_to.clone() });
        }
        self.save_snoozes(window, cx);
        let when = Local.timestamp_opt(until, 0).single().map(shown).unwrap_or_default();
        if folder == to {
            return window.push_notification(Notification::info(t!("snooze.done", when = when)), cx);
        }
        self.take_away(folder, messages, Some(to), t!("snooze.done", when = when), window, cx);
    }

    fn inbox_id(&self, account: usize) -> String {
        let inbox = crate::folder_tree::inbox(&self.accounts[account]);
        self.accounts[account].folders.get(inbox).map(|folder| folder.id.clone()).unwrap_or_default()
    }

    fn save_snoozes(&mut self, window: &mut Window, cx: &mut App) {
        if let Err(reason) = sm_engine::save_state(&self.profile, SNOOZED, &self.snoozes) {
            window.push_notification(Notification::error(t!("snooze.save_failed", reason = reason)), cx);
        }
    }

    // On each reminder tick: mail whose time came goes back.
    pub fn wake_snoozed(&mut self) {
        let now = Local::now().timestamp();
        let mut changed = false;
        for account in 0..self.accounts.len() {
            let address = self.address(account);
            let due = self.snoozes.get(&address).is_some_and(|list| list.iter().any(|entry| entry.until <= now));
            let Some(folder) = self.snoozed_folder(account).filter(|_| due) else { continue };
            let Some(waiting) = self.messages.get(&(account, folder.clone())) else {
                self.engine.send(account, Command::Messages(folder));
                continue;
            };
            let list = self.snoozes.get_mut(&address).expect("due");
            let (moves, done) = snooze::waking(list, waiting, now);
            list.retain(|entry| !done.contains(&entry.key));
            changed |= !done.is_empty();
            for (to, ids) in moves {
                self.engine.send(account, Command::Move(folder.clone(), ids, to.clone()));
                self.engine.send(account, Command::Messages(to));
            }
            if changed {
                self.engine.send(account, Command::Messages(folder));
            }
        }
        self.snoozes.retain(|_, list| !list.is_empty());
        if changed {
            // shortcut: no window here to show a failure; the next snooze shows it.
            let _ = sm_engine::save_state(&self.profile, SNOOZED, &self.snoozes);
        }
    }

    pub fn snooze_button(&self, roomy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let mail = cx.weak_entity();
        Button::new("snooze")
            .ghost()
            .tool_button()
            .small()
            .when(self.toolbar_style() != sm_engine::ToolbarStyle::Text, |button| button.icon(IconName::AlarmClock))
            .when(roomy, |button| button.label(t!("snooze.button")))
            .tooltip(t!("snooze.button"))
            .disabled(self.targets().is_none())
            .dropdown_menu(move |mut menu, _, _| {
                for (name, at) in snooze::presets(Local::now()) {
                    let mail = mail.clone();
                    let label = format!("{name}  ·  {}", shown(at));
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |this, cx| this.snooze(at.timestamp(), window, cx));
                    }));
                }
                let mail = mail.clone();
                menu.separator().item(PopupMenuItem::new(t!("snooze.pick")).on_click(move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.pick_snooze(window, cx));
                }))
            })
    }

    fn pick_snooze(&mut self, parent: &mut Window, cx: &mut Context<Self>) {
        let mail = cx.weak_entity();
        crate::time_dialog::pick(
            t!("snooze.pick.title"),
            t!("snooze.pick.action"),
            parent,
            cx,
            move |until, window, cx| {
                let _ = mail.update(cx, |this, cx| this.snooze(until, window, cx));
            },
        );
    }
}
