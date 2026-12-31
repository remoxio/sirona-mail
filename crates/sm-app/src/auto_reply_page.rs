// Automatic replies as the account's server has them, a page of the settings.
use chrono::{DateTime, Local, NaiveTime, TimeZone};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::time_field::{TimeField, TimeFieldState, TimePrecision};
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::{AutoReply, t};
use sm_engine::Command;

use crate::MailWindow;
use crate::account_pages::AccountPage;
use crate::event_dialog::{field_time, kit_date, kit_time, picked};
use crate::rich_field::RichField;

const LABEL: f32 = 80.;

impl MailWindow {
    pub fn edit_auto_reply(&mut self, account: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_account_page(account, AccountPage::AutoReply, window, cx);
    }
}

#[derive(PartialEq)]
enum State {
    Reading,
    // The server takes none, or could not be asked.
    Refused,
    Ready,
    Saving,
    Saved,
}

type Moment = (Entity<DatePickerState>, Entity<TimeFieldState>);

pub struct AutoReplyPage {
    mail: WeakEntity<MailWindow>,
    address: String,
    // Last answer number handled.
    seen: u64,
    state: State,
    // Keeps fields the page doesn't show.
    read: AutoReply,
    on: bool,
    dated: bool,
    outside: bool,
    contacts_only: bool,
    start: Moment,
    end: Moment,
    subject: Entity<InputState>,
    has_subject: bool,
    has_contacts: bool,
    // For the own organisation, where the server keeps two texts.
    inside: Option<Entity<RichField>>,
    text: Option<Entity<RichField>>,
    problem: Option<SharedString>,
    _mail: Subscription,
}

fn moment(window: &mut Window, cx: &mut Context<AutoReplyPage>) -> Moment {
    let day = cx.new(|cx| DatePickerState::new(window, cx));
    let time = cx.new(|cx| TimeFieldState::new(window, cx).precision(TimePrecision::Minute));
    (day, time)
}

fn set(moment: &Moment, at: DateTime<Local>, window: &mut Window, cx: &mut Context<AutoReplyPage>) {
    moment.0.update(cx, |day, cx| day.set_date(Date::Single(Some(kit_date(at.date_naive()))), window, cx));
    moment.1.update(cx, |time, cx| time.set_time(kit_time(at.time()), window, cx));
}

fn chosen(moment: &Moment, cx: &App) -> Option<i64> {
    let at = picked(&moment.0, cx)?.and_time(field_time(&moment.1, cx));
    Local.from_local_datetime(&at).earliest().map(|at| at.timestamp_millis())
}

impl AutoReplyPage {
    pub fn new(mail: &Entity<MailWindow>, address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (seen, signs_in) = mail.update(cx, |mail, _| {
            let Some(account) = mail.account_of(&address) else { return (0, None) };
            mail.engine.send(account, Command::AutoReply);
            (mail.auto_replies.get(&account).map_or(0, |(number, _)| *number), mail.engine.signs_in_with(account))
        });
        // Outlook's replies have no subject; Sieve's cannot see the contacts.
        let (google, microsoft) = (sm_engine::Provider::Google.name(), sm_engine::Provider::Microsoft.name());
        Self {
            mail: mail.downgrade(),
            address,
            seen,
            state: State::Reading,
            read: AutoReply::default(),
            on: false,
            dated: false,
            outside: true,
            contacts_only: false,
            start: moment(window, cx),
            end: moment(window, cx),
            subject: cx.new(|cx| InputState::new(window, cx)),
            has_subject: signs_in != Some(microsoft),
            has_contacts: signs_in == Some(google),
            inside: None,
            text: None,
            problem: None,
            _mail: cx.observe_in(mail, window, |this, mail, window, cx| this.heard(&mail, window, cx)),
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
        let saving = self.state == State::Saving;
        self.state = match answer {
            Ok(_) if saving => State::Saved,
            Ok(reply) => {
                self.fill(reply, window, cx);
                State::Ready
            }
            Err(reason) if saving => {
                self.problem = Some(t!("auto_reply.save_failed", reason = reason).into());
                State::Ready
            }
            Err(reason) => {
                self.problem = Some(t!("auto_reply.read_failed", reason = reason).into());
                State::Refused
            }
        };
        cx.notify();
    }

    fn fill(&mut self, reply: AutoReply, window: &mut Window, cx: &mut Context<Self>) {
        (self.on, self.contacts_only, self.outside) = (reply.on, reply.contacts_only, !reply.domain_only);
        self.dated = reply.start.or(reply.end).is_some();
        // Two texts, and no subject, is Exchange, in the cloud or not.
        if reply.inside.is_some() {
            (self.has_subject, self.has_contacts) = (false, true);
        }
        let tomorrow = (Local::now().date_naive() + chrono::Days::new(1))
            .and_time(NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default());
        let first = Local.from_local_datetime(&tomorrow).earliest().unwrap_or_else(Local::now);
        let local = |ms: i64| DateTime::from_timestamp_millis(ms).map(|at| at.with_timezone(&Local));
        let start = reply.start.and_then(local).unwrap_or(first);
        set(&self.start, start, window, cx);
        set(&self.end, reply.end.and_then(local).unwrap_or(start + chrono::Days::new(7)), window, cx);
        self.subject.update(cx, |input, cx| input.set_value(reply.subject.clone(), window, cx));
        self.inside = reply.inside.clone().map(|inside| cx.new(|_| RichField::new(inside, px(120.))));
        self.text = Some(cx.new(|_| RichField::new(reply.page(), px(120.))));
        self.read = reply;
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(outside) = self.text.clone().filter(|_| matches!(self.state, State::Ready | State::Saved)) else {
            return;
        };
        let this = cx.entity();
        let inside = self.inside.clone();
        outside.update(cx, |field, cx| {
            field.read(window, cx, move |html, text, window, cx| match inside {
                Some(inside) => inside.update(cx, |field, cx| {
                    field.read(window, cx, move |inside, told, _, cx| {
                        this.update(cx, |this, cx| this.send((html, text), Some((inside, told)), cx))
                    })
                }),
                None => this.update(cx, |this, cx| this.send((html, text), None, cx)),
            })
        });
    }

    fn send(&mut self, outside: (String, String), inside: Option<(String, String)>, cx: &mut Context<Self>) {
        let (start, end) = match self.dated {
            true => (chosen(&self.start, cx), chosen(&self.end, cx)),
            false => (None, None),
        };
        let empty = |text: &String, html: &String| text.trim().is_empty() && !html.contains("<img");
        let untold = match &inside {
            Some((html, text)) => empty(text, html),
            None => empty(&outside.1, &outside.0),
        };
        self.problem = match (start, end) {
            (Some(start), Some(end)) if end <= start => Some(t!("auto_reply.last_before_first").into()),
            _ if self.on && untold => Some(t!("auto_reply.no_text").into()),
            _ => None,
        };
        if self.problem.is_some() {
            return cx.notify();
        }
        let reply = AutoReply {
            on: self.on,
            subject: self.subject.read(cx).value().trim().to_string(),
            text: outside.1.trim().to_string(),
            html: sm_core::rich::message_html(&outside.0, &sm_core::rich::Font::default()).unwrap_or_default(),
            inside: inside.map(|(html, _)| html),
            contacts_only: self.contacts_only,
            domain_only: if self.read.inside.is_some() { !self.outside } else { self.read.domain_only },
            start,
            end,
        };
        let sent = self.mail.update(cx, |mail, _| mail.send_to(&self.address, Command::SetAutoReply(reply)));
        match sent {
            Ok(()) => self.state = State::Saving,
            Err(_) => self.problem = Some(t!("auto_reply.main_closed").into()),
        }
        cx.notify();
    }

    fn when(&self, label: String, (day, time): &Moment) -> Div {
        h_flex()
            .gap_3()
            .child(div().w(px(LABEL)).flex_none().child(label))
            .child(div().w(px(180.)).child(DatePicker::new(day).disabled(!self.dated)))
            .child(div().w(px(110.)).child(TimeField::new(time).disabled(!self.dated)))
    }
}

impl Render for AutoReplyPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let problem = self.problem.clone().map(|text| div().text_color(danger).whitespace_normal().child(text));
        let note = match self.state {
            State::Reading => Some(t!("auto_reply.reading")),
            State::Saving => Some(t!("auto_reply.saving")),
            State::Saved => Some(t!("auto_reply.saved")),
            State::Ready | State::Refused => None,
        };
        let note = note.map(|note| div().text_color(muted).child(note));
        if matches!(self.state, State::Reading | State::Refused) {
            return v_flex().gap_3().children(note).children(problem);
        }
        let check = |id: &'static str, label: String, on: bool, field: fn(&mut Self) -> &mut bool| {
            Checkbox::new(id).label(label).checked(on).on_click(cx.listener(move |this, on: &bool, _, cx| {
                *field(this) = *on;
                cx.notify();
            }))
        };
        let contacts = || {
            check("auto-reply-contacts", t!("auto_reply.contacts_only"), self.contacts_only, |this| {
                &mut this.contacts_only
            })
        };
        let two = self.inside.is_some();
        v_flex()
            .gap_3()
            .child(Switch::new("auto-reply-on").label(t!("auto_reply.on")).checked(self.on).on_click(cx.listener(
                |this, on: &bool, _, cx| {
                    this.on = *on;
                    cx.notify();
                },
            )))
            .child(check("auto-reply-dated", t!("auto_reply.dated"), self.dated, |this| &mut this.dated))
            .child(self.when(t!("auto_reply.start"), &self.start))
            .child(self.when(t!("auto_reply.end"), &self.end))
            .when(self.has_subject, |page| {
                page.child(
                    h_flex()
                        .gap_3()
                        .child(div().w(px(LABEL)).flex_none().child(t!("auto_reply.subject")))
                        .child(div().flex_1().child(Input::new(&self.subject))),
                )
            })
            .children(self.inside.clone().map(|inside| v_flex().gap_2().child(t!("auto_reply.inside")).child(inside)))
            .when(two, |page| {
                page.child(check("auto-reply-outside", t!("auto_reply.outside"), self.outside, |this| {
                    &mut this.outside
                }))
            })
            .when(!two || self.outside, |page| {
                page.when(self.has_contacts, |page| page.child(contacts())).children(self.text.clone())
            })
            .children(problem)
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Button::new("auto-reply-save")
                            .primary()
                            .label(t!("auto_reply.save"))
                            .min_w(px(80.))
                            .disabled(self.state == State::Saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .children(note),
            )
    }
}
