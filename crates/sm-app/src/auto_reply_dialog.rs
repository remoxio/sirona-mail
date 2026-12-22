use chrono::{DateTime, Local, NaiveDate, TimeZone};

use crate::event_dialog::{kit_date, picked};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::{AutoReply, t};
use sm_engine::Command;

use crate::MailWindow;

const LABEL: f32 = 100.;

impl MailWindow {
    pub fn edit_auto_reply(&mut self, account: usize, parent: &mut Window, cx: &mut Context<Self>) {
        let seen = self.auto_replies.get(&account).map_or(0, |(number, _)| *number);
        self.engine.send(account, Command::AutoReply);
        let (mail, address) = (cx.entity(), self.address(account));
        // Outlook's replies have no subject; Sieve's cannot see the contacts.
        let signs_in = self.engine.signs_in_with(account);
        let (google, microsoft) = (sm_engine::Provider::Google.name(), sm_engine::Provider::Microsoft.name());
        let shown = (signs_in != Some(microsoft), signs_in == Some(google) || signs_in == Some(microsoft));
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| AutoReplyDialog::new(mail, address, seen, shown, window, cx))
        };
        let save = |view: &Entity<AutoReplyDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(t!("auto_reply.title"), size(px(520.), px(500.)), parent, cx, build, save);
    }
}

#[derive(PartialEq)]
enum State {
    Reading,
    Ready,
    Saving,
}

pub struct AutoReplyDialog {
    mail: WeakEntity<MailWindow>,
    address: String,
    // Last answer number handled.
    seen: u64,
    state: State,
    // Keeps fields the dialog doesn't show.
    read: AutoReply,
    on: bool,
    contacts_only: bool,
    first: Entity<DatePickerState>,
    last: Entity<DatePickerState>,
    subject: Entity<InputState>,
    has_subject: bool,
    has_contacts: bool,
    text: Entity<TextareaState>,
    problem: Option<SharedString>,
    _mail: Subscription,
}

fn day(time: i64) -> Option<NaiveDate> {
    DateTime::from_timestamp_millis(time).map(|time| time.with_timezone(&Local).date_naive())
}

fn midnight(day: NaiveDate) -> Option<i64> {
    Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest().map(|time| time.timestamp_millis())
}

impl AutoReplyDialog {
    fn new(
        mail: Entity<MailWindow>,
        address: String,
        seen: u64,
        (has_subject, has_contacts): (bool, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe_in(&mail, window, |this, mail, window, cx| this.heard(&mail, window, cx));
        Self {
            mail: mail.downgrade(),
            address,
            seen,
            state: State::Reading,
            read: AutoReply::default(),
            on: false,
            contacts_only: false,
            first: cx.new(|cx| DatePickerState::new(window, cx)),
            last: cx.new(|cx| DatePickerState::new(window, cx)),
            subject: cx.new(|cx| InputState::new(window, cx)),
            has_subject,
            has_contacts,
            text: cx.new(|cx| TextareaState::new(window, cx)),
            problem: None,
            _mail: subscription,
        }
    }

    fn heard(&mut self, mail: &Entity<MailWindow>, window: &mut Window, cx: &mut Context<Self>) {
        let mail = mail.read(cx);
        let Some((number, answer)) =
            mail.account_of(&self.address).and_then(|account| mail.auto_replies.get(&account)).cloned()
        else {
            return;
        };
        if number == self.seen {
            return;
        }
        self.seen = number;
        match (answer, &self.state) {
            (Ok(_), State::Saving) => return dialog_window::close(window, cx),
            (Ok(reply), _) => self.fill(reply, window, cx),
            (Err(reason), State::Saving) => self.problem = Some(t!("auto_reply.save_failed", reason = reason).into()),
            (Err(reason), _) => self.problem = Some(t!("auto_reply.read_failed", reason = reason).into()),
        }
        self.state = State::Ready;
        cx.notify();
    }

    fn fill(&mut self, reply: AutoReply, window: &mut Window, cx: &mut Context<Self>) {
        (self.on, self.contacts_only) = (reply.on, reply.contacts_only);
        // The end is exclusive.
        let (first, last) = (reply.start.and_then(day), reply.end.and_then(|end| day(end - 1)));
        self.first.update(cx, |picker, cx| picker.set_date(Date::Single(first.map(kit_date)), window, cx));
        self.last.update(cx, |picker, cx| picker.set_date(Date::Single(last.map(kit_date)), window, cx));
        self.subject.update(cx, |input, cx| input.set_value(reply.subject.clone(), window, cx));
        self.text.update(cx, |input, cx| input.set_value(reply.text.clone(), window, cx));
        self.read = reply;
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.state != State::Ready {
            return;
        }
        let (first, last) = (picked(&self.first, cx), picked(&self.last, cx));
        let text = self.text.read(cx).value().trim().to_string();
        self.problem = match (first, last) {
            (Some(first), Some(last)) if last < first => Some(t!("auto_reply.last_before_first").into()),
            _ if self.on && text.is_empty() => Some(t!("auto_reply.no_text").into()),
            _ => None,
        };
        if self.problem.is_some() {
            return cx.notify();
        }
        let reply = AutoReply {
            on: self.on,
            subject: self.subject.read(cx).value().trim().to_string(),
            text,
            contacts_only: self.contacts_only,
            start: first.and_then(midnight),
            end: last.and_then(|last| last.succ_opt()).and_then(midnight),
            ..self.read.clone()
        };
        let sent = self.mail.update(cx, |mail, _| mail.send_to(&self.address, Command::SetAutoReply(reply)));
        match sent {
            Ok(()) => self.state = State::Saving,
            Err(_) => self.problem = Some(t!("auto_reply.main_closed").into()),
        }
        cx.notify();
    }
}

fn row(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(LABEL)).flex_none().child(label.into()))
        .child(div().flex_1().min_w_0().child(content))
}

impl Render for AutoReplyDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let ready = self.state == State::Ready;
        let note = match self.state {
            State::Reading => Some(t!("auto_reply.reading")),
            State::Saving => Some(t!("auto_reply.saving")),
            State::Ready => None,
        };
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(Switch::new("auto-reply-on").label(t!("auto_reply.on")).checked(self.on).disabled(!ready).on_click(
                cx.listener(|this, on: &bool, _, cx| {
                    this.on = *on;
                    cx.notify();
                }),
            ))
            .child(row(
                t!("auto_reply.first_day"),
                DatePicker::new(&self.first).placeholder(t!("auto_reply.first_day.none")).cleanable(true),
            ))
            .child(row(
                t!("auto_reply.last_day"),
                DatePicker::new(&self.last).placeholder(t!("auto_reply.last_day.none")).cleanable(true),
            ))
            .when(self.has_subject, |this| {
                this.child(row(t!("auto_reply.subject"), Input::new(&self.subject).disabled(!ready)))
            })
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(div().w(px(LABEL)).flex_none().pt_1().child(t!("auto_reply.message")))
                    .child(div().flex_1().min_w_0().h(px(140.)).child(Textarea::new(&self.text).h_full())),
            )
            .when(self.has_contacts, |this| {
                this.child(row(
                    "",
                    Checkbox::new("auto-reply-contacts")
                        .label(t!("auto_reply.contacts_only"))
                        .checked(self.contacts_only)
                        .disabled(!ready)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.contacts_only = *checked;
                            cx.notify();
                        })),
                ))
            })
            .children(note.map(|note| row("", div().text_color(muted).child(note))))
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
                        Button::new("auto-reply-save")
                            .primary()
                            .label(t!("auto_reply.save"))
                            .min_w(px(80.))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("auto-reply-cancel")
                            .outline()
                            .label(t!("auto_reply.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
