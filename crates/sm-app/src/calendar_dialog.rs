use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, IndexPath, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use sm_core::{CALENDAR_COLORS, Calendar};
use sm_engine::{Command, SUBSCRIBED, Subscription};

use crate::MailWindow;

// Google's public holiday calendars: the country's key and the name in their links (those that answer).
const HOLIDAYS: [(&str, &str); 37] = [
    ("calendar.country.australia", "australian"),
    ("calendar.country.austria", "austrian"),
    ("calendar.country.brazil", "brazilian"),
    ("calendar.country.bulgaria", "bulgarian"),
    ("calendar.country.canada", "canadian"),
    ("calendar.country.china", "china"),
    ("calendar.country.croatia", "croatian"),
    ("calendar.country.czechia", "czech"),
    ("calendar.country.denmark", "danish"),
    ("calendar.country.finland", "finnish"),
    ("calendar.country.france", "french"),
    ("calendar.country.germany", "german"),
    ("calendar.country.greece", "greek"),
    ("calendar.country.hungary", "hungarian"),
    ("calendar.country.india", "indian"),
    ("calendar.country.ireland", "irish"),
    ("calendar.country.italy", "italian"),
    ("calendar.country.japan", "japanese"),
    ("calendar.country.latvia", "latvian"),
    ("calendar.country.lithuania", "lithuanian"),
    ("calendar.country.mexico", "mexican"),
    ("calendar.country.netherlands", "dutch"),
    ("calendar.country.new_zealand", "new_zealand"),
    ("calendar.country.norway", "norwegian"),
    ("calendar.country.poland", "polish"),
    ("calendar.country.portugal", "portuguese"),
    ("calendar.country.romania", "romanian"),
    ("calendar.country.russia", "russian"),
    ("calendar.country.slovakia", "slovak"),
    ("calendar.country.slovenia", "slovenian"),
    ("calendar.country.spain", "spain"),
    ("calendar.country.sweden", "swedish"),
    ("calendar.country.switzerland", "ch"),
    ("calendar.country.turkey", "turkish"),
    ("calendar.country.ukraine", "ukrainian"),
    ("calendar.country.united_kingdom", "uk"),
    ("calendar.country.united_states", "usa"),
];

fn holidays() -> impl Iterator<Item = (&'static str, &'static str)> {
    HOLIDAYS.into_iter()
}

fn holiday_link(name: &str) -> String {
    format!(
        "https://calendar.google.com/calendar/ical/en.{name}%23holiday%40group.v.calendar.google.com/public/basic.ics"
    )
}

fn subscribed_link(calendar: &Calendar) -> Option<&str> {
    calendar.id.strip_prefix(SUBSCRIBED)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Adding {
    Calendar,
    Link,
    Holidays,
}

impl MailWindow {
    // A new calendar, link or holidays; or with `before`, its name and colour.
    pub fn edit_calendar(
        &mut self,
        adding: Adding,
        before: Option<Calendar>,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (account, mail, home) = (self.address(self.selected.0), cx.weak_entity(), Main::of(parent));
        let title = match (adding, &before) {
            (_, Some(_)) => sm_core::t!("calendar.dialog.edit"),
            (Adding::Calendar, None) => sm_core::t!("calendar.dialog.new"),
            (Adding::Link, None) => sm_core::t!("calendar.dialog.subscribe"),
            (Adding::Holidays, None) => sm_core::t!("calendar.dialog.holidays"),
        };
        let height = if adding == Adding::Calendar || before.is_some() { 220. } else { 270. };
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| CalendarDialog::new(mail, home, account, adding, before, window, cx))
        };
        let save = |view: &Entity<CalendarDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title, size(px(460.), px(height)), parent, cx, build, save);
    }

    pub fn ask_delete_calendar(&mut self, calendar: Calendar, parent: &mut Window, cx: &mut Context<Self>) {
        let (account, mail) = (self.address(self.selected.0), cx.weak_entity());
        if let Some(link) = subscribed_link(&calendar).map(str::to_string) {
            let title = sm_core::t!("calendar.unsubscribe.title", name = calendar.name);
            let text = sm_core::t!("calendar.unsubscribe.text");
            return dialog_window::question(
                title,
                text,
                sm_core::t!("calendar.unsubscribe.button"),
                true,
                parent,
                cx,
                move |window, cx| {
                    let link = link.clone();
                    let _ = mail.update(cx, |mail, cx| mail.change_subscription(&account, &link, None, window, cx));
                },
            );
        }
        let title = sm_core::t!("calendar.delete.title", name = calendar.name);
        let text = sm_core::t!("calendar.delete.text");
        dialog_window::question(title, text, sm_core::t!("calendar.delete.button"), true, parent, cx, move |_, cx| {
            let calendar = calendar.clone();
            let _ = mail.update(cx, |mail, _| mail.send_to(&account, Command::DeleteCalendar(calendar)));
        });
    }

    // Kept with the account in accounts.toml; the accounts start again to fetch it.
    fn change_subscription(
        &mut self,
        address: &str,
        link: &str,
        change: Option<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.configs.iter().position(|config| config.address == address) else {
            let note = Notification::warning(sm_core::t!("calendar.subscribe.sample_account"));
            return window.push_notification(note, cx);
        };
        let mut config = self.configs[at].clone();
        let found = config.subscriptions.iter().position(|subscription| subscription.url == link);
        match (found, change) {
            (Some(found), Some(change)) => config.subscriptions[found] = change,
            (Some(found), None) => _ = config.subscriptions.remove(found),
            (None, Some(change)) => config.subscriptions.push(change),
            (None, None) => return,
        }
        let saved = sm_engine::put_account(&self.profile, &config).map(|()| self.configs[at] = config);
        self.changed(saved, window, cx);
    }

    pub fn feed_checked(&mut self, link: String, result: Result<Option<String>, String>, cx: &mut Context<Self>) {
        if let Some(dialog) = self.subscribing.as_ref().and_then(WeakEntity::upgrade) {
            dialog.update(cx, |dialog, cx| dialog.checked(link, result, cx));
        }
    }
}

pub struct CalendarDialog {
    mail: WeakEntity<MailWindow>,
    home: Main,
    own: AnyWindowHandle,
    address: String,
    adding: Adding,
    before: Option<Calendar>,
    link: Entity<InputState>,
    country: Entity<SelectState<Vec<SharedString>>>,
    name: Entity<InputState>,
    color: Option<u32>,
    // The link being checked.
    checking: Option<String>,
    problem: Option<SharedString>,
    _subscriptions: Vec<gpui_kit::Subscription>,
}

impl CalendarDialog {
    fn new(
        mail: WeakEntity<MailWindow>,
        home: Main,
        address: String,
        adding: Adding,
        before: Option<Calendar>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let placeholder = match adding == Adding::Calendar {
                true => sm_core::t!("calendar.dialog.name"),
                false => sm_core::t!("calendar.dialog.name_or_own"),
            };
            let mut input = InputState::new(window, cx).placeholder(placeholder);
            if let Some(before) = &before {
                input.set_value(before.name.clone(), window, cx);
            }
            input
        });
        let link =
            cx.new(|cx| InputState::new(window, cx).placeholder(sm_core::t!("calendar.dialog.link_placeholder")));
        let countries: Vec<SharedString> = holidays().map(|(country, _)| sm_core::l10n::tr(country).into()).collect();
        let country = cx.new(|cx| SelectState::new(countries, Some(IndexPath::new(0)), window, cx));
        let first = if adding == Adding::Link && before.is_none() { &link } else { &name };
        first.update(cx, |input, cx| input.focus(window, cx));
        let enter = |this: &mut Self,
                     _: &Entity<InputState>,
                     event: &InputEvent,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save(window, cx);
            }
        };
        let _subscriptions = vec![cx.subscribe_in(&name, window, enter), cx.subscribe_in(&link, window, enter)];
        let color = before.as_ref().map_or(Some(CALENDAR_COLORS[0].1), |before| before.color);
        let own = window.window_handle();
        let problem = None;
        Self {
            mail,
            home,
            own,
            address,
            adding,
            before,
            link,
            country,
            name,
            color,
            checking: None,
            problem,
            _subscriptions,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        let name = self.name.read(cx).value().trim().to_string();
        let Some(before) = self.before.clone() else {
            return match self.adding {
                Adding::Calendar => self.add_calendar(name, window, cx),
                Adding::Link | Adding::Holidays => self.check(cx),
            };
        };
        if name.is_empty() {
            self.problem = Some(sm_core::t!("calendar.dialog.no_name").into());
            return cx.notify();
        }
        let (account, color) = (self.address.clone(), self.color);
        let calendar = Calendar { name: name.clone(), color, ..before.clone() };
        if calendar != before {
            match subscribed_link(&before).map(str::to_string) {
                Some(url) => {
                    let mail = self.mail.clone();
                    self.home.run(cx, move |window, cx| {
                        let change = Subscription { name, url: url.clone(), color };
                        let _ = mail
                            .update(cx, |mail, cx| mail.change_subscription(&account, &url, Some(change), window, cx));
                    });
                }
                None => {
                    let save = Command::SaveCalendar(Some(before), calendar);
                    let _ = self.mail.update(cx, |mail, _| mail.send_to(&account, save));
                }
            }
        }
        dialog_window::close(window, cx);
    }

    fn add_calendar(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if name.is_empty() {
            self.problem = Some(sm_core::t!("calendar.dialog.no_name").into());
            return cx.notify();
        }
        let calendar = Calendar { id: String::new(), name, color: self.color, writable: true };
        let (account, save) = (self.address.clone(), Command::SaveCalendar(None, calendar));
        let _ = self.mail.update(cx, |mail, _| mail.send_to(&account, save));
        dialog_window::close(window, cx);
    }

    // The link is tried first, through the account's calendar worker; `checked` takes the answer.
    fn check(&mut self, cx: &mut Context<Self>) {
        let link = match self.adding {
            Adding::Holidays => {
                let chosen = self.country.read(cx).selected_index(cx).map_or(0, |index| index.row);
                holidays().nth(chosen).map(|(_, name)| holiday_link(name)).unwrap_or_default()
            }
            _ => self.link.read(cx).value().trim().to_string(),
        };
        if link.is_empty() {
            self.problem = Some(sm_core::t!("calendar.dialog.no_link").into());
            return cx.notify();
        }
        let (account, me) = (self.address.clone(), cx.weak_entity());
        let sent = self.mail.update(cx, |mail, _| {
            mail.subscribing = Some(me);
            mail.send_to(&account, Command::CheckFeed(link.clone()));
        });
        if sent.is_err() {
            return;
        }
        self.checking = Some(link);
        self.problem = Some(sm_core::t!("calendar.dialog.checking").into());
        cx.notify();
    }

    fn checked(&mut self, link: String, result: Result<Option<String>, String>, cx: &mut Context<Self>) {
        if self.checking.as_deref() != Some(link.as_str()) {
            return;
        }
        self.checking = None;
        let own_name = match result {
            Ok(own_name) => own_name,
            Err(problem) => {
                self.problem = Some(sm_core::t!("calendar.dialog.not_a_calendar", reason = problem).into());
                return cx.notify();
            }
        };
        let typed = self.name.read(cx).value().trim().to_string();
        let chosen = self.country.read(cx).selected_index(cx).map_or(0, |index| index.row);
        let fallback = match self.adding {
            Adding::Holidays => holidays()
                .nth(chosen)
                .map(|(country, _)| sm_core::t!("calendar.holidays.name", country = sm_core::l10n::tr(country))),
            _ => own_name.or_else(|| link.split("//").nth(1)?.split('/').next().map(str::to_string)),
        };
        let name = Some(typed)
            .filter(|typed| !typed.is_empty())
            .or(fallback)
            .unwrap_or_else(|| sm_core::t!("calendar.subscribed"));
        let (mail, account, color) = (self.mail.clone(), self.address.clone(), self.color);
        self.home.run(cx, move |window, cx| {
            let change = Subscription { name, url: link.clone(), color };
            let _ = mail.update(cx, |mail, cx| mail.change_subscription(&account, &link, Some(change), window, cx));
        });
        let _ = self.own.update(cx, |_, window, cx| dialog_window::close(window, cx));
    }

    fn swatches(&self, cx: &Context<Self>) -> impl IntoElement {
        let ring = cx.theme().foreground;
        h_flex().gap_1().children(CALENDAR_COLORS.iter().enumerate().map(|(at, &(_, color))| {
            div()
                .id(("calendar-color", at))
                .size(px(28.))
                .p(px(2.))
                .rounded_full()
                .border_2()
                .border_color(if self.color == Some(color) { ring } else { transparent_black() })
                .cursor_pointer()
                .child(div().size_full().rounded_full().bg(rgb(color)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = Some(color);
                    cx.notify();
                }))
        }))
    }
}

fn row(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(60.)).flex_none().child(label.into()))
        .child(div().flex_1().min_w_0().child(content))
}

impl Render for CalendarDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let new = self.before.is_none();
        let label = match self.adding {
            _ if !new => sm_core::t!("calendar.dialog.save"),
            Adding::Calendar => sm_core::t!("calendar.dialog.save"),
            Adding::Link | Adding::Holidays => sm_core::t!("calendar.dialog.subscribe_button"),
        };
        let muted = cx.theme().muted_foreground;
        let problem_color = if self.checking.is_some() { muted } else { cx.theme().danger };
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .children(
                (new && self.adding == Adding::Link)
                    .then(|| row(sm_core::t!("calendar.dialog.link"), Input::new(&self.link))),
            )
            .children(
                (new && self.adding == Adding::Holidays)
                    .then(|| row(sm_core::t!("calendar.dialog.country"), Select::new(&self.country))),
            )
            .child(row(sm_core::t!("calendar.dialog.name"), Input::new(&self.name)))
            .child(row(sm_core::t!("calendar.dialog.colour"), self.swatches(cx)))
            .children(
                self.problem
                    .clone()
                    .map(|problem| row("", div().text_color(problem_color).whitespace_normal().child(problem))),
            )
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("calendar-save")
                            .primary()
                            .label(label)
                            .min_w(px(80.))
                            .loading(self.checking.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("calendar-cancel")
                            .outline()
                            .label(sm_core::t!("calendar.dialog.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
