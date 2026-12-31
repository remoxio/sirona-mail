use std::rc::Rc;

use chrono::{Datelike, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone, Timelike};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::calendar::Date;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::time_field::{TimeField, TimeFieldEvent, TimeFieldState, TimePrecision};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Acting, Choice, Style};
use gpui_look::dialogs::{Role, responses};
use sm_core::{Calendar, CalendarEvent, Mailbox, Repeat, ShowAs};
use sm_engine::Command;

use crate::MailWindow;

const LABEL: f32 = 80.;

const REPEATS: [(Repeat, &str); 7] = [
    (Repeat::Never, "event.repeat.never"),
    (Repeat::Daily, "event.repeat.daily"),
    (Repeat::Weekdays, "event.repeat.weekdays"),
    (Repeat::Weekly, "event.repeat.weekly"),
    (Repeat::Monthly, "event.repeat.monthly"),
    (Repeat::Yearly, "event.repeat.yearly"),
    (Repeat::Other, "event.repeat.as_it_is"),
];

const REMINDERS: [Option<i64>; 11] =
    [None, Some(0), Some(5), Some(10), Some(15), Some(30), Some(60), Some(120), Some(1440), Some(2880), Some(10080)];

fn reminder_name(minutes: Option<i64>) -> String {
    match minutes {
        None => sm_core::t!("event.reminder.none"),
        Some(0) => sm_core::t!("event.reminder.at_start"),
        Some(minutes) if minutes % 10080 == 0 => sm_core::t!("event.reminder.weeks", count = minutes / 10080),
        Some(minutes) if minutes % 1440 == 0 => sm_core::t!("event.reminder.days", count = minutes / 1440),
        Some(minutes) if minutes % 60 == 0 => sm_core::t!("event.reminder.hours", count = minutes / 60),
        Some(minutes) => sm_core::t!("event.reminder.minutes", count = minutes),
    }
}

fn show_as_name(show_as: ShowAs) -> String {
    match show_as {
        ShowAs::Busy => sm_core::t!("event.show_as.busy"),
        ShowAs::Free => sm_core::t!("event.show_as.free"),
        ShowAs::Tentative => sm_core::t!("event.show_as.tentative"),
        ShowAs::Away => sm_core::t!("event.show_as.away"),
    }
}

fn rule_name(repeat: Repeat) -> String {
    match REPEATS.iter().find(|(known, _)| *known == repeat) {
        Some((_, key)) if repeat != Repeat::Other => sm_core::l10n::tr(key),
        _ => sm_core::t!("event.repeat.repeats"),
    }
}

fn unit(repeat: Repeat) -> String {
    match repeat {
        Repeat::Daily => sm_core::t!("event.repeat.unit.days"),
        Repeat::Monthly => sm_core::t!("event.repeat.unit.months"),
        Repeat::Yearly => sm_core::t!("event.repeat.unit.years"),
        _ => sm_core::t!("event.repeat.unit.weeks"),
    }
}

pub fn repeat_name(event: &CalendarEvent) -> String {
    let mut name = match event.every > 1 && event.repeat != Repeat::Weekdays {
        true => sm_core::t!("event.repeat.every_n", count = event.every, unit = unit(event.repeat)),
        false => rule_name(event.repeat),
    };
    if event.every > 1 && event.repeat == Repeat::Weekdays {
        name =
            format!("{name}, {}", sm_core::t!("event.repeat.every_n", count = event.every, unit = unit(event.repeat)));
    }
    if let Some(last) = event.until {
        let day = sm_core::dates::day(last, &sm_core::t!("calendar.date.short_year"));
        name = format!("{name}, {}", sm_core::t!("event.repeat.until", day = day));
    }
    name
}

fn local(time: i64) -> NaiveDateTime {
    Local.timestamp_opt(time, 0).earliest().map(|time| time.naive_local()).unwrap_or_default()
}

fn instant(time: NaiveDateTime) -> Option<i64> {
    Local.from_local_datetime(&time).earliest().map(|time| time.timestamp())
}

// The part of the start day the availability bars show.
const BUSY_HOURS: (u32, u32) = (7, 21);

impl EventDialog {
    fn ask_free_busy(&mut self, cx: &mut Context<Self>) {
        let typed = self.invite.as_ref().map(|input| input.read(cx).value().to_string()).unwrap_or_default();
        let addresses: Vec<String> =
            sm_core::parse_addresses(&typed).unwrap_or_default().into_iter().map(|mailbox| mailbox.address).collect();
        let Some(day) = picked(&self.start_day, cx) else { return };
        if addresses.is_empty() {
            self.problem = Some(sm_core::t!("event.invite.none_yet").into());
            return cx.notify();
        }
        let range = |hour| self.moment(day.and_time(NaiveTime::from_hms_opt(hour, 0, 0).unwrap_or_default()));
        let (Some(start), Some(end)) = (range(BUSY_HOURS.0), range(BUSY_HOURS.1)) else { return };
        let (address, dialog) = (self.address.clone(), cx.weak_entity());
        let asked = self.mail.update(cx, |mail, _| {
            mail.free_busy_for = Some(dialog);
            let me = sm_core::Mailbox { name: String::new(), address: address.clone() };
            mail.send_to(&address, Command::FreeBusy(me, addresses, start, end));
        });
        if asked.is_ok() {
            (self.busy, self.problem) = (Some(Ok(Vec::new())), None);
            cx.notify();
        }
    }

    pub fn show_busy(&mut self, found: Result<Vec<sm_core::Busy>, String>, cx: &mut Context<Self>) {
        self.busy = Some(found);
        cx.notify();
    }

    // A bar a person from 7 to 21, busy times filled and the event outlined.
    fn busy_rows(&self, cx: &Context<Self>) -> Option<Div> {
        let found = self.busy.as_ref()?;
        let theme = cx.theme();
        let (muted, busy_color, own) = (theme.muted_foreground, theme.danger.opacity(0.55), theme.primary);
        let people = match found {
            Err(reason) => return Some(row("", div().text_xs().text_color(muted).child(reason.clone()))),
            Ok(people) if people.is_empty() => {
                return Some(row(
                    "",
                    div().text_xs().text_color(muted).child(sm_core::t!("event.availability.asking")),
                ));
            }
            Ok(people) => people,
        };
        let day = picked(&self.start_day, cx)?;
        let at = |hour| self.moment(day.and_time(NaiveTime::from_hms_opt(hour, 0, 0).unwrap_or_default()));
        let (from, to) = (at(BUSY_HOURS.0)?, at(BUSY_HOURS.1)?);
        let place = |start: i64, end: i64| {
            let width = (to - from) as f32;
            let left = ((start.max(from) - from) as f32 / width).clamp(0., 1.);
            let right = ((end.min(to) - from) as f32 / width).clamp(0., 1.);
            (left, (right - left).max(0.))
        };
        let mine =
            self.start(cx).and_then(|time| self.moment(time)).zip(self.end(cx).and_then(|time| self.moment(time)));
        let bars = people.iter().map(|(address, spans)| {
            let bar = div().relative().flex_1().h(px(14.)).rounded(px(3.)).bg(theme.muted);
            let bar = match spans {
                None => bar.child(
                    div()
                        .absolute()
                        .left_1()
                        .text_xs()
                        .text_color(muted)
                        .child(sm_core::t!("event.availability.unknown")),
                ),
                Some(spans) => bar.children(spans.iter().map(|(start, end)| {
                    let (left, width) = place(*start, *end);
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .left(relative(left))
                        .w(relative(width))
                        .rounded(px(2.))
                        .bg(busy_color)
                })),
            };
            let bar = bar.children(mine.map(|(start, end)| {
                let (left, width) = place(start, end);
                div().absolute().top_0().h_full().left(relative(left)).w(relative(width)).border_1().border_color(own)
            }));
            h_flex().gap_2().child(div().w(px(150.)).flex_none().text_xs().truncate().child(address.clone())).child(bar)
        });
        let step = |id: &'static str, icon: IconName, tip: String, days: i64| {
            crate::ribbon::sized(id)
                .ghost()
                .small()
                .icon(icon)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| this.step_day(days, window, cx)))
        };
        let steps = h_flex()
            .w(px(150.))
            .flex_none()
            .child(step("busy-earlier", IconName::ChevronLeft, sm_core::t!("event.availability.day_before"), -1))
            .child(step("busy-later", IconName::ChevronRight, sm_core::t!("event.availability.day_after"), 1));
        let hours = h_flex().gap_2().child(steps).child(
            h_flex().flex_1().justify_between().text_xs().text_color(muted).children(
                [BUSY_HOURS.0, (BUSY_HOURS.0 + BUSY_HOURS.1) / 2, BUSY_HOURS.1].map(|hour| format!("{hour:02}:00")),
            ),
        );
        let length = mine.map_or(3600, |(start, end)| end - start);
        let starts = sm_core::dates::free_starts(people, from.max(Local::now().timestamp()), to, length, 1800, 5);
        let free =
            h_flex().gap_1().flex_wrap().items_center().text_xs().text_color(muted).child(match starts.is_empty() {
                true => sm_core::t!("event.availability.no_free_time"),
                false => sm_core::t!("event.availability.free_at"),
            });
        let free = free.children(starts.into_iter().map(|start| {
            let at = self.clock(start).time();
            crate::ribbon::sized(("free-at", start as u64))
                .outline()
                .small()
                .label(at.format("%H:%M").to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.start_time.update(cx, |field, cx| field.set_time(kit_time(at), window, cx));
                    this.start_moved(window, cx);
                }))
        }));
        Some(row("", v_flex().gap_1().children(bars).child(hours).child(free)))
    }

    // The event a day earlier or later, and everyone's times for that day.
    fn step_day(&mut self, days: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(day) = picked(&self.start_day, cx) else { return };
        let Some(day) = day.checked_add_signed(chrono::TimeDelta::days(days)) else { return };
        self.start_day.update(cx, |picker, cx| picker.set_date(Date::Single(Some(kit_date(day))), window, cx));
        self.start_moved(window, cx);
        self.ask_free_busy(cx);
    }
}

impl MailWindow {
    // For an event of a series: this one or all of them, then edited or deleted.
    pub fn change_event(&mut self, event: CalendarEvent, delete: bool, parent: &mut Window, cx: &mut Context<Self>) {
        if !event.repeats() {
            return match delete {
                true => self.ask_delete_event(event, parent, cx),
                false => self.edit_event(Some(event.clone()), event, false, parent, cx),
            };
        }
        let (account, mail) = (self.address(self.selected.0), cx.weak_entity());
        let choice = move |series: bool| -> Acting {
            let (mail, event, account) = (mail.clone(), event.clone(), account.clone());
            Rc::new(move |window, cx| {
                let event = event.clone();
                let _ = mail.update(cx, |mail, cx| match delete {
                    true => mail.send_to(&account, Command::DeleteEvent(event, series)),
                    false => mail.edit_event(Some(event.clone()), event, series, window, cx),
                });
            })
        };
        let (title, text, style) = match delete {
            true => (sm_core::t!("event.series.delete.title"), sm_core::t!("event.series.delete.text"), Style::Danger),
            false => (sm_core::t!("event.series.edit.title"), sm_core::t!("event.series.edit.text"), Style::Outline),
        };
        series_choice(title, text, style, choice(false), choice(true), parent, cx);
    }

    // Dragged on the grid: saved as is, or for a series once it is said for which events.
    pub fn move_event(
        &mut self,
        before: CalendarEvent,
        after: CalendarEvent,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.selected.0;
        if !before.repeats() {
            return self.engine.send(account, Command::SaveEvent(Some(before), after, false));
        }
        let (mail, account) = (cx.weak_entity(), self.address(account));
        let choice = move |series: bool| -> Acting {
            let (mail, before, after, account) = (mail.clone(), before.clone(), after.clone(), account.clone());
            Rc::new(move |_, cx| {
                let save = Command::SaveEvent(Some(before.clone()), after.clone(), series);
                let _ = mail.update(cx, |mail, _| mail.send_to(&account, save));
            })
        };
        let (title, text) = (sm_core::t!("event.series.move.title"), sm_core::t!("event.series.move.text"));
        series_choice(title, text, Style::Outline, choice(false), choice(true), parent, cx);
    }

    // A new event when `before` is none; `event` gives its calendar and times.
    pub fn edit_event(
        &mut self,
        before: Option<CalendarEvent>,
        event: CalendarEvent,
        series: bool,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.selected.0;
        let writable = self.calendars.get(&account).into_iter().flatten().filter(|calendar| calendar.writable);
        let calendars: Vec<Calendar> = writable.cloned().collect();
        if calendars.is_empty() {
            let note = Notification::warning(sm_core::t!("event.no_writable_calendar"));
            return parent.push_notification(note, cx);
        }
        let title = match &before {
            None => sm_core::t!("event.dialog.new"),
            Some(before) if !before.repeats() => sm_core::t!("event.dialog.edit"),
            Some(_) if series => sm_core::t!("event.dialog.edit_all"),
            Some(_) => sm_core::t!("event.dialog.edit_one"),
        };
        let (mail, address) = (cx.weak_entity(), self.address(account));
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| EventDialog::new(mail, address, calendars, before, event, series, window, cx))
        };
        let save = |view: &Entity<EventDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title, size(px(520.), px(600.)), parent, cx, build, save);
    }

    // Until `end`, or for an hour or the day.
    pub fn new_event_at(
        &mut self,
        start: i64,
        end: Option<i64>,
        all_day: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_event_like(start, end, all_day, CalendarEvent::default(), window, cx)
    }

    // A meeting with everyone on the shown mail, named after it, from the next half hour.
    pub fn reply_with_meeting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((folder, message)) = self.shown() else { return };
        let account = self.selected.0;
        let Some(body) = self.bodies.get(&(account, folder.clone(), message.id.clone())) else { return };
        let own = self.own_addresses(account);
        let draft = sm_core::respond::draft(sm_core::Respond::ReplyAll, &folder, &message, body, &own);
        let attendees = sm_core::asked(&[], draft.to.into_iter().chain(draft.cc).collect());
        let start = (chrono::Utc::now().timestamp() / 1800 + 1) * 1800;
        let base = CalendarEvent { title: message.subject.clone(), attendees, ..CalendarEvent::default() };
        self.new_event_like(start, None, false, base, window, cx)
    }

    fn new_event_like(
        &mut self,
        start: i64,
        end: Option<i64>,
        all_day: bool,
        base: CalendarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(calendars) = self.calendars.get(&self.selected.0) else {
            return window.push_notification(Notification::info(sm_core::t!("event.calendars_loading")), cx);
        };
        let writable = || calendars.iter().filter(|calendar| calendar.writable);
        let shown = writable().find(|calendar| !self.hidden.contains(&calendar.id));
        let calendar = shown.or_else(|| writable().next()).map(|calendar| calendar.id.clone()).unwrap_or_default();
        let end = end.unwrap_or(match all_day {
            true => instant(local(start) + Days::new(1)).unwrap_or(start + 86_400),
            false => start + 3600,
        });
        // As Outlook: new timed events remind a quarter of an hour ahead.
        let reminder = (!all_day).then_some(15);
        let event = CalendarEvent { calendar, start, end, all_day, reminder, ..base };
        self.edit_event(None, event, false, window, cx);
    }

    pub fn ask_delete_event(&mut self, event: CalendarEvent, parent: &mut Window, cx: &mut Context<Self>) {
        let (account, mail) = (self.address(self.selected.0), cx.weak_entity());
        let title = match event.title.trim() {
            "" => sm_core::t!("event.delete.title_untitled"),
            title => sm_core::t!("event.delete.title", title = title),
        };
        let text = sm_core::t!("event.delete.text");
        dialog_window::question(title, text, sm_core::t!("event.delete.button"), true, parent, cx, move |_, cx| {
            let event = event.clone();
            let _ = mail.update(cx, |mail, _| mail.send_to(&account, Command::DeleteEvent(event, false)));
        });
    }
}

fn series_choice(
    title: String,
    text: String,
    style: Style,
    this: Acting,
    all: Acting,
    parent: &mut Window,
    cx: &mut App,
) {
    let choices = vec![
        Choice { label: sm_core::t!("event.series.this"), style, run: this },
        Choice { label: sm_core::t!("event.series.all"), style, run: all },
        Choice { label: sm_core::t!("event.series.cancel"), style: Style::Outline, run: Rc::new(|_, _| {}) },
    ];
    dialog_window::choose(title, None, text, choices, px(460.), parent, cx);
}

type Picker = Entity<SelectState<Vec<SharedString>>>;

pub struct EventDialog {
    mail: WeakEntity<MailWindow>,
    address: String,
    calendars: Vec<Calendar>,
    before: Option<CalendarEvent>,
    // Keeps what the dialog doesn't show.
    event: CalendarEvent,
    series: bool,
    title: Entity<InputState>,
    calendar: Picker,
    // None for one event of a series: it keeps the series' rule.
    repeat: Option<(Vec<Repeat>, Picker)>,
    every: Entity<InputState>,
    // Cleared for no end.
    until: Entity<DatePickerState>,
    reminder: (Vec<Option<i64>>, Picker),
    show_as: Picker,
    private: bool,
    all_day: bool,
    start_day: Entity<DatePickerState>,
    start_time: Entity<TimeFieldState>,
    // The clock the times are typed on; none when the computer's is not known.
    zone: Option<String>,
    zones: Entity<SelectState<SearchableVec<String>>>,
    end_day: Entity<DatePickerState>,
    end_time: Entity<TimeFieldState>,
    // Moving the start moves the end with it.
    length: TimeDelta,
    location: Entity<InputState>,
    // For events I organize; those asked before keep their answers.
    invite: Option<Entity<InputState>>,
    // The invited people's busy times on the start day, once asked.
    busy: Option<Result<Vec<sm_core::Busy>, String>>,
    notes: Entity<TextareaState>,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

// GPUI Kit's fields take jiff's dates and times; the app keeps chrono's.
pub(crate) fn kit_date(day: NaiveDate) -> jiff::civil::Date {
    jiff::civil::date(day.year() as i16, day.month() as i8, day.day() as i8)
}

pub(crate) fn picked(picker: &Entity<DatePickerState>, cx: &App) -> Option<NaiveDate> {
    match picker.read(cx).date() {
        Date::Single(day) => {
            day.and_then(|day| NaiveDate::from_ymd_opt(day.year().into(), day.month() as u32, day.day() as u32))
        }
        Date::Range(..) => None,
    }
}

pub(crate) fn kit_time(at: NaiveTime) -> jiff::civil::Time {
    jiff::civil::time(at.hour() as i8, at.minute() as i8, at.second() as i8, 0)
}

pub(crate) fn field_time(field: &Entity<TimeFieldState>, cx: &App) -> NaiveTime {
    let at = field.read(cx).time();
    NaiveTime::from_hms_opt(at.hour() as u32, at.minute() as u32, at.second() as u32).unwrap_or(NaiveTime::MIN)
}

impl EventDialog {
    #[allow(clippy::too_many_arguments)]
    fn new(
        mail: WeakEntity<MailWindow>,
        address: String,
        calendars: Vec<Calendar>,
        before: Option<CalendarEvent>,
        event: CalendarEvent,
        series: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zone = event.zone.clone().or_else(sm_core::dates::local_zone);
        let (start, end) = match event.all_day {
            true => (local(event.start), local(event.end)),
            false => {
                (sm_core::dates::wall(event.start, zone.as_deref()), sm_core::dates::wall(event.end, zone.as_deref()))
            }
        };
        let names: Vec<String> = sm_core::dates::zones().map(str::to_string).collect();
        let chosen = zone.as_ref().and_then(|zone| names.iter().position(|name| name == zone));
        let zones = cx.new(|cx| {
            SelectState::new(SearchableVec::new(names), chosen.map(IndexPath::new), window, cx).searchable(true)
        });
        // An all-day event ends at the next midnight; the dialog shows its last day.
        let last = if event.all_day { local(event.end - 1).date() } else { end.date() };
        let day = |date: NaiveDate, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut picker = DatePickerState::new(window, cx).first_day_of_week(jiff::civil::Weekday::Monday);
                picker.set_date(Date::Single(Some(kit_date(date))), window, cx);
                picker
            })
        };
        let time = |at: NaiveTime, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TimeFieldState::new(window, cx).precision(TimePrecision::Minute);
                field.set_time(kit_time(at), window, cx);
                field
            })
        };
        let (start_day, start_time) = (day(start.date(), window, cx), time(start.time(), window, cx));
        let (end_day, end_time) = (day(last, window, cx), time(end.time(), window, cx));
        let until = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).first_day_of_week(jiff::civil::Weekday::Monday);
            if let Some(last) = event.until {
                picker.set_date(Date::Single(Some(kit_date(last))), window, cx);
            }
            picker
        });
        let every = event.every.max(1).to_string();
        let every = cx.new(|cx| InputState::new(window, cx).default_value(every));
        let chosen = calendars.iter().position(|calendar| calendar.id == event.calendar).unwrap_or(0);
        let names: Vec<SharedString> = calendars.iter().map(|calendar| calendar.name.clone().into()).collect();
        let calendar = cx.new(|cx| SelectState::new(names, Some(IndexPath::new(chosen)), window, cx));
        let one_of_series = before.as_ref().is_some_and(|before| before.repeats() && !series);
        let repeat = (!one_of_series).then(|| {
            let offered =
                REPEATS.iter().filter(|(repeat, _)| *repeat != Repeat::Other || event.repeat == Repeat::Other);
            let (offered, names): (Vec<Repeat>, Vec<SharedString>) =
                offered.map(|(repeat, key)| (*repeat, SharedString::from(sm_core::l10n::tr(key)))).unzip();
            let chosen = offered.iter().position(|repeat| *repeat == event.repeat).unwrap_or(0);
            (offered, cx.new(|cx| SelectState::new(names, Some(IndexPath::new(chosen)), window, cx)))
        });
        // One set elsewhere and not offered here keeps its own line.
        let mut offered: Vec<(Option<i64>, SharedString)> =
            REMINDERS.iter().map(|minutes| (*minutes, reminder_name(*minutes).into())).collect();
        if !offered.iter().any(|(minutes, _)| *minutes == event.reminder) {
            offered.push((event.reminder, reminder_name(event.reminder).into()));
        }
        let chosen = offered.iter().position(|(minutes, _)| *minutes == event.reminder).unwrap_or(0);
        let (offered, names): (Vec<Option<i64>>, Vec<SharedString>) = offered.into_iter().unzip();
        let reminder = (offered, cx.new(|cx| SelectState::new(names, Some(IndexPath::new(chosen)), window, cx)));
        let shown_as = ShowAs::ALL.map(|show_as| SharedString::from(show_as_name(show_as))).to_vec();
        let chosen = ShowAs::ALL.iter().position(|show_as| *show_as == event.show_as).unwrap_or(0);
        let show_as = cx.new(|cx| SelectState::new(shown_as, Some(IndexPath::new(chosen)), window, cx));
        let private = event.private;
        let text = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let (title, location) = (text(&event.title, window, cx), text(&event.location, window, cx));
        // Those I organize, or no one does yet; one event of a series keeps the series' people.
        let mine = event.organizer.as_ref().is_none_or(|organizer| organizer.address.eq_ignore_ascii_case(&address));
        let asked: Vec<String> =
            event.attendees.iter().map(|attendee| sm_core::respond::shown(&attendee.mailbox)).collect();
        let invite = (mine && !one_of_series).then(|| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(sm_core::t!("event.invite.placeholder"))
                    .default_value(asked.join(", "))
            })
        });
        let notes = cx.new(|cx| TextareaState::new(window, cx));
        notes.update(cx, |notes, cx| notes.set_value(event.notes.clone(), window, cx));
        title.update(cx, |input, cx| input.focus(window, cx));
        let mut _subscriptions = vec![
            cx.subscribe_in(&start_day, window, |this, _, _: &DatePickerEvent, window, cx| {
                this.start_moved(window, cx)
            }),
            cx.subscribe_in(&start_time, window, |this, _, _: &TimeFieldEvent, window, cx| {
                this.start_moved(window, cx)
            }),
            cx.subscribe_in(&end_day, window, |this, _, _: &DatePickerEvent, _, cx| this.end_moved(cx)),
            cx.subscribe_in(&end_time, window, |this, _, _: &TimeFieldEvent, _, cx| this.end_moved(cx)),
            cx.subscribe(&zones, |this, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                if let SelectEvent::Confirm(Some(zone)) = event {
                    this.zone = Some(zone.clone());
                    cx.notify();
                }
            }),
        ];
        if let Some((_, select)) = &repeat {
            _subscriptions.push(cx.subscribe(select, |_, _, _: &SelectEvent<Vec<SharedString>>, cx| cx.notify()));
        }
        let mut dialog = Self {
            mail,
            address,
            calendars,
            all_day: event.all_day,
            before,
            event,
            series,
            title,
            calendar,
            repeat,
            every,
            until,
            reminder,
            show_as,
            private,
            start_day,
            start_time,
            zone,
            zones,
            end_day,
            end_time,
            length: TimeDelta::zero(),
            location,
            invite,
            busy: None,
            notes,
            problem: None,
            _subscriptions,
        };
        dialog.end_moved(cx);
        dialog
    }

    fn chosen_repeat(&self, cx: &App) -> Repeat {
        self.repeat.as_ref().map_or(self.event.repeat, |(offered, select)| {
            let chosen = select.read(cx).selected_index(cx).map_or(0, |index| index.row);
            offered.get(chosen).copied().unwrap_or(self.event.repeat)
        })
    }

    // Only a plain rule picked here says how often and until when.
    fn rule_end_shown(&self, cx: &App) -> bool {
        self.repeat.is_some() && !matches!(self.chosen_repeat(cx), Repeat::Never | Repeat::Other)
    }

    fn start(&self, cx: &App) -> Option<NaiveDateTime> {
        let time = if self.all_day { NaiveTime::MIN } else { field_time(&self.start_time, cx) };
        Some(picked(&self.start_day, cx)?.and_time(time))
    }

    fn end(&self, cx: &App) -> Option<NaiveDateTime> {
        match self.all_day {
            true => Some((picked(&self.end_day, cx)? + Days::new(1)).and_time(NaiveTime::MIN)),
            false => Some(picked(&self.end_day, cx)?.and_time(field_time(&self.end_time, cx))),
        }
    }

    fn end_moved(&mut self, cx: &mut Context<Self>) {
        if let (Some(start), Some(end)) = (self.start(cx), self.end(cx)) {
            self.length = end - start;
        }
        cx.notify();
    }

    fn start_moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(end) = self.start(cx).map(|start| start + self.length) else { return };
        let last = if self.all_day { end - Days::new(1) } else { end };
        self.end_day.update(cx, |picker, cx| picker.set_date(Date::Single(Some(kit_date(last.date()))), window, cx));
        if !self.all_day {
            self.end_time.update(cx, |field, cx| field.set_time(kit_time(end.time()), window, cx));
        }
        cx.notify();
    }

    // A clock time in the dialog as an instant: in the event's zone, or the computer's for a whole day.
    fn moment(&self, time: NaiveDateTime) -> Option<i64> {
        if self.all_day { instant(time) } else { sm_core::dates::instant(time, self.zone.as_deref()) }
    }

    fn clock(&self, time: i64) -> NaiveDateTime {
        if self.all_day { local(time) } else { sm_core::dates::wall(time, self.zone.as_deref()) }
    }

    fn set_all_day(&mut self, all_day: bool, cx: &mut Context<Self>) {
        self.all_day = all_day;
        self.end_moved(cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (start, end) =
            (self.start(cx).and_then(|time| self.moment(time)), self.end(cx).and_then(|time| self.moment(time)));
        let (Some(start), Some(end)) = (start, end) else {
            self.problem = Some(sm_core::t!("event.no_days").into());
            return cx.notify();
        };
        if end <= start {
            self.problem = Some(sm_core::t!("event.end_before_start").into());
            return cx.notify();
        }
        let (every, until) = match self.rule_end_shown(cx) {
            false => (self.event.every, self.event.until),
            true => {
                let every =
                    self.every.read(cx).value().trim().parse::<u16>().ok().filter(|every| (1..100).contains(every));
                let Some(every) = every else {
                    self.problem = Some(sm_core::t!("event.repeat.bad_every").into());
                    return cx.notify();
                };
                let until = picked(&self.until, cx);
                if until.is_some_and(|last| self.start(cx).is_some_and(|start| last < start.date())) {
                    self.problem = Some(sm_core::t!("event.repeat.until_before_start").into());
                    return cx.notify();
                }
                (every, until)
            }
        };
        let invited = self.invite.as_ref().map(|input| input.read(cx).value().trim().to_string()).unwrap_or_default();
        let invited = match invited.is_empty() {
            true => Vec::new(),
            false => match sm_core::parse_addresses(&invited) {
                Ok(found) => found,
                Err(_) => {
                    self.problem = Some(sm_core::t!("event.invite.bad_addresses").into());
                    return cx.notify();
                }
            },
        };
        let (attendees, organizer) = match invited.is_empty() {
            true if self.invite.is_some() => {
                (Vec::new(), self.event.organizer.clone().filter(|_| self.event.attendees.is_empty()))
            }
            true => (self.event.attendees.clone(), self.event.organizer.clone()),
            false if self.event.organizer.is_some() => {
                (sm_core::asked(&self.event.attendees, invited), self.event.organizer.clone())
            }
            false => {
                let name = self.mail.upgrade().and_then(|mail| {
                    let configs = &mail.read(cx).configs;
                    configs
                        .iter()
                        .find(|config| config.address == self.address)
                        .and_then(|config| config.sender.clone())
                });
                let me = Mailbox { name: name.unwrap_or_default(), address: self.address.clone() };
                (sm_core::asked(&self.event.attendees, invited), Some(me))
            }
        };
        let chosen = self.calendar.read(cx).selected_index(cx).map_or(0, |index| index.row);
        let event = CalendarEvent {
            attendees,
            organizer,
            calendar: self.calendars.get(chosen).map_or(self.event.calendar.clone(), |calendar| calendar.id.clone()),
            title: self.title.read(cx).value().trim().to_string(),
            location: self.location.read(cx).value().trim().to_string(),
            notes: self.notes.read(cx).value().to_string(),
            start,
            end,
            all_day: self.all_day,
            repeat: self.chosen_repeat(cx),
            every,
            until,
            reminder: {
                let (offered, select) = &self.reminder;
                let chosen = select.read(cx).selected_index(cx).map_or(0, |index| index.row);
                offered.get(chosen).copied().unwrap_or(self.event.reminder)
            },
            show_as: self
                .show_as
                .read(cx)
                .selected_index(cx)
                .map_or(self.event.show_as, |index| ShowAs::ALL[index.row]),
            private: self.private,
            zone: if self.all_day { self.event.zone.clone() } else { self.zone.clone() },
            ..self.event.clone()
        };
        if self.before.as_ref() != Some(&event) {
            let (before, series) = (self.before.clone(), self.series);
            let save = Command::SaveEvent(before, event, series);
            let sent = self.mail.update(cx, |mail, _| mail.send_to(&self.address, save));
            if sent.is_err() {
                self.problem = Some(sm_core::t!("event.main_window_closed").into());
                return cx.notify();
            }
        }
        dialog_window::close(window, cx);
    }
}

fn row(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(LABEL)).flex_none().child(label.into()))
        .child(div().flex_1().min_w_0().child(content))
}

impl EventDialog {
    // Into the place, where Join finds it; after what is there.
    fn add_meeting_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use std::hash::BuildHasher;
        let place = self.location.read(cx).value().trim().to_string();
        if sm_core::meeting_link([place.as_str()]).is_some() {
            return;
        }
        let random = std::collections::hash_map::RandomState::new().hash_one(Local::now().timestamp_nanos_opt());
        let link = sm_core::new_meeting_link(random);
        let place = if place.is_empty() { link } else { format!("{place}, {link}") };
        self.location.update(cx, |input, cx| input.set_value(place, window, cx));
    }
}

impl Render for EventDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let when = |day: &Entity<DatePickerState>, time: &Entity<TimeFieldState>| {
            h_flex()
                .gap_2()
                .child(div().w(px(180.)).child(DatePicker::new(day)))
                .when(!self.all_day, |row| row.child(div().w(px(90.)).child(TimeField::new(time))))
        };
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(row(sm_core::t!("event.field.title"), Input::new(&self.title)))
            // One event of a series stays with it.
            .child(row(
                sm_core::t!("event.field.calendar"),
                Select::new(&self.calendar).disabled(self.repeat.is_none()),
            ))
            .child(row(
                "",
                Checkbox::new("event-all-day")
                    .label(sm_core::t!("event.field.all_day"))
                    .checked(self.all_day)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| this.set_all_day(*checked, cx))),
            ))
            .child(row(sm_core::t!("event.field.start"), when(&self.start_day, &self.start_time)))
            .child(row(sm_core::t!("event.field.end"), when(&self.end_day, &self.end_time)))
            .when(!self.all_day, |dialog| {
                dialog.child(row(sm_core::t!("event.field.zone"), div().w(px(260.)).child(Select::new(&self.zones))))
            })
            .children(self.repeat.as_ref().map(|(_, select)| {
                row(sm_core::t!("event.field.repeat"), div().w(px(180.)).child(Select::new(select)))
            }))
            .when(self.rule_end_shown(cx), |dialog| {
                dialog.child(row(
                    sm_core::t!("event.field.every"),
                    h_flex()
                        .gap_2()
                        .child(div().w(px(56.)).child(Input::new(&self.every)))
                        .child(unit(self.chosen_repeat(cx)))
                        .child(div().w(px(16.)))
                        .child(sm_core::t!("event.field.until"))
                        .child(
                            div().w(px(180.)).child(
                                DatePicker::new(&self.until)
                                    .cleanable(true)
                                    .placeholder(sm_core::t!("event.repeat.no_end")),
                            ),
                        ),
                ))
            })
            .child(row(sm_core::t!("event.field.reminder"), div().w(px(180.)).child(Select::new(&self.reminder.1))))
            .child(row(
                sm_core::t!("event.field.show_as"),
                h_flex().gap_4().child(div().w(px(180.)).child(Select::new(&self.show_as))).child(
                    Checkbox::new("event-private")
                        .label(sm_core::t!("event.field.private"))
                        .checked(self.private)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.private = *checked;
                            cx.notify();
                        })),
                ),
            ))
            .child(row(
                sm_core::t!("event.field.place"),
                h_flex().gap_2().child(div().flex_1().min_w_0().child(Input::new(&self.location))).child(
                    crate::ribbon::sized("meeting-link")
                        .outline()
                        .small()
                        .icon(IconName::Video)
                        .label(sm_core::t!("event.add_meeting_link"))
                        .on_click(cx.listener(|this, _, window, cx| this.add_meeting_link(window, cx))),
                ),
            ))
            .children(self.invite.as_ref().map(|invite| {
                row(
                    sm_core::t!("event.field.invite"),
                    h_flex().gap_2().child(div().flex_1().min_w_0().child(Input::new(invite))).child(
                        crate::ribbon::sized("free-busy")
                            .outline()
                            .small()
                            .icon(IconName::CalendarSearch)
                            .label(sm_core::t!("event.check_availability"))
                            .on_click(cx.listener(|this, _, _, cx| this.ask_free_busy(cx))),
                    ),
                )
            }))
            .children(self.busy_rows(cx))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(div().w(px(LABEL)).flex_none().pt_1().child(sm_core::t!("event.field.notes")))
                    .child(div().flex_1().min_w_0().h(px(140.)).child(Textarea::new(&self.notes).h_full())),
            )
            .children(
                self.problem
                    .clone()
                    .map(|problem| row("", div().text_color(cx.theme().danger).whitespace_normal().child(problem))),
            )
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("event-save")
                            .primary()
                            .label(sm_core::t!("event.save"))
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("event-cancel")
                            .outline()
                            .label(sm_core::t!("event.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
