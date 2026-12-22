// Undo send and send later: mail waits in outbox.toml until the server takes it.
use std::time::Duration;

use chrono::{Local, TimeZone};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable, WindowExt};
use gpui_kit::*;
use sm_core::Outgoing;
use sm_core::outbox::{Scheduled, reopened};
use sm_engine::Command;

use crate::MailWindow;

pub const OUTBOX: &str = "outbox.toml";
pub const COLLECTED: &str = "written-to.toml";

fn shown(at: i64) -> String {
    Local.timestamp_opt(at, 0).single().map(|at| at.format("%a %-d %b, %H:%M").to_string()).unwrap_or_default()
}

impl MailWindow {
    // From a message window that closes: held for Undo, or until `later`.
    pub fn hold(
        &mut self,
        (number, account): (u64, String),
        message: Outgoing,
        later: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((handle, _)) = self.composers.remove(&number) {
            cx.defer(move |cx| drop(handle.update(cx, |_, window, _| window.remove_window())));
        }
        let now = Local::now();
        let undo = self.settings.undo_send;
        let at = later.unwrap_or(now.timestamp() + i64::from(undo));
        let id = now.timestamp_millis();
        self.outbox.mail.push(Scheduled { id, account, at, later: later.is_some(), message });
        self.save_outbox(window, cx);
        if later.is_some() {
            let note = format!("It will be sent {}, while this app runs. Open its draft to stop it.", shown(at));
            return window.push_notification(Notification::info(note), cx);
        }
        let mail = cx.weak_entity();
        let toast = Notification::info("Sending…").id1::<Scheduled>(id as u64).action(move |_, _, _| {
            let mail = mail.clone();
            Button::new("undo-send").ghost().small().label("Undo").on_click(move |_, window, cx| {
                window.remove_notification1::<Scheduled>(id as u64, cx);
                let _ = mail.update(cx, |this, cx| this.undo_send(id, window, cx));
            })
        });
        window.push_notification(toast, cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(undo.into())).await;
            let _ = this.update_in(cx, |this, window, cx| {
                window.remove_notification1::<Scheduled>(id as u64, cx);
                this.send_due(window, cx);
            });
        })
        .detach();
    }

    fn undo_send(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.going.values().any(|going| *going == id) {
            return;
        }
        let Some(kept) = self.outbox.take(id) else { return };
        self.save_outbox(window, cx);
        self.compose(Some(reopened(&kept.message)), window, cx);
    }

    // Also on each reminder tick, and at quitting for what only waited for Undo.
    pub fn wrote(&mut self, message: &Outgoing) {
        self.collected.wrote(message);
        let _ = sm_engine::save_state(&self.profile, COLLECTED, &self.collected);
    }

    pub fn send_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let going: Vec<i64> = self.going.values().copied().collect();
        for kept in self.outbox.due(Local::now().timestamp(), &going) {
            match self.account_of(&kept.account) {
                Some(account) => {
                    self.composed += 1;
                    self.going.insert(self.composed, kept.id);
                    self.wrote(&kept.message);
                    self.engine.send(account, Command::Send(self.composed, kept.message));
                }
                None => {
                    self.outbox.take(kept.id);
                    self.save_outbox(window, cx);
                    let note = format!("{} is no longer here to send it; it is open again.", kept.account);
                    window.push_notification(Notification::warning(note), cx);
                    self.compose(Some(reopened(&kept.message)), window, cx);
                }
            }
        }
    }

    // True when the answer was for mail from here; a failure opens it again.
    pub fn outbox_sent(
        &mut self,
        number: u64,
        result: &Result<Option<String>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.going.remove(&number) else { return false };
        let kept = self.outbox.take(id);
        self.save_outbox(window, cx);
        if let (Err(reason), Some(kept)) = (result, kept) {
            let note = format!("“{}” was not sent: {reason}. It is open again.", kept.message.subject);
            window.push_notification(Notification::error(note).autohide(false), cx);
            self.compose(Some(reopened(&kept.message)), window, cx);
        }
        true
    }

    // Taking its draft up again calls sending it later off.
    pub fn unschedule(&mut self, draft: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.outbox.take_draft(draft).is_some() {
            self.save_outbox(window, cx);
            window.push_notification(Notification::info("It will not be sent later."), cx);
        }
    }

    // What only waited for Undo goes now; it stays kept until the server answers.
    pub fn send_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Local::now().timestamp();
        self.outbox.mail.iter_mut().filter(|kept| !kept.later).for_each(|kept| kept.at = kept.at.min(now));
        self.send_due(window, cx);
    }

    fn save_outbox(&self, window: &mut Window, cx: &mut App) {
        if let Err(reason) = sm_engine::save_state(&self.profile, OUTBOX, &self.outbox) {
            window.push_notification(Notification::error(format!("The outbox was not saved: {reason}")), cx);
        }
    }
}
