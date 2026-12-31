// An opened `.ics` attachment: its events, to add to one of the account's calendars.
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use sm_core::{Calendar, CalendarEvent, t};
use sm_engine::Command;

use crate::ribbon::sized;
use crate::{MailWindow, View, calendar_view, event_dialog};

type Showing = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct AddEventsDialog {
    main: Option<Main>,
    mail: WeakEntity<MailWindow>,
    address: String,
    events: Vec<CalendarEvent>,
    file: PathBuf,
    picked: Option<String>,
    show_text: Showing,
    _mail: Option<Subscription>,
}

impl MailWindow {
    pub fn offer_events(
        &mut self,
        account: usize,
        events: Vec<CalendarEvent>,
        file: PathBuf,
        show_text: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.calendars.contains_key(&account) && self.offers(account, View::Calendar) {
            let (start, end) = self.week_bounds();
            self.engine.send(account, Command::Calendar(start, end));
        }
        let (mail, address, show_text) = (cx.weak_entity(), self.address(account), Rc::new(show_text));
        let height = if events.len() == 1 { 270. } else { 420. };
        let build = move |main, _: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                // The calendars may still be on their way.
                let watch = mail.upgrade().map(|mail| cx.observe(&mail, |_, _, cx| cx.notify()));
                AddEventsDialog { main, mail, address, events, file, picked: None, show_text, _mail: watch }
            })
        };
        let add = |view: &Entity<AddEventsDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.add(window, cx));
            false
        };
        dialog_window::show(t!("attachments.add_events"), size(px(460.), px(height)), window, cx, build, add);
    }
}

impl AddEventsDialog {
    // None while they are loading.
    fn calendars(&self, cx: &App) -> Option<Vec<Calendar>> {
        let mail = self.mail.upgrade()?;
        let mail = mail.read(cx);
        let account = mail.account_of(&self.address)?;
        match mail.calendars.get(&account) {
            Some(found) => Some(found.iter().filter(|calendar| calendar.writable).cloned().collect()),
            None if mail.offers(account, View::Calendar) => None,
            None => Some(Vec::new()),
        }
    }

    fn chosen(&self, calendars: &[Calendar], cx: &App) -> Option<Calendar> {
        let hidden = |id: &String| self.mail.upgrade().is_some_and(|mail| mail.read(cx).hidden.contains(id));
        let picked = calendars.iter().find(|calendar| Some(&calendar.id) == self.picked.as_ref());
        let shown = || calendars.iter().find(|calendar| !hidden(&calendar.id));
        picked.or_else(shown).or(calendars.first()).cloned()
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let calendars = self.calendars(cx).unwrap_or_default();
        let Some(calendar) = self.chosen(&calendars, cx) else { return };
        let import = Command::ImportEvents(calendar.id, self.file.clone());
        let _ = self.mail.update(cx, |mail, _| mail.send_to(&self.address, import));
        dialog_window::close(window, cx);
    }
}

impl Render for AddEventsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let calendars = self.calendars(cx);
        let chosen = self.chosen(calendars.as_deref().unwrap_or_default(), cx);
        let line = |text: String| div().text_xs().text_color(muted).child(text);
        let events = self.events.iter().map(|event| {
            let title = if event.title.is_empty() { t!("event.no_title") } else { event.title.clone() };
            v_flex()
                .gap_1()
                .child(div().font_semibold().child(title))
                .child(line(calendar_view::when(event)))
                .children((!event.location.is_empty()).then(|| line(event.location.clone())))
                .children(event.repeats().then(|| line(event_dialog::repeat_name(event))))
        });
        let place = match (&calendars, &chosen) {
            (None, _) => line(t!("event.calendars_loading")).into_any_element(),
            (Some(_), None) => line(t!("event.no_writable_calendar")).into_any_element(),
            (Some(calendars), Some(chosen)) => {
                let (this, calendars, now) = (cx.weak_entity(), calendars.clone(), chosen.id.clone());
                let button = sized("add-events-calendar").outline().label(chosen.name.clone()).dropdown_caret(true);
                let button = button.dropdown_menu(move |menu, _, _| {
                    calendars.iter().fold(menu, |menu, calendar| {
                        let (this, id) = (this.clone(), calendar.id.clone());
                        let item = PopupMenuItem::new(calendar.name.clone()).checked(id == now);
                        menu.item(item.on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.picked = Some(id.clone());
                                cx.notify();
                            });
                        }))
                    })
                });
                h_flex().gap_3().child(t!("event.field.calendar")).child(button).into_any_element()
            }
        };
        let (main, show_text) = (self.main, self.show_text.clone());
        v_flex()
            .size_full()
            .p_4()
            .gap_4()
            .text_sm()
            .child(
                v_flex()
                    .id("add-events")
                    .flex_1()
                    .min_h_0()
                    .max_h(px(300.))
                    .gap_3()
                    .overflow_y_scroll()
                    .children(events),
            )
            .child(place)
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        sized("add-events-ok")
                            .primary()
                            .label(t!("attachments.add_events"))
                            .disabled(chosen.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
                    (
                        Role::Other,
                        sized("add-events-text").outline().label(t!("attachments.show_text")).on_click(
                            move |_, window, cx| {
                                let show_text = show_text.clone();
                                dialog_window::close(window, cx);
                                dialog_window::answer(main, window, cx, move |window, cx| show_text(window, cx));
                            },
                        ),
                    ),
                    (
                        Role::Dismiss,
                        sized("add-events-cancel")
                            .outline()
                            .label(t!("time.cancel"))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
