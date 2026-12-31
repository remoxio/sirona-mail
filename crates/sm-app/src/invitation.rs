// Meeting mail (iMIP): the event and Accept / Tentative / Decline; a cancellation's Remove.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::{Mailbox, Outgoing, Reply, Standing, ics_uid};
use sm_engine::{Command, Invitation};

use crate::html_view::HtmlHost;
use crate::{MailWindow, calendar_view};

// The reply, its button's id and label key, and its word for the messages' selects.
const ANSWERS: [(Reply, &str, &str, &str); 3] = [
    (Reply::Accepted, "Accept", "invitation.accept", "accepted"),
    (Reply::Tentative, "Tentative", "invitation.tentative", "tentative"),
    (Reply::Declined, "Decline", "invitation.decline", "declined"),
];

fn said(answer: Reply) -> &'static str {
    ANSWERS.iter().find(|(known, ..)| *known == answer).map_or("other", |(.., said)| said)
}

impl MailWindow {
    // Mailed from the account to everyone invited, as the calendar server does not.
    pub fn invite(&mut self, account: usize, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.events.retain(|(at, ..), _| *at != account);
        if account == self.selected.0 {
            self.load(true);
        }
        let Some(invitation) = sm_engine::invitation(&text) else { return };
        let event = invitation.event;
        let me = self.me(account);
        // Only the organizer tells everyone; an attendee's own copy changes quietly.
        if event.organizer.as_ref().is_some_and(|organizer| !organizer.address.eq_ignore_ascii_case(&me.address)) {
            return;
        }
        let who = if me.name.is_empty() { me.address.clone() } else { me.name.clone() };
        let (title, when) = (event.title.clone(), calendar_view::when(&event));
        let revised =
            text.lines().find_map(|line| line.strip_prefix("SEQUENCE:")?.trim().parse::<u32>().ok()).unwrap_or(0) > 0;
        let (subject, body) = match (invitation.method.as_str(), revised) {
            ("CANCEL", _) => (
                sm_core::t!("invitation.mail.cancel.subject", title = title),
                sm_core::t!("invitation.mail.cancel.text", who = who, title = title, when = when),
            ),
            (_, true) => (
                sm_core::t!("invitation.mail.update.subject", title = title),
                sm_core::t!("invitation.mail.update.text", who = who, title = title, when = when),
            ),
            _ => (
                sm_core::t!("invitation.mail.subject", title = title),
                sm_core::t!("invitation.mail.text", who = who, title = title, when = when),
            ),
        };
        let invitation = Outgoing {
            from: me,
            to: event.attendees.iter().map(|attendee| attendee.mailbox.clone()).collect(),
            subject,
            text: body,
            calendar: Some(text),
            ..Outgoing::default()
        };
        self.composed += 1;
        self.engine.send(account, Command::Send(self.composed, invitation));
        window.push_notification(Notification::info(sm_core::t!("invitation.sent")), cx);
    }

    pub fn me(&self, account: usize) -> Mailbox {
        let address = self.accounts[account].address.clone();
        let config = self.configs.iter().find(|config| config.address == address);
        let name = config.and_then(|config| config.sender.clone()).unwrap_or_default();
        Mailbox { name, address }
    }

    fn invitation_key(&self, account: usize, uid: String) -> (String, String) {
        (self.accounts[account].address.clone(), uid)
    }

    // Each time an invitation is opened: it may have been answered elsewhere.
    pub fn ask_standing(&mut self) {
        let key = self.open_key();
        if key == self.standing_of {
            return;
        }
        self.standing_of = key.clone();
        let Some((account, folder, id)) = key else { return };
        let body = self.bodies.get(&(account, folder, id.clone()));
        let Some(text) = body.and_then(|body| body.invitation.clone()) else { return };
        if sm_engine::invitation(&text).is_some_and(|found| found.method == "REQUEST") {
            let me = self.me(account);
            self.engine.send(account, Command::Standing(text, id, me));
        }
    }

    pub fn stands(&mut self, account: usize, text: &str, standing: Option<Standing>) {
        let (Some(uid), Some(standing)) = (ics_uid(text), standing) else { return };
        let key = self.invitation_key(account, uid);
        // An answer on its way is newer.
        if self.answers.get(&key).is_some_and(|(_, done)| !done) {
            return;
        }
        match standing.answer {
            Reply::Waiting => self.answers.remove(&key),
            answer => self.answers.insert(key.clone(), (Some(answer), true)),
        };
        self.standings.insert(key, standing);
    }

    pub fn invitation_card(&self, account: usize, text: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Invitation { method, uid, event } = sm_engine::invitation(text)?;
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let place = Some(event.location.clone()).filter(|place| !place.is_empty());
        let organizer = event.organizer.as_ref().map(|organizer| match organizer.name.is_empty() {
            true => organizer.address.clone(),
            false => organizer.name.clone(),
        });
        let key = self.invitation_key(account, uid);
        let state = self.answers.get(&key).copied();
        let standing = self.standings.get(&key);
        let line = |text: String| div().text_xs().text_color(muted).child(text);
        let mut actions = h_flex().gap_2().flex_wrap();
        let note = match method.as_str() {
            "REQUEST" => {
                for (answer, id, label, _) in ANSWERS {
                    let text = text.to_string();
                    let chosen = state.is_some_and(|(given, _)| given == Some(answer));
                    let button = crate::ribbon::sized(id)
                        .small()
                        .label(sm_core::l10n::tr(label))
                        .disabled(state.is_some_and(|(_, done)| !done));
                    let button = if chosen { button.primary() } else { button.outline() };
                    actions = actions.child(button.on_click(cx.listener(move |this, _, _, cx| {
                        this.answer_invitation(account, text.clone(), Some(answer), cx)
                    })));
                }
                match state {
                    Some((Some(answer), true)) => {
                        let told = sm_core::t!("invitation.you_answered", answer = said(answer));
                        let at = standing.and_then(|standing| chrono::DateTime::from_timestamp(standing.at?, 0));
                        Some(match at.map(|at| at.with_timezone(&chrono::Local).naive_local()) {
                            Some(at) => format!("{told} {}", sm_core::dates::at(at, &sm_core::t!("reading.date"))),
                            None => told,
                        })
                    }
                    Some((_, false)) => Some(sm_core::t!("invitation.answering")),
                    _ => None,
                }
            }
            "CANCEL" => {
                let text = text.to_string();
                let done = state.is_some_and(|(_, done)| done);
                actions = actions.child(
                    crate::ribbon::sized("invitation-remove")
                        .small()
                        .outline()
                        .label(sm_core::t!("invitation.remove"))
                        .disabled(state.is_some())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.answer_invitation(account, text.clone(), None, cx)),
                        ),
                );
                Some(if done { sm_core::t!("invitation.removed") } else { sm_core::t!("invitation.cancelled") })
            }
            "REPLY" => event.attendees.first().map(|attendee| {
                let who = match attendee.mailbox.name.is_empty() {
                    true => attendee.mailbox.address.clone(),
                    false => attendee.mailbox.name.clone(),
                };
                sm_core::t!("invitation.they_answered", who = who, answer = said(attendee.reply))
            }),
            _ => None,
        };
        let title = if event.title.is_empty() { sm_core::t!("event.no_title") } else { event.title.clone() };
        Some(
            h_flex()
                .items_start()
                .gap_3()
                .p_3()
                .border_1()
                .border_color(border)
                .rounded(px(6.))
                .child(Icon::new(IconName::Calendar).text_color(muted))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(div().text_sm().font_semibold().child(title))
                        .child(line(calendar_view::when(&event)))
                        .children(place.map(line))
                        .children(
                            organizer
                                .filter(|_| method != "REPLY")
                                .map(|who| line(sm_core::t!("invitation.organizer", who = who))),
                        )
                        .children(standing.and_then(|standing| others(standing, muted)))
                        .children(note.map(|note| div().pt_1().text_sm().child(note)))
                        .when(method == "REQUEST" || method == "CANCEL", |card| {
                            card.child(div().pt_1().child(actions))
                        }),
                )
                .into_any_element(),
        )
    }

    fn answer_invitation(&mut self, account: usize, text: String, answer: Option<Reply>, cx: &mut Context<Self>) {
        let Some(uid) = ics_uid(&text) else { return };
        let key = self.invitation_key(account, uid);
        self.answers.insert(key, (answer, false));
        let me = self.me(account);
        self.engine.send(account, Command::AnswerInvitation(text, answer, me));
        cx.notify();
    }

    pub fn answered(
        &mut self,
        account: usize,
        text: String,
        answer: Option<Reply>,
        result: Result<bool, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = ics_uid(&text).map(|uid| self.invitation_key(account, uid)) else { return };
        let mail = match result {
            Ok(mail) => mail,
            Err(reason) => {
                self.answers.remove(&key);
                let note = Notification::error(sm_core::t!("invitation.answer_failed", reason = reason));
                return window.push_notification(note, cx);
            }
        };
        self.standings.remove(&key);
        self.answers.insert(key, (answer, true));
        self.events.retain(|(at, ..), _| *at != account);
        if account == self.selected.0 {
            self.load(true);
        }
        let (Some(answer), true) = (answer, mail) else { return };
        let Some(invitation) = sm_engine::invitation(&text) else { return };
        let Some(organizer) = invitation.event.organizer.clone() else { return };
        let me = self.me(account);
        let who = if me.name.is_empty() { me.address.clone() } else { me.name.clone() };
        let reply = Outgoing {
            from: me.clone(),
            to: vec![organizer],
            subject: sm_core::t!("invitation.reply.subject", answer = said(answer), title = invitation.event.title),
            text: sm_core::t!("invitation.reply.text", who = who, answer = said(answer)),
            calendar: sm_engine::reply_text(&text, answer, &me),
            ..Outgoing::default()
        };
        self.composed += 1;
        self.engine.send(account, Command::Send(self.composed, reply));
    }
}

// How many answered what, their names on hover; none while the calendar knows of no answer.
fn others(standing: &Standing, muted: Hsla) -> Option<AnyElement> {
    let answers = [
        (Reply::Accepted, sm_core::t!("calendar.card.accepted")),
        (Reply::Tentative, sm_core::t!("calendar.card.tentative")),
        (Reply::Declined, sm_core::t!("calendar.card.declined")),
        (Reply::Waiting, sm_core::t!("calendar.card.no_reply")),
    ];
    if standing.attendees.iter().all(|attendee| attendee.reply == Reply::Waiting) {
        return None;
    }
    let counted = answers.into_iter().enumerate().filter_map(|(at, (reply, label))| {
        let who = standing.attendees.iter().filter(|attendee| attendee.reply == reply);
        let names: Vec<String> = who.map(|attendee| sm_core::respond::shown(&attendee.mailbox)).collect();
        let count = (!names.is_empty()).then(|| format!("{label}: {}", names.len()))?;
        let names = SharedString::from(names.join("\n"));
        let tip = move |window: &mut Window, cx: &mut App| Tooltip::new(names.clone()).build(window, cx);
        Some(div().id(("answers", at)).child(count).tooltip(tip))
    });
    Some(h_flex().gap_3().text_xs().text_color(muted).children(counted).into_any_element())
}
