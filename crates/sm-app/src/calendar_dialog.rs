use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{Button, ButtonVariants};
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

// Google's public holiday calendars, by the names in their links (those that answer).
const HOLIDAYS: [(&str, &str); 37] = [
    ("Australia", "australian"),
    ("Austria", "austrian"),
    ("Brazil", "brazilian"),
    ("Bulgaria", "bulgarian"),
    ("Canada", "canadian"),
    ("China", "china"),
    ("Croatia", "croatian"),
    ("Czechia", "czech"),
    ("Denmark", "danish"),
    ("Finland", "finnish"),
    ("France", "french"),
    ("Germany", "german"),
    ("Greece", "greek"),
    ("Hungary", "hungarian"),
    ("India", "indian"),
    ("Ireland", "irish"),
    ("Italy", "italian"),
    ("Japan", "japanese"),
    ("Latvia", "latvian"),
    ("Lithuania", "lithuanian"),
    ("Mexico", "mexican"),
    ("Netherlands", "dutch"),
    ("New Zealand", "new_zealand"),
    ("Norway", "norwegian"),
    ("Poland", "polish"),
    ("Portugal", "portuguese"),
    ("Romania", "romanian"),
    ("Russia", "russian"),
    ("Slovakia", "slovak"),
    ("Slovenia", "slovenian"),
    ("Spain", "spain"),
    ("Sweden", "swedish"),
    ("Switzerland", "ch"),
    ("Turkey", "turkish"),
    ("Ukraine", "ukrainian"),
    ("United Kingdom", "uk"),
    ("United States", "usa"),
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
        let (account, mail, home) = (self.selected.0, cx.weak_entity(), Main::of(parent));
        let title = match (adding, &before) {
            (_, Some(_)) => "Edit calendar",
            (Adding::Calendar, None) => "New calendar",
            (Adding::Link, None) => "Subscribe to a calendar",
            (Adding::Holidays, None) => "Add holidays",
        };
        let height = if adding == Adding::Calendar || before.is_some() { 220. } else { 270. };
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| CalendarDialog::new(mail, home, account, adding, before, window, cx))
        };
        let save = |view: &Entity<CalendarDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title.into(), size(px(460.), px(height)), parent, cx, build, save);
    }

    pub fn ask_delete_calendar(&mut self, calendar: Calendar, parent: &mut Window, cx: &mut Context<Self>) {
        let (account, mail) = (self.selected.0, cx.weak_entity());
        if let Some(link) = subscribed_link(&calendar).map(str::to_string) {
            let title = format!("Unsubscribe from {}?", calendar.name);
            let text = "Its events leave this account's calendar. Nothing changes where it comes from.".to_string();
            return dialog_window::question(title, text, "Unsubscribe".into(), true, parent, cx, move |window, cx| {
                let link = link.clone();
                let _ = mail.update(cx, |mail, cx| mail.change_subscription(account, &link, None, window, cx));
            });
        }
        let title = format!("Delete {}?", calendar.name);
        let text = "The calendar and all its events are deleted on the server.".to_string();
        dialog_window::question(title, text, "Delete".into(), true, parent, cx, move |_, cx| {
            let calendar = calendar.clone();
            let _ = mail.update(cx, |mail, _| mail.engine.send(account, Command::DeleteCalendar(calendar)));
        });
    }

    // Kept with the account in accounts.toml; the accounts start again to fetch it.
    fn change_subscription(
        &mut self,
        account: usize,
        link: &str,
        change: Option<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = &self.accounts[account].address;
        let Some(at) = self.configs.iter().position(|config| &config.address == address) else {
            let note = Notification::warning("The sample accounts keep no subscriptions. Add your own account first.");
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
    account: usize,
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
        account: usize,
        adding: Adding,
        before: Option<Calendar>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let placeholder = if adding == Adding::Calendar { "Name" } else { "Name (the calendar's own if empty)" };
            let mut input = InputState::new(window, cx).placeholder(placeholder);
            if let Some(before) = &before {
                input.set_value(before.name.clone(), window, cx);
            }
            input
        });
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("https://… or webcal://…"));
        let countries: Vec<SharedString> = holidays().map(|(country, _)| country.into()).collect();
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
            account,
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
            self.problem = Some("Give it a name.".into());
            return cx.notify();
        }
        let (account, color) = (self.account, self.color);
        let calendar = Calendar { name: name.clone(), color, ..before.clone() };
        if calendar != before {
            match subscribed_link(&before).map(str::to_string) {
                Some(url) => {
                    let mail = self.mail.clone();
                    self.home.run(cx, move |window, cx| {
                        let change = Subscription { name, url: url.clone(), color };
                        let _ = mail
                            .update(cx, |mail, cx| mail.change_subscription(account, &url, Some(change), window, cx));
                    });
                }
                None => {
                    let save = Command::SaveCalendar(Some(before), calendar);
                    let _ = self.mail.update(cx, |mail, _| mail.engine.send(account, save));
                }
            }
        }
        dialog_window::close(window, cx);
    }

    fn add_calendar(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if name.is_empty() {
            self.problem = Some("Give it a name.".into());
            return cx.notify();
        }
        let calendar = Calendar { id: String::new(), name, color: self.color, writable: true };
        let (account, save) = (self.account, Command::SaveCalendar(None, calendar));
        let _ = self.mail.update(cx, |mail, _| mail.engine.send(account, save));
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
            self.problem = Some("Paste the calendar's link.".into());
            return cx.notify();
        }
        let (account, me) = (self.account, cx.weak_entity());
        let sent = self.mail.update(cx, |mail, _| {
            mail.subscribing = Some(me);
            mail.engine.send(account, Command::CheckFeed(link.clone()));
        });
        if sent.is_err() {
            return;
        }
        self.checking = Some(link);
        self.problem = Some("Checking the link…".into());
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
                self.problem = Some(format!("The link didn't give a calendar: {problem}").into());
                return cx.notify();
            }
        };
        let typed = self.name.read(cx).value().trim().to_string();
        let chosen = self.country.read(cx).selected_index(cx).map_or(0, |index| index.row);
        let fallback = match self.adding {
            Adding::Holidays => holidays().nth(chosen).map(|(country, _)| format!("Holidays in {country}")),
            _ => own_name.or_else(|| link.split("//").nth(1)?.split('/').next().map(str::to_string)),
        };
        let name = Some(typed).filter(|typed| !typed.is_empty()).or(fallback).unwrap_or_else(|| "Subscribed".into());
        let (mail, account, color) = (self.mail.clone(), self.account, self.color);
        self.home.run(cx, move |window, cx| {
            let change = Subscription { name, url: link.clone(), color };
            let _ = mail.update(cx, |mail, cx| mail.change_subscription(account, &link, Some(change), window, cx));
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

fn row(label: &'static str, content: impl IntoElement) -> Div {
    h_flex().gap_3().child(div().w(px(60.)).flex_none().child(label)).child(div().flex_1().min_w_0().child(content))
}

impl Render for CalendarDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let new = self.before.is_none();
        let label = match self.adding {
            _ if !new => "Save",
            Adding::Calendar => "Save",
            Adding::Link | Adding::Holidays => "Subscribe",
        };
        let muted = cx.theme().muted_foreground;
        let problem_color = if self.checking.is_some() { muted } else { cx.theme().danger };
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .children((new && self.adding == Adding::Link).then(|| row("Link", Input::new(&self.link))))
            .children((new && self.adding == Adding::Holidays).then(|| row("Country", Select::new(&self.country))))
            .child(row("Name", Input::new(&self.name)))
            .child(row("Colour", self.swatches(cx)))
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
                        Button::new("calendar-save")
                            .primary()
                            .label(label)
                            .min_w(px(80.))
                            .loading(self.checking.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("calendar-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
