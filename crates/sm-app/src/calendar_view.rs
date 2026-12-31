use std::cell::Cell;
use std::rc::Rc;

use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveTime, TimeZone, Timelike};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::{Calendar, CalendarEvent, Reply, ShowAs};
use sm_engine::{Command, SUBSCRIBED};

use crate::calendar_dialog::Adding;
use crate::event_dialog::repeat_name;
use crate::{MailWindow, Status, dates, loading, placeholder};

// An hour's height at the half-hour scale.
pub const HOUR: f32 = 44.;
pub const TIME_SCALES: [usize; 6] = [5, 6, 10, 15, 30, 60];
const GUTTER: f32 = 56.;
const DAY: i64 = 86_400;
// Dragged times snap to a quarter hour.
const SNAP: i64 = 900;

#[derive(Clone)]
enum Dragged {
    Move(CalendarEvent),
    Resize(CalendarEvent),
    // An all-day event, by whole days along the all-day row, and the midnight of the day it was taken from.
    Days(CalendarEvent, i64),
    Create,
}

// Something dragged on the week grid; the grid itself shows where it would go.
#[derive(Clone)]
struct GridDrag {
    what: Dragged,
    // From the first move: where the pointer took hold, then the times it points at.
    at: Rc<Cell<Option<(i64, i64, i64)>>>,
}

impl GridDrag {
    fn new(what: Dragged) -> Self {
        Self { what, at: Rc::default() }
    }

    // `pointer` the time under it; `hold` what the first move set.
    fn times(&self, pointer: i64) -> (i64, i64, i64) {
        let snap = |time: i64| (time as f64 / SNAP as f64).round() as i64 * SNAP;
        let hold = self.at.get().map(|(hold, ..)| hold);
        match &self.what {
            Dragged::Move(event) => {
                let hold = hold.unwrap_or(pointer - event.start);
                let start = snap(pointer - hold);
                (hold, start, start + event.end - event.start)
            }
            Dragged::Resize(event) => (0, event.start, snap(pointer).max(event.start + SNAP)),
            Dragged::Days(event, taken) => {
                let days = dates::days_between(*taken, pointer);
                (0, dates::days_later(event.start, days), dates::days_later(event.end, days))
            }
            Dragged::Create => {
                let (hold, pointer) =
                    (hold.unwrap_or(pointer - pointer.rem_euclid(SNAP)), pointer - pointer.rem_euclid(SNAP));
                (hold, hold.min(pointer), hold.max(pointer) + SNAP)
            }
        }
    }
}

struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn ghost(_: &GridDrag, _: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<NoGhost> {
    cx.new(|_| NoGhost)
}

pub fn search_window() -> (i64, i64) {
    let week = dates::week_start(Local::now().date_naive());
    (dates::midnight(week - Days::new(364)), dates::midnight(week + Days::new(371)))
}

const PEOPLE: usize = 12;

const GUTTER_WEEK: f32 = 36.;

// ISO's, by the row's middle day, as the week view's corner shows it.
fn week_number(week: &[NaiveDate]) -> u32 {
    week[week.len() / 2].iso_week().week()
}

fn at_hour(day: NaiveDate, hour: u32) -> i64 {
    let time = NaiveTime::from_hms_opt(hour, 0, 0).unwrap_or(NaiveTime::MIN);
    Local.from_local_datetime(&day.and_time(time)).earliest().map_or(dates::midnight(day), |time| time.timestamp())
}

fn clock(timestamp: i64) -> String {
    Local.timestamp_opt(timestamp, 0).single().map(|time| time.format("%H:%M").to_string()).unwrap_or_default()
}

// The event's days and times, as one line.
pub fn when(event: &CalendarEvent) -> String {
    let at = |time: i64| Local.timestamp_opt(time, 0).single();
    let (Some(start), Some(last)) = (at(event.start), at(event.end.max(event.start + 1) - 1)) else {
        return String::new();
    };
    let one_day = start.date_naive() == last.date_naive();
    let day = |time: DateTime<Local>, pattern: String| dates::day(time.date_naive(), &pattern);
    let moment = |time: DateTime<Local>| dates::at(time.naive_local(), &sm_core::t!("calendar.date.short_time"));
    match (event.all_day, one_day) {
        (true, true) => sm_core::t!("calendar.when.all_day", day = day(start, sm_core::t!("dates.full"))),
        (true, false) => sm_core::t!(
            "calendar.when.all_days",
            first = day(start, sm_core::t!("calendar.date.short")),
            last = day(last, sm_core::t!("calendar.date.short_year"))
        ),
        (false, true) => sm_core::t!(
            "calendar.when.times",
            day = day(start, sm_core::t!("dates.full")),
            from = clock(event.start),
            to = clock(event.end)
        ),
        (false, false) => {
            sm_core::t!("calendar.when.range", from = moment(start), to = at(event.end).map_or(String::new(), moment))
        }
    }
}

// An event chip that shows it is open while its card is.
#[derive(IntoElement)]
struct Chip {
    element: Stateful<Div>,
    color: Hsla,
    tip: SharedString,
    open: bool,
}

impl Selectable for Chip {
    fn selected(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tip = self.tip;
        match self.open {
            true => self.element.bg(self.color.opacity(0.45)),
            false => self.element.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
        }
    }
}

fn detail_row(icon: IconName, muted: Hsla, content: impl IntoElement) -> Div {
    h_flex().gap_2().items_start().child(Icon::new(icon).small().mt(px(2.)).text_color(muted)).child(content)
}

// Edit and Delete on the card; they close it first.
fn card_actions(event: &CalendarEvent, mail: WeakEntity<MailWindow>, card: Entity<PopoverState>) -> Div {
    let button = |id: &'static str, icon: IconName, label: String, delete: bool| {
        let (event, mail, card) = (event.clone(), mail.clone(), card.clone());
        crate::ribbon::sized(id).small().ghost().icon(icon).label(label).on_click(move |_, window, cx| {
            card.update(cx, |card, cx| card.dismiss(window, cx));
            let event = event.clone();
            let _ = mail.update(cx, |mail, cx| mail.change_event(event, delete, window, cx));
        })
    };
    h_flex()
        .gap_1()
        .child(button("edit-event", IconName::Pencil, sm_core::t!("calendar.card.edit"), false))
        .child(button("delete-event", IconName::Trash, sm_core::t!("calendar.card.delete"), true))
}

// Outlook's peek: what, when, where, who and the notes.
fn event_card(
    event: &CalendarEvent,
    calendar: &str,
    color: Hsla,
    actions: Option<Div>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let (success, warning, danger) = (theme.success, theme.warning, theme.danger);
    let mut card = v_flex().w(px(360.)).gap_3().child(
        h_flex().gap_3().items_start().child(div().flex_none().w(px(4.)).h(px(40.)).rounded_full().bg(color)).child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(div().text_lg().font_semibold().child(event.title.clone()))
                .child(div().text_sm().text_color(muted).child(when(event))),
        ),
    );
    if let Some(actions) = actions {
        card = card.child(actions);
    }
    if let Some(link) = event.join.clone() {
        let host = link.trim_start_matches("https://").split('/').next().unwrap_or_default().to_string();
        card = card.child(
            h_flex()
                .gap_2()
                .child(
                    crate::ribbon::sized("join")
                        .primary()
                        .small()
                        .icon(IconName::Video)
                        .label(sm_core::t!("calendar.card.join"))
                        .on_click(move |_, _, cx| cx.open_url(&link)),
                )
                .child(div().text_xs().text_color(muted).truncate().child(host)),
        );
    }
    let mut details = v_flex().gap_2().text_sm();
    if event.repeats() {
        details = details.child(detail_row(IconName::Repeat, muted, div().child(repeat_name(event))));
    }
    if !event.location.is_empty() {
        details = details.child(detail_row(IconName::MapPin, muted, div().min_w_0().child(event.location.clone())));
    }
    details = details.child(detail_row(IconName::Calendar, muted, div().child(calendar.to_string())));
    card = card.child(details);

    let organizer = event.organizer.as_ref();
    let invited: Vec<_> = event
        .attendees
        .iter()
        .filter(|attendee| {
            organizer.is_none_or(|organizer| !organizer.address.eq_ignore_ascii_case(&attendee.mailbox.address))
        })
        .collect();
    if organizer.is_some() || !invited.is_empty() {
        let shown = |name: &str, address: &str| if name.is_empty() { address.to_string() } else { name.to_string() };
        let person = |icon: IconName, tint: Hsla, name: String, role: String| {
            h_flex()
                .gap_2()
                .child(Icon::new(icon).xsmall().text_color(tint))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_none().text_xs().text_color(muted).child(role))
        };
        let mut people = v_flex().min_w_0().flex_1().gap_1();
        if let Some(organizer) = organizer {
            people = people.child(person(
                IconName::User,
                muted,
                shown(&organizer.name, &organizer.address),
                sm_core::t!("calendar.card.organizer"),
            ));
        }
        for attendee in invited.iter().take(PEOPLE) {
            let (icon, tint, role) = match attendee.reply {
                Reply::Accepted => (IconName::CircleCheck, success, sm_core::t!("calendar.card.accepted")),
                Reply::Tentative => (IconName::CircleQuestionMark, warning, sm_core::t!("calendar.card.tentative")),
                Reply::Declined => (IconName::CircleX, danger, sm_core::t!("calendar.card.declined")),
                Reply::Waiting => (IconName::CircleDashed, muted, sm_core::t!("calendar.card.no_reply")),
            };
            people = people.child(person(icon, tint, shown(&attendee.mailbox.name, &attendee.mailbox.address), role));
        }
        if invited.len() > PEOPLE {
            people = people.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(sm_core::t!("calendar.card.more_people", count = invited.len() - PEOPLE)),
            );
        }
        card = card.child(detail_row(IconName::Users, muted, people).text_sm());
    }
    if !event.notes.is_empty() {
        card = card.child(
            div()
                .id("event-notes")
                .max_h(px(180.))
                .overflow_y_scroll()
                .pt_3()
                .border_t_1()
                .border_color(border)
                .text_sm()
                .child(event.notes.clone()),
        );
    }
    card
}

impl MailWindow {
    pub fn week_bounds(&self) -> (i64, i64) {
        let days = self.span.days(self.week).len() as u64;
        (dates::midnight(self.week), dates::midnight(self.week + Days::new(days)))
    }

    // Keeps today in view when it is, else the shown month or first day.
    pub fn set_span(&mut self, span: dates::Span, cx: &mut Context<Self>) {
        let today = Local::now().date_naive();
        let anchor = match self.span.days(self.week).contains(&today) {
            true => today,
            false if self.span == dates::Span::Month => self.week + Days::new(7),
            false => self.week,
        };
        self.span = span;
        self.move_week(anchor, cx);
    }

    // The next full hour today, or 9:00 on the first day shown.
    pub fn new_event(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Local::now();
        let (day, hour) = match now.date_naive() {
            today if self.span.days(self.week).contains(&today) && now.hour() < 23 => (today, now.hour() + 1),
            _ => (self.week, 9),
        };
        self.new_event_at(at_hour(day, hour), None, false, window, cx);
    }

    fn dropped(&mut self, drag: &GridDrag, window: &mut Window, cx: &mut Context<Self>) {
        self.dragged = None;
        cx.notify();
        let Some((_, start, end)) = drag.at.get() else { return };
        match &drag.what {
            Dragged::Create => self.new_event_at(start, Some(end), false, window, cx),
            Dragged::Move(event) | Dragged::Resize(event) | Dragged::Days(event, _)
                if (start, end) != (event.start, event.end) =>
            {
                self.move_event(event.clone(), CalendarEvent { start, end, ..event.clone() }, window, cx);
            }
            _ => {}
        }
    }

    pub fn week_label(&self) -> String {
        self.span.label(self.week)
    }

    fn event_color(&self, event: &CalendarEvent) -> Hsla {
        let account = self.selected.0;
        let calendar = self.calendars.get(&account).and_then(|list| list.iter().find(|c| c.id == event.calendar));
        rgb(calendar.and_then(|calendar| calendar.color).unwrap_or(self.accounts[account].color)).into()
    }

    fn visible(&self, event: &CalendarEvent) -> bool {
        !self.hidden.contains(&event.calendar)
    }

    fn toggle_calendar(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.hidden.iter().position(|hidden| hidden == id) {
            Some(at) => _ = self.hidden.remove(at),
            None => self.hidden.push(id.to_string()),
        }
        if let Some(resume) = &mut self.resume {
            resume.hidden = self.hidden.clone();
        }
        self.save_session(cx);
        cx.notify();
    }

    pub fn calendar_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let account = &self.accounts[self.selected.0];
        let (muted, hover) = (cx.theme().muted_foreground, cx.theme().list_hover);
        let content = self.calendars.get(&self.selected.0).map(|calendars| {
            let heading = h_flex()
                .pl_2()
                .justify_between()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(sm_core::t!("calendar.list.heading"))
                .child(
                    crate::ribbon::sized("new-calendar")
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .tooltip(sm_core::t!("calendar.list.add"))
                        .dropdown_menu({
                            let mail = cx.weak_entity();
                            move |menu, _, _| {
                                let item = |label: String, adding: Adding| {
                                    let mail = mail.clone();
                                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                        let _ =
                                            mail.update(cx, |this, cx| this.edit_calendar(adding, None, window, cx));
                                    })
                                };
                                menu.item(item(sm_core::t!("calendar.list.new"), Adding::Calendar))
                                    .item(item(sm_core::t!("calendar.list.subscribe"), Adding::Link))
                                    .item(item(sm_core::t!("calendar.list.holidays"), Adding::Holidays))
                            }
                        }),
                );
            let mut list = v_flex().flex_1().min_h_0().p_2().child(self.mini_month(cx)).child(heading);
            if calendars.is_empty() {
                list = list.child(div().px_2().text_xs().text_color(muted).child(sm_core::t!("calendar.list.empty")));
            }
            for (at, calendar) in calendars.iter().enumerate() {
                let (color, shown) =
                    (rgb(calendar.color.unwrap_or(account.color)), !self.hidden.contains(&calendar.id));
                let id = calendar.id.clone();
                let tick = div()
                    .flex_none()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(color)
                    .when(shown, |tick| tick.bg(color).child(Icon::new(IconName::Check).xsmall().text_color(white())));
                let row = h_flex()
                    .id(("calendar", at))
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|row| row.bg(hover))
                    .child(tick)
                    .child(div().truncate().child(calendar.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_calendar(&id, cx)));
                // The account's own to rename, recolour and delete, and its subscriptions.
                let subscribed = calendar.id.starts_with(SUBSCRIBED);
                if !calendar.writable && !subscribed {
                    list = list.child(row);
                    continue;
                }
                let (mail, calendar) = (cx.weak_entity(), calendar.clone());
                list = list.child(row.context_menu(move |menu, _, _| {
                    let (edit, delete) = ((mail.clone(), calendar.clone()), (mail.clone(), calendar.clone()));
                    let file = |label: String, icon: IconName, export: bool| {
                        let (mail, calendar) = (mail.clone(), calendar.clone());
                        PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                            let _ = mail.update(cx, |this, cx| this.calendar_file(&calendar, export, window, cx));
                        })
                    };
                    let menu = match subscribed {
                        true => menu,
                        false => menu
                            .item(file(sm_core::t!("calendar.list.import"), IconName::FolderOpen, false))
                            .item(file(sm_core::t!("calendar.list.export"), IconName::Download, true))
                            .separator(),
                    };
                    menu.item(PopupMenuItem::new(sm_core::t!("calendar.list.edit")).icon(IconName::Pencil).on_click(
                        move |_, window, cx| {
                            let calendar = edit.1.clone();
                            let _ = edit.0.update(cx, |this, cx| {
                                this.edit_calendar(Adding::Calendar, Some(calendar), window, cx)
                            });
                        },
                    ))
                    .item(
                        PopupMenuItem::new(match subscribed {
                            true => sm_core::t!("calendar.list.unsubscribe"),
                            false => sm_core::t!("calendar.list.delete"),
                        })
                        .icon(IconName::Delete)
                        .on_click(move |_, window, cx| {
                            let calendar = delete.1.clone();
                            let _ = delete.0.update(cx, |this, cx| this.ask_delete_calendar(calendar, window, cx));
                        }),
                    )
                }));
            }
            list.overflow_y_scrollbar().into_any_element()
        });
        self.account_pane(content, IconName::Calendar, cx)
    }

    fn can_change(&self, event: &CalendarEvent) -> bool {
        let mut calendars = self.calendars.get(&self.selected.0).into_iter().flatten();
        let me = &self.accounts[self.selected.0].address;
        calendars.any(|calendar| calendar.id == event.calendar && calendar.writable) && event.editable(me)
    }

    fn event_chip(
        &self,
        index: usize,
        event: &CalendarEvent,
        height: f32,
        anchor: Anchor,
        cx: &mut Context<Self>,
    ) -> Popover {
        let color = self.event_color(event);
        let muted = cx.theme().muted_foreground;
        let time = if event.all_day {
            sm_core::t!("calendar.all_day")
        } else {
            format!("{} – {}", clock(event.start), clock(event.end))
        };
        let detail =
            [time.as_str(), event.location.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>();
        let tip: SharedString = format!("{}\n{}", event.title, detail.join("\n")).into();
        let editable = self.can_change(event);
        let calendars = self.calendars.get(&self.selected.0).into_iter().flatten();
        let calendar = calendars.into_iter().find(|calendar| calendar.id == event.calendar);
        let calendar = calendar.map(|calendar| calendar.name.clone()).unwrap_or_default();
        let element = v_flex()
            .id(("event", index))
            .relative()
            .size_full()
            .overflow_hidden()
            .px_1()
            .rounded(px(4.))
            .bg(color.opacity(match event.show_as {
                ShowAs::Free => 0.06,
                ShowAs::Tentative => 0.12,
                _ => 0.22,
            }))
            .border_l_2()
            .border_color(color)
            .text_xs()
            .cursor_pointer()
            .child(
                h_flex()
                    .gap_1()
                    .when(event.private, |title| title.child(Icon::new(IconName::Lock).xsmall().text_color(muted)))
                    .child(div().min_w_0().font_semibold().truncate().child(event.title.clone())),
            )
            .when(height > 32., |chip| chip.child(div().truncate().text_color(muted).child(detail.join(" · "))))
            .when(editable && !event.all_day, |chip| {
                let edge = div()
                    .id(("event-end", index))
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(5.))
                    .cursor_row_resize()
                    .on_drag(GridDrag::new(Dragged::Resize(event.clone())), ghost);
                chip.on_drag(GridDrag::new(Dragged::Move(event.clone())), ghost).child(edge)
            });
        let (event, mail) = (event.clone(), cx.weak_entity());
        // A day in the id: an event across midnight has a chip on both days.
        let key = SharedString::from(format!("event-{index}-{}-{}", event.id, event.start));
        let (opened, closed) = (key.clone(), key.clone());
        let element = element.on_click(cx.listener(move |this, _, _, cx| {
            this.card = Some(opened.clone());
            cx.notify();
        }));
        let on_close = mail.clone();
        Popover::new(key.clone())
            .open(self.card.as_ref() == Some(&key))
            .mouse_button(MouseButton::Middle)
            .on_open_change(move |open, _, cx| {
                let _ = on_close.update(cx, |this, cx| {
                    if !*open && this.card.as_ref() == Some(&closed) {
                        this.card = None;
                        cx.notify();
                    }
                });
            })
            .anchor(anchor)
            .arrow(true)
            .trigger_style(StyleRefinement::default().size_full())
            .trigger(Chip { element, color, tip, open: false })
            .content(move |_, _, cx| {
                let actions = editable.then(|| card_actions(&event, mail.clone(), cx.entity()));
                event_card(&event, &calendar, color, actions, cx)
            })
    }

    pub fn week_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let content = match self.span {
            _ if !self.query[1].is_empty() => self.event_results(cx).into_any_element(),
            dates::Span::Agenda => self.agenda(cx).into_any_element(),
            dates::Span::Year => self.year_view(cx).into_any_element(),
            dates::Span::Month => self.month_grid(cx).into_any_element(),
            _ => self.week_grid(cx).into_any_element(),
        };
        let content = div().flex_1().min_h_0().child(content);
        v_flex().size_full().children(self.search_row(cx)).child(content).into_any_element()
    }

    fn waiting(&self) -> String {
        match self.status[self.selected.0] {
            Status::Failed(_) | Status::SignIn(_) | Status::Browser => String::new(),
            _ => sm_core::t!("calendar.loading"),
        }
    }

    fn open_event(&mut self, day: NaiveDate, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        self.move_week(day, cx);
    }

    fn event_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
        let (start, end) = search_window();
        let Some(events) = self.events.get(&(self.selected.0, start, end)) else {
            return div().size_full().child(loading("calendar-loading", IconName::Calendar, self.waiting(), muted));
        };
        let mut found: Vec<&CalendarEvent> = events
            .iter()
            .filter(|event| {
                self.visible(event) && crate::matches(&self.query[1], &[&event.title, &event.location, &event.notes])
            })
            .collect();
        if found.is_empty() {
            return div().size_full().child(placeholder(
                IconName::Calendar,
                sm_core::t!("calendar.search.none"),
                muted,
            ));
        }
        found.sort_by_key(|event| event.start);
        let rows: Vec<Stateful<Div>> = found
            .into_iter()
            .enumerate()
            .map(|(index, event)| self.event_row(index, event, true, border, muted, hover, cx))
            .collect();
        div().size_full().child(v_flex().id("event-results").size_full().overflow_y_scroll().children(rows))
    }

    #[allow(clippy::too_many_arguments)]
    fn event_row(
        &self,
        index: usize,
        event: &CalendarEvent,
        dated: bool,
        border: Hsla,
        muted: Hsla,
        hover: Hsla,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let when = Local.timestamp_opt(event.start, 0).single();
        let day = when.map_or(self.week, |time| time.date_naive());
        let date = when
            .filter(|_| dated)
            .map(|time| dates::day(time.date_naive(), &sm_core::t!("calendar.date.short_year")))
            .unwrap_or_default();
        let time = if event.all_day {
            sm_core::t!("calendar.all_day")
        } else {
            format!("{}–{}", clock(event.start), clock(event.end))
        };
        let detail: Vec<&str> = [date.as_str(), time.as_str(), event.location.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        h_flex()
            .id(("found-event", index))
            .px_3()
            .py_2()
            .gap_3()
            .border_b_1()
            .border_color(border)
            .cursor_pointer()
            .hover(|row| row.bg(hover))
            .child(div().flex_none().w(px(4.)).h(px(32.)).rounded_full().bg(self.event_color(event)))
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(event.title.clone()))
                    .child(div().text_xs().text_color(muted).truncate().child(detail.join(" · "))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.span = dates::Span::Day;
                this.open_event(day, window, cx);
            }))
    }

    // Each day of the span that has something, under its date.
    fn agenda(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, hover, accent) = (theme.border, theme.muted_foreground, theme.list_hover, theme.primary);
        let (start, end) = self.week_bounds();
        let Some(events) = self.events.get(&(self.selected.0, start, end)) else {
            return div().size_full().child(loading("calendar-loading", IconName::Calendar, self.waiting(), muted));
        };
        let today = Local::now().date_naive();
        let mut list = v_flex().id("agenda").size_full().overflow_y_scroll();
        let mut index = 0;
        for day in self.span.days(self.week) {
            let (day_start, day_end) = (dates::midnight(day), dates::midnight(day + Days::new(1)));
            let mut on_day: Vec<&CalendarEvent> = events
                .iter()
                .filter(|event| {
                    self.visible(event) && event.start < day_end && event.end.max(event.start + 1) > day_start
                })
                .collect();
            if on_day.is_empty() {
                continue;
            }
            on_day.sort_by_key(|event| (!event.all_day, event.start));
            let heading = dates::day(day, &sm_core::t!("calendar.date.agenda"));
            let heading = if day == today { sm_core::t!("calendar.agenda.today", day = heading) } else { heading };
            list = list.child(
                div()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .text_xs()
                    .font_semibold()
                    .text_color(if day == today { accent } else { muted })
                    .child(heading),
            );
            for event in on_day {
                index += 1;
                list = list.child(self.event_row(index, event, false, border, muted, hover, cx));
            }
        }
        if index == 0 {
            return div().size_full().child(placeholder(
                IconName::Calendar,
                sm_core::t!("calendar.agenda.empty"),
                muted,
            ));
        }
        div().size_full().child(list)
    }

    pub fn time_scale(&self) -> usize {
        let wanted = self.settings.time_scale as usize;
        if TIME_SCALES.contains(&wanted) { wanted } else { 30 }
    }

    // A row is as tall whatever its minutes, as Outlook's.
    pub fn hour_px(&self) -> f32 {
        HOUR * 30. / self.time_scale() as f32
    }

    fn week_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (hour_px, scale) = (self.hour_px(), self.time_scale());
        let theme = cx.theme();
        let (border, muted, accent, on_accent, danger) =
            (theme.border, theme.muted_foreground, theme.primary, theme.primary_foreground, theme.danger);
        let today = Local::now().date_naive();
        let days = self.span.days(self.week);
        let week_number = sm_core::t!("calendar.week_number", week = days[days.len() / 2].iso_week().week());
        let elsewhere = self.settings.second_zone.as_deref().and_then(|zone| dates::zone_hours(zone, days[0]));
        let corner = div().w(px(GUTTER)).flex_none().px_2().text_xs().text_color(muted).child(week_number);
        let corner = h_flex()
            .flex_none()
            .children(
                elsewhere
                    .as_ref()
                    .map(|(name, _)| div().w(px(GUTTER)).px_2().text_xs().text_color(muted).child(name.clone())),
            )
            .child(corner);
        let mut header = h_flex().h(px(52.)).flex_none().border_b_1().border_color(border).child(corner);
        let (work_from, work_to) = self.settings.work_hours;
        for &day in &days {
            header = header.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .justify_center()
                    .items_center()
                    .border_l_1()
                    .border_color(border)
                    .child(
                        div().text_xs().text_color(muted).child(dates::day(day, &sm_core::t!("calendar.date.weekday"))),
                    )
                    .child(
                        div()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(day == today, |date| date.bg(accent).text_color(on_accent).font_semibold())
                            .child(day.day().to_string()),
                    ),
            );
        }
        let view = v_flex().size_full().child(header);
        let (start, end) = self.week_bounds();
        let Some(events) = self.events.get(&(self.selected.0, start, end)) else {
            return view.child(loading("calendar-loading", IconName::Calendar, self.waiting(), muted));
        };

        let mut all_day = h_flex()
            .flex_none()
            .min_h(px(24.))
            .border_b_1()
            .border_color(border)
            .when(elsewhere.is_some(), |row| row.child(div().w(px(GUTTER)).flex_none()))
            .child(
                div()
                    .w(px(GUTTER))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child(sm_core::t!("calendar.all_day")),
            );
        let gutter = v_flex().w(px(GUTTER)).flex_none().children((0..24).map(|hour| {
            let label = if hour == 0 { String::new() } else { format!("{hour:02}:00") };
            div().h(px(hour_px)).px_2().text_xs().text_color(muted).child(label)
        }));
        let other = elsewhere.map(|(_, labels)| {
            v_flex().w(px(GUTTER)).flex_none().children(labels.into_iter().enumerate().map(|(hour, label)| {
                let label = if hour == 0 { String::new() } else { label };
                div().h(px(hour_px)).px_2().text_xs().text_color(muted).opacity(0.7).child(label)
            }))
        });
        let mut columns = h_flex().h(px(24. * hour_px)).children(other).child(gutter);
        let mut chips = 0;
        for (column_at, &day) in days.iter().enumerate() {
            let (day_start, day_end) = (dates::midnight(day), dates::midnight(day + Days::new(1)));
            let beside = if column_at * 2 < days.len() { Anchor::LeftCenter } else { Anchor::RightCenter };
            let mut cell = v_flex().flex_1().min_w_0().p(px(2.)).gap(px(2.)).border_l_1().border_color(border);
            let mut timed: Vec<(i64, i64, &CalendarEvent)> = Vec::new();
            let on_day = |event: &&CalendarEvent| event.start < day_end && event.end.max(event.start + 1) > day_start;
            for event in events.iter().filter(|event| self.visible(event)).filter(on_day) {
                if event.all_day || event.end - event.start >= DAY {
                    chips += 1;
                    let chip = div().id(("all-day", chips)).h(px(20.));
                    let chip = match event.all_day && self.can_change(event) {
                        true => chip.on_drag(GridDrag::new(Dragged::Days(event.clone(), day_start)), ghost),
                        false => chip,
                    };
                    cell = cell.child(chip.child(self.event_chip(chips, event, 20., Anchor::TopLeft, cx)));
                } else {
                    timed.push((event.start.max(day_start), event.end.min(day_end), event));
                }
            }
            let double = |click: &ClickEvent| click.click_count() == 2;
            if let Some((start, end, true)) = self.dragged.filter(|_| cx.has_active_drag())
                && start < day_end
                && end > day_start
            {
                cell = cell.bg(accent.opacity(0.18));
            }
            let cell = cell
                .on_drag_move(cx.listener(move |this, moved: &DragMoveEvent<GridDrag>, _, cx| {
                    let drag = moved.drag(cx).clone();
                    if !moved.bounds.contains(&moved.event.position) || !matches!(drag.what, Dragged::Days(..)) {
                        return;
                    }
                    let times = drag.times(day_start);
                    drag.at.set(Some(times));
                    if this.dragged != Some((times.1, times.2, true)) {
                        this.dragged = Some((times.1, times.2, true));
                        cx.notify();
                    }
                }))
                .on_drop(cx.listener(|this, drag: &GridDrag, window, cx| this.dropped(drag, window, cx)));
            all_day = all_day.child(cell.child(div().id(("all-day-slot", column_at)).min_h(px(18.)).on_click(
                cx.listener(move |this, click: &ClickEvent, window, cx| {
                    if double(click) {
                        this.new_event_at(dates::midnight(day), None, true, window, cx);
                    }
                }),
            )));
            timed.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
            let spans: Vec<(i64, i64)> = timed.iter().map(|&(start, end, _)| (start, end)).collect();
            let mut column = div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .border_l_1()
                .border_color(border)
                .when(day == today, |column| column.bg(accent.opacity(0.04)))
                .children((0..24 * 60 / scale).map(|slot| {
                    let (hour, minute) = (slot * scale / 60, slot * scale % 60);
                    let weekend = day.weekday().num_days_from_monday() >= 5;
                    let resting = weekend || !(work_from..work_to).contains(&(hour as u32));
                    let hour_end = (minute + scale) % 60 == 0;
                    div()
                        .id(("slot", column_at * 24 * 60 + slot))
                        .h(px(hour_px * scale as f32 / 60.))
                        .when(resting, |slot| slot.bg(border.opacity(0.18)))
                        .border_b_1()
                        .border_color(border.opacity(if hour_end { 0.6 } else { 0.25 }))
                        .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                            if double(click) {
                                let start = at_hour(day, hour as u32) + minute as i64 * 60;
                                this.new_event_at(start, None, false, window, cx);
                            }
                        }))
                        .on_drag(GridDrag::new(Dragged::Create), ghost)
                }))
                .on_drag_move(cx.listener(move |this, moved: &DragMoveEvent<GridDrag>, _, cx| {
                    if !moved.bounds.contains(&moved.event.position) || matches!(moved.drag(cx).what, Dragged::Days(..))
                    {
                        return;
                    }
                    let offset = (moved.event.position.y - moved.bounds.top()) / px(hour_px) * 3600.;
                    let drag = moved.drag(cx).clone();
                    let times = drag.times(day_start + offset as i64);
                    drag.at.set(Some(times));
                    if this.dragged != Some((times.1, times.2, false)) {
                        this.dragged = Some((times.1, times.2, false));
                        cx.notify();
                    }
                }))
                .on_drop(cx.listener(|this, drag: &GridDrag, window, cx| this.dropped(drag, window, cx)));
            for (&(start, end, event), (lane, lanes)) in timed.iter().zip(dates::lanes(&spans)) {
                let top = (start - day_start) as f32 / 3600. * hour_px;
                let height = ((end - start) as f32 / 3600. * hour_px).max(18.);
                chips += 1;
                column = column.child(
                    div()
                        .absolute()
                        .top(px(top))
                        .h(px(height))
                        .left(relative(lane as f32 / lanes as f32))
                        .w(relative(1. / lanes as f32))
                        .p(px(1.))
                        .child(self.event_chip(chips, event, height, beside, cx)),
                );
            }
            if let Some((start, end, false)) = self.dragged.filter(|_| cx.has_active_drag())
                && start < day_end
                && end > day_start
            {
                let (top, bottom) = (start.max(day_start) - day_start, end.min(day_end) - day_start);
                column = column.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(top as f32 / 3600. * hour_px))
                        .h(px((bottom - top) as f32 / 3600. * hour_px))
                        .px_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(accent)
                        .bg(accent.opacity(0.18))
                        .text_xs()
                        .child(format!("{} – {}", clock(start), clock(end))),
                );
            }
            if day == today {
                let now = (Local::now().timestamp() - day_start) as f32 / 3600. * hour_px;
                column = column.child(div().absolute().left_0().right_0().top(px(now)).h(px(2.)).bg(danger));
            }
            columns = columns.child(column);
        }
        let grid = div().id("week-grid").size_full().overflow_y_scroll().track_scroll(&self.grid).child(columns);
        view.child(all_day).child(div().relative().flex_1().min_h_0().child(grid).vertical_scrollbar(&self.grid))
    }

    fn calendar_file(&mut self, calendar: &Calendar, export: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (account, id) = (self.selected.0, calendar.id.clone());
        if export {
            let directory = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
            let picked =
                cx.prompt_for_new_path(&directory, Some(&format!("{}.ics", sm_engine::safe_name(&calendar.name))));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(file))) = picked.await else { return };
                let _ = this.update(cx, |this, _| this.engine.send(account, Command::ExportEvents(id, file)));
            })
            .detach();
            return;
        }
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(sm_core::t!("calendar.import.button").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut files))) = picked.await else { return };
            let Some(file) = files.pop() else { return };
            let _ = this.update(cx, |this, _| this.engine.send(account, Command::ImportEvents(id, file)));
        })
        .detach();
    }

    fn mini_month(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let month = self.mini.unwrap_or_else(|| dates::Span::month(self.week));
        let turn = |id: &'static str, icon: IconName, to: NaiveDate| {
            let tip =
                sm_core::l10n::tr(if id == "mini-back" { "calendar.month.previous" } else { "calendar.month.next" });
            crate::ribbon::sized(id).ghost().small().icon(icon).tooltip(tip).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.mini = Some(to);
                    cx.notify();
                },
            ))
        };
        let heading = h_flex()
            .pl_2()
            .justify_between()
            .text_sm()
            .font_semibold()
            .child(dates::day(month, &sm_core::t!("dates.month_year")))
            .child(h_flex().child(turn("mini-back", IconName::ChevronLeft, month - Months::new(1))).child(turn(
                "mini-forward",
                IconName::ChevronRight,
                month + Months::new(1),
            )));
        v_flex().pb_3().gap_1().child(heading).children(self.month_days(month, 0, None, cx))
    }

    // A small month's day names and weeks; `busy` days are marked and open the day.
    fn month_days(
        &self,
        month: NaiveDate,
        id: usize,
        busy: Option<&std::collections::HashSet<NaiveDate>>,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let theme = cx.theme();
        let (muted, accent, on_accent, chosen) =
            (theme.muted_foreground, theme.primary, theme.primary_foreground, theme.list_active);
        let (today, shown) = (Local::now().date_naive(), self.span.days(self.week));
        let days = dates::Span::Month.days(dates::Span::Month.first(month));
        // Monday first; a translated list, as two-letter cuts of names can clash (Hungarian sz).
        let short = sm_core::t!("calendar.mini.weekdays");
        let short: Vec<&str> = short.split_whitespace().collect();
        let numbers = self.settings.week_numbers;
        let number_cell =
            |text: String| div().w(px(20.)).flex_none().text_center().text_xs().text_color(muted).child(text);
        let names =
            h_flex().when(numbers, |row| row.child(number_cell(String::new()))).children(days[..7].iter().map(|day| {
                let name = short.get(day.weekday().num_days_from_monday() as usize).copied().unwrap_or_default();
                div().flex_1().text_center().text_xs().text_color(muted).child(name.to_string())
            }));
        let year = busy.is_some();
        let weeks = days.chunks(7).enumerate().map(|(row, week)| {
            let number = numbers.then(|| number_cell(week_number(week).to_string()).opacity(0.7));
            h_flex().children(number).children(week.iter().enumerate().map(|(column, &day)| {
                let outside = day.month() != month.month();
                div()
                    .id(("mini-day", id + row * 7 + column))
                    .flex_1()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .border_color(transparent_black())
                    .hover(|cell| cell.border_color(accent))
                    .when(outside, |cell| cell.text_color(muted))
                    .when(!year && self.span != dates::Span::Year && shown.contains(&day), |cell| cell.bg(chosen))
                    .when(!outside && busy.is_some_and(|busy| busy.contains(&day)), |cell| {
                        cell.font_semibold().text_color(accent).underline()
                    })
                    .when(day == today, |cell| cell.bg(accent).text_color(on_accent).font_semibold())
                    .child(if year && outside { String::new() } else { day.day().to_string() })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if year {
                            this.span = dates::Span::Day;
                        }
                        this.move_week(day, cx)
                    }))
            }))
        });
        std::iter::once(names).chain(weeks).collect()
    }

    fn year_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (start, end) = self.week_bounds();
        let busy = self.events.get(&(self.selected.0, start, end)).map(|events| {
            let visible = events.iter().filter(|event| self.visible(event));
            dates::busy_days(visible.map(|event| (event.start, event.end)), start, end)
        });
        let busy = busy.unwrap_or_default();
        let months = (0..12).map(|at| self.week + Months::new(at));
        let blocks: Vec<Div> = months
            .enumerate()
            .map(|(at, month)| {
                let heading = div()
                    .pl_2()
                    .text_sm()
                    .font_semibold()
                    .child(dates::day(month, &sm_core::t!("calendar.date.month")));
                v_flex().w(px(230.)).gap_1().child(heading).children(self.month_days(
                    month,
                    100 + at * 42,
                    Some(&busy),
                    cx,
                ))
            })
            .collect();
        div().id("year").size_full().overflow_y_scroll().child(h_flex().flex_wrap().gap_6().p_4().children(blocks))
    }

    fn month_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const SHOWN: usize = 3;
        let theme = cx.theme();
        let (border, muted, accent, on_accent) =
            (theme.border, theme.muted_foreground, theme.primary, theme.primary_foreground);
        let (today, days) = (Local::now().date_naive(), self.span.days(self.week));
        let corner = self.settings.week_numbers.then(|| div().w(px(GUTTER_WEEK)).flex_none());
        let header = h_flex().h(px(28.)).flex_none().border_b_1().border_color(border).children(corner).children(
            days[..7].iter().map(|day| {
                div()
                    .flex_1()
                    .px_2()
                    .text_xs()
                    .text_color(muted)
                    .child(dates::day(*day, &sm_core::t!("calendar.date.weekday")))
            }),
        );
        let view = v_flex().size_full().child(header);
        let (start, end) = self.week_bounds();
        let Some(events) = self.events.get(&(self.selected.0, start, end)) else {
            return view.child(loading("calendar-loading", IconName::Calendar, self.waiting(), muted));
        };
        let mut chips = 0;
        let mut weeks = v_flex().flex_1().min_h_0();
        let numbers = self.settings.week_numbers;
        for (row, week) in days.chunks(7).enumerate() {
            let mut cells = h_flex().items_stretch().flex_1().min_h_0().border_b_1().border_color(border);
            if numbers {
                let number = sm_core::t!("calendar.week_number", week = week_number(week));
                cells =
                    cells.child(div().w(px(GUTTER_WEEK)).flex_none().pt_1().text_xs().text_color(muted).child(number));
            }
            for (column, &day) in week.iter().enumerate() {
                let (day_start, day_end) = (dates::midnight(day), dates::midnight(day + Days::new(1)));
                let mut on_day: Vec<&CalendarEvent> = events
                    .iter()
                    .filter(|event| self.visible(event))
                    .filter(|event| event.start < day_end && event.end.max(event.start + 1) > day_start)
                    .collect();
                on_day.sort_by_key(|event| (!event.all_day, event.start));
                let beside = if column < 4 { Anchor::LeftCenter } else { Anchor::RightCenter };
                let number = div()
                    .id(("month-day", row * 7 + column))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_xs()
                    .when(!self.span.in_month(self.week, day), |number| number.text_color(muted))
                    .when(day == today, |number| number.bg(accent).text_color(on_accent).font_semibold())
                    .child(day.day().to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.span = dates::Span::Day;
                        this.move_week(day, cx);
                    }));
                let more = on_day.len().saturating_sub(SHOWN);
                let mut cell = v_flex()
                    .id(("month-cell", row * 7 + column))
                    .flex_1()
                    .min_w_0()
                    .p(px(2.))
                    .gap(px(2.))
                    .overflow_hidden()
                    .when(column > 0, |cell| cell.border_l_1().border_color(border))
                    .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                        if click.click_count() == 2 {
                            this.new_event_at(at_hour(day, 9), None, false, window, cx);
                        }
                    }))
                    .child(number);
                for event in on_day.into_iter().take(SHOWN) {
                    chips += 1;
                    cell =
                        cell.child(div().h(px(18.)).flex_none().child(self.event_chip(chips, event, 18., beside, cx)));
                }
                if more > 0 {
                    cell = cell.child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(muted)
                            .child(sm_core::t!("calendar.month.more", count = more)),
                    );
                }
                cells = cells.child(cell);
            }
            weeks = weeks.child(cells);
        }
        view.child(weeks)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Days, NaiveDate};
    use sm_core::CalendarEvent;

    use super::when;
    use crate::dates;

    #[test]
    fn says_when_in_one_line() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let (morning, next) = (dates::midnight(day), dates::midnight(day + Days::new(1)));
        let event = |start, end, all_day| CalendarEvent { start, end, all_day, ..CalendarEvent::default() };
        let hours = |hours: i64| hours * 3600;
        assert_eq!(when(&event(morning, next, true)), "Tuesday, December 15, 2026 · All day");
        assert_eq!(
            when(&event(morning, dates::midnight(day + Days::new(3)), true)),
            "Tue, Dec 15 – Thu, Dec 17, 2026 · All day"
        );
        assert_eq!(when(&event(morning + hours(23), next, false)), "Tuesday, December 15, 2026 · 23:00 – 00:00");
        assert_eq!(
            when(&event(morning + hours(22), next + hours(2), false)),
            "Tue, Dec 15, 22:00 – Wed, Dec 16, 02:00"
        );
    }
}
