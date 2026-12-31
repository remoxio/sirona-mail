// A day and a time still ahead, for snoozing and sending later.
use std::rc::Rc;

use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::calendar::{Calendar, CalendarState, Date, Matcher};
use gpui_kit::component::time_field::{TimeField, TimeFieldState, TimePrecision};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};

use crate::event_dialog::{field_time, kit_date, kit_time};

type Picked = Rc<dyn Fn(i64, &mut Window, &mut App)>;

pub fn pick(
    title: impl Into<SharedString>,
    action: impl Into<SharedString>,
    parent: &mut Window,
    cx: &mut App,
    picked: impl Fn(i64, &mut Window, &mut App) + 'static,
) {
    let (title, action) = (title.into(), action.into());
    let picked: Picked = Rc::new(picked);
    let build = move |main, window: &mut Window, cx: &mut App| {
        let picked = picked.clone();
        cx.new(|cx| TimeDialog::new(main, (action.clone(), picked), window, cx))
    };
    let done = |view: &Entity<TimeDialog>, window: &mut Window, cx: &mut App| {
        view.update(cx, |this, cx| this.pick(window, cx));
        false
    };
    dialog_window::show(title.to_string(), size(px(320.), px(420.)), parent, cx, build, done);
}

pub struct TimeDialog {
    main: Option<Main>,
    action: SharedString,
    picked: Picked,
    day: Entity<CalendarState>,
    time: Entity<TimeFieldState>,
    problem: Option<SharedString>,
}

impl TimeDialog {
    fn new(
        main: Option<Main>,
        (action, picked): (SharedString, Picked),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        Self { main, action, picked, day, time, problem: None }
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let day = match self.day.read(cx).date() {
            Date::Single(Some(day)) => NaiveDate::from_ymd_opt(day.year().into(), day.month() as u32, day.day() as u32),
            _ => None,
        };
        let at = day.map(|day| day.and_time(field_time(&self.time, cx)));
        let until = at.and_then(|at| Local.from_local_datetime(&at).earliest()).map(|at| at.timestamp());
        let Some(until) = until.filter(|until| *until > Local::now().timestamp()) else {
            self.problem = Some(sm_core::t!("time.in_past").into());
            return cx.notify();
        };
        let picked = self.picked.clone();
        dialog_window::close(window, cx);
        dialog_window::answer(self.main, window, cx, move |window, cx| picked(until, window, cx));
    }
}

impl Render for TimeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(Calendar::new(&self.day).first_day_of_week(jiff::civil::Weekday::Monday))
            .child(
                h_flex()
                    .gap_2()
                    .child(sm_core::t!("time.at"))
                    .child(div().w(px(90.)).child(TimeField::new(&self.time))),
            )
            .children(self.problem.clone().map(|problem| div().text_color(cx.theme().danger).child(problem)))
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("time-ok")
                            .primary()
                            .label(self.action.clone())
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("time-cancel")
                            .outline()
                            .label(sm_core::t!("time.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
