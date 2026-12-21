// Reminders: the next two days are fetched now and then, and each one due becomes a system notification.
use std::time::Duration;

use chrono::{Local, TimeZone};
use gpui_kit::*;
use sm_core::CalendarEvent;
use sm_engine::Command;

use crate::{MailWindow, View, calendar_view};

const AHEAD: i64 = 2 * 86_400;
const TICK: u64 = 30;
// Every quarter of an hour.
const FETCH_EVERY: u64 = 30;
// "At the start" still fires for a few minutes after it.
const LATE: i64 = 5 * 60;

// Due from its reminder until shortly after the start.
pub fn due(event: &CalendarEvent, now: i64) -> bool {
    event.reminder.is_some_and(|minutes| event.start - minutes * 60 <= now) && now < event.start + LATE
}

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
        cx.spawn(async move |this, cx| {
            for tick in 0.. {
                if this.update(cx, |this, cx| this.remind(tick % FETCH_EVERY == 0, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(TICK)).await;
            }
        })
    }

    fn remind(&mut self, fetch: bool, cx: &mut Context<Self>) {
        let now = Local::now();
        if fetch {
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
            .filter(|(account, event)| due(event, now) && !self.reminded.contains(&tag(*account, event)))
            .map(|(account, event)| (account, event.clone()))
            .collect();
        for (account, event) in due {
            let tag = tag(account, &event);
            self.reminded.insert(tag.clone());
            let place = Some(event.location.as_str()).filter(|place| !place.is_empty());
            let body = [Some(calendar_view::when(&event)), place.map(str::to_string)].into_iter().flatten();
            let title = if event.title.is_empty() { "(No title)".to_string() } else { event.title.clone() };
            cx.show_system_notification(SystemNotification {
                tag: tag.into(),
                title: title.into(),
                body: body.collect::<Vec<_>>().join(" · ").into(),
                actions: Vec::new(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LATE, due};
    use sm_core::CalendarEvent;

    #[test]
    fn is_due_from_its_reminder_until_just_after_the_start() {
        let event = CalendarEvent { start: 10_000, reminder: Some(15), ..CalendarEvent::default() };
        assert!(!due(&event, 10_000 - 15 * 60 - 1));
        assert!(due(&event, 10_000 - 15 * 60));
        assert!(due(&event, 10_000 + LATE - 1));
        assert!(!due(&event, 10_000 + LATE));
        assert!(!due(&CalendarEvent { reminder: None, ..event }, 10_000));
    }
}
