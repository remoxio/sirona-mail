// Snooze: mail waits in a "Snoozed" folder on the server; this app moves it back on time.
use chrono::{DateTime, Local, NaiveDate, NaiveTime, TimeZone};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::calendar::{Calendar, CalendarState, Date, Matcher};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::time_field::{TimeField, TimeFieldState, TimePrecision};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use sm_core::snooze::{self, FOLDER, Snoozed};
use sm_core::{FolderChange, MessageSummary};
use sm_engine::Command;

use crate::MailWindow;
use crate::event_dialog::{field_time, kit_date, kit_time};

// Waiting for the folder to be made: account, from, ids, until.
pub type Waiting = (usize, String, Vec<String>, i64);

pub const SNOOZED: &str = "snoozed.toml";

fn shown(at: DateTime<Local>) -> String {
    at.format("%a %-d %b, %H:%M").to_string()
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
                None => window.push_notification(Notification::error("The Snoozed folder could not be made."), cx),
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
            return window.push_notification(Notification::info(format!("Snoozed until {when}.")), cx);
        }
        self.take_away(folder, messages, Some(to), format!("Snoozed until {when}."), window, cx);
    }

    fn inbox_id(&self, account: usize) -> String {
        let inbox = crate::folder_tree::inbox(&self.accounts[account]);
        self.accounts[account].folders.get(inbox).map(|folder| folder.id.clone()).unwrap_or_default()
    }

    fn save_snoozes(&mut self, window: &mut Window, cx: &mut App) {
        if let Err(reason) = sm_engine::save_state(&self.profile, SNOOZED, &self.snoozes) {
            window.push_notification(Notification::error(format!("Snoozes were not saved: {reason}")), cx);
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

    pub fn snooze_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mail = cx.weak_entity();
        Button::new("snooze")
            .ghost()
            .small()
            .icon(IconName::AlarmClock)
            .label("Snooze")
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
                menu.separator().item(PopupMenuItem::new("Choose a date and time…").on_click(move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.pick_snooze(window, cx));
                }))
            })
    }

    fn pick_snooze(&mut self, parent: &mut Window, cx: &mut Context<Self>) {
        let mail = cx.weak_entity();
        let build =
            move |main, window: &mut Window, cx: &mut App| cx.new(|cx| SnoozeDialog::new(mail, main, window, cx));
        let done = |view: &Entity<SnoozeDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.snooze(window, cx));
            false
        };
        dialog_window::show("Snooze until".into(), size(px(320.), px(420.)), parent, cx, build, done);
    }
}

struct SnoozeDialog {
    mail: WeakEntity<MailWindow>,
    main: Option<Main>,
    day: Entity<CalendarState>,
    time: Entity<TimeFieldState>,
    problem: Option<SharedString>,
}

impl SnoozeDialog {
    fn new(mail: WeakEntity<MailWindow>, main: Option<Main>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let today = Local::now().date_naive();
        let day = cx.new(|cx| {
            let first = kit_date(today);
            let mut calendar =
                CalendarState::new(window, cx).disabled_matcher(Matcher::custom(move |day| *day < first));
            calendar.set_date(Date::Single(Some(kit_date(today.succ_opt().unwrap_or(today)))), window, cx);
            calendar
        });
        let time = cx.new(|cx| {
            let mut field = TimeFieldState::new(window, cx).precision(TimePrecision::Minute);
            field.set_time(kit_time(NaiveTime::from_hms_opt(8, 0, 0).unwrap_or_default()), window, cx);
            field
        });
        Self { mail, main, day, time, problem: None }
    }

    fn snooze(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let day = match self.day.read(cx).date() {
            Date::Single(Some(day)) => NaiveDate::from_ymd_opt(day.year().into(), day.month() as u32, day.day() as u32),
            _ => None,
        };
        let at = day.map(|day| day.and_time(field_time(&self.time, cx)));
        let until = at.and_then(|at| Local.from_local_datetime(&at).earliest()).map(|at| at.timestamp());
        let Some(until) = until.filter(|until| *until > Local::now().timestamp()) else {
            self.problem = Some("Pick a time that is still ahead.".into());
            return cx.notify();
        };
        let mail = self.mail.clone();
        dialog_window::close(window, cx);
        dialog_window::answer(self.main, window, cx, move |window, cx| {
            let _ = mail.update(cx, |this, cx| this.snooze(until, window, cx));
        });
    }
}

impl Render for SnoozeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(Calendar::new(&self.day).first_day_of_week(jiff::civil::Weekday::Monday))
            .child(h_flex().gap_2().child("At").child(div().w(px(90.)).child(TimeField::new(&self.time))))
            .children(self.problem.clone().map(|problem| div().text_color(cx.theme().danger).child(problem)))
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        Button::new("snooze-ok")
                            .primary()
                            .label("Snooze")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.snooze(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("snooze-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
