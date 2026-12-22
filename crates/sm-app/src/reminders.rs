// Reminders: the next two days are fetched now and then, and each one due becomes a system notification.
use std::time::Duration;

use chrono::{Local, TimeZone};
use gpui_kit::*;
use sm_core::{CalendarEvent, t};
use sm_engine::Command;

use crate::{MailWindow, View, calendar_view};

const AHEAD: i64 = 2 * 86_400;
const TICK: u64 = 30;
// Every quarter of an hour.
const FETCH_EVERY: u64 = 30;

fn tag(account: usize, event: &CalendarEvent) -> String {
    format!("reminder:{account}:{}:{}", event.start, event.id)
}

impl MailWindow {
    pub fn start_reminders(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let (handle, this) = (window.window_handle(), cx.weak_entity());
        cx.on_system_notification_response(move |response, cx| {
            let Some((kind, rest)) = response.tag.split_once(':') else { return };
            let (account, rest) = rest.split_once(':').unwrap_or((rest, ""));
            let Ok(account) = account.parse::<usize>() else { return };
            let (this, kind, id) = (this.clone(), kind.to_string(), rest.to_string());
            if let Some(seconds) = response.action_id.as_deref().and_then(sm_core::dates::reminder_snooze) {
                let tag = response.tag.to_string();
                let _ = this.update(cx, |this, _| this.snooze_reminder(&tag, seconds));
                return;
            }
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                let _ = this.update(cx, |this, cx| match kind.as_str() {
                    "mail" => this.open_new(account, &id, cx),
                    _ => {
                        this.switch(account, cx);
                        this.show(View::Calendar, cx);
                    }
                });
            });
        });
        cx.spawn_in(window, async move |this, cx| {
            for tick in 0.. {
                if this.update_in(cx, |this, window, cx| this.remind(tick % FETCH_EVERY == 0, window, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(TICK)).await;
            }
        })
    }

    fn remind(&mut self, fetch: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.wake_snoozed();
        self.send_due(window, cx);
        let now = Local::now();
        if fetch {
            self.look_in_bins();
            let midnight = now.date_naive().and_time(Default::default());
            let today = Local.from_local_datetime(&midnight).earliest().map_or(now.timestamp(), |day| day.timestamp());
            for account in 0..self.accounts.len() {
                self.engine.send(account, Command::Calendar(today, today + AHEAD));
            }
        }
        let now = now.timestamp();
        // The same event can be in a shown week and in the days ahead.
        let due: Vec<(usize, CalendarEvent)> = self
            .events
            .iter()
            .flat_map(|((account, ..), events)| events.iter().map(move |event| (*account, event)))
            .filter(|(account, event)| crate::dates::due(event, now) && !self.reminded.contains(&tag(*account, event)))
            .map(|(account, event)| (account, event.clone()))
            .collect();
        let woken = sm_core::dates::woken(&mut self.reminder_snoozes, now);
        for (account, event) in due.into_iter().chain(woken) {
            self.reminded.insert(tag(account, &event));
            show(account, &event, cx);
        }
    }

    fn snooze_reminder(&mut self, tag_of: &str, seconds: i64) {
        let found =
            self.events.iter().flat_map(|((account, ..), events)| events.iter().map(move |event| (*account, event)));
        if let Some((account, event)) = found.into_iter().find(|(account, event)| tag(*account, event) == tag_of) {
            let event = event.clone();
            self.reminder_snoozes.push((Local::now().timestamp() + seconds, (account, event)));
        }
    }
}

fn show(account: usize, event: &CalendarEvent, cx: &mut App) {
    let place = Some(event.location.as_str()).filter(|place| !place.is_empty());
    let body = [Some(calendar_view::when(event)), place.map(str::to_string)].into_iter().flatten();
    let title = if event.title.is_empty() { t!("notify.reminder.no_title") } else { event.title.clone() };
    let actions = sm_core::dates::REMINDER_SNOOZE.iter().map(|(id, _, seconds)| SystemNotificationAction {
        id: (*id).into(),
        label: t!("notify.reminder.snooze", minutes = seconds / 60).into(),
    });
    cx.show_system_notification(SystemNotification {
        tag: tag(account, event).into(),
        title: title.into(),
        body: body.collect::<Vec<_>>().join(" · ").into(),
        actions: actions.collect(),
    });
}
