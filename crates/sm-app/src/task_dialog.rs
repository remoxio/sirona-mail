// A task's title, due day and notes.

use chrono::NaiveDate;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::Task;

use crate::MailWindow;
use crate::event_dialog::{kit_date, picked};

pub struct TaskDialog {
    mail: WeakEntity<MailWindow>,
    before: Task,
    title: Entity<InputState>,
    due: Entity<DatePickerState>,
    notes: Entity<TextareaState>,
}

impl TaskDialog {
    fn new(mail: WeakEntity<MailWindow>, before: Task, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = before.title.clone();
        let title = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let due = before.due.as_deref().and_then(|due| due.parse::<NaiveDate>().ok());
        let due = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).first_day_of_week(jiff::civil::Weekday::Monday);
            if let Some(due) = due {
                picker.set_date(Date::Single(Some(kit_date(due))), window, cx);
            }
            picker
        });
        let notes = cx.new(|cx| TextareaState::new(window, cx));
        notes.update(cx, |notes, cx| notes.set_value(before.notes.clone(), window, cx));
        title.update(cx, |input, cx| input.focus(window, cx));
        Self { mail, before, title, due, notes }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().trim().to_string();
        let after = Task {
            title: if title.is_empty() { self.before.title.clone() } else { title },
            due: picked(&self.due, cx).map(|day| day.to_string()),
            notes: self.notes.read(cx).value().to_string(),
            ..self.before.clone()
        };
        if after != self.before {
            let before = self.before.clone();
            let _ = self.mail.update(cx, |mail, cx| mail.change_task(before, Some(after), cx));
        }
        dialog_window::close(window, cx);
    }
}

fn row(label: String, content: impl IntoElement) -> Div {
    h_flex().gap_3().child(div().w(px(80.)).flex_none().child(label)).child(div().flex_1().min_w_0().child(content))
}

impl Render for TaskDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(row(sm_core::t!("tasks.field.title"), Input::new(&self.title)))
            .child(row(
                sm_core::t!("tasks.field.due"),
                div()
                    .w(px(180.))
                    .child(DatePicker::new(&self.due).cleanable(true).placeholder(sm_core::t!("tasks.no_due"))),
            ))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(div().w(px(80.)).flex_none().pt_1().child(sm_core::t!("tasks.field.notes")))
                    .child(div().flex_1().min_w_0().h(px(120.)).child(Textarea::new(&self.notes).h_full())),
            )
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("task-save")
                            .primary()
                            .label(sm_core::t!("tasks.save"))
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("task-cancel")
                            .outline()
                            .label(sm_core::t!("tasks.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}

impl MailWindow {
    pub fn edit_task(&mut self, task: Task, parent: &mut Window, cx: &mut Context<Self>) {
        let mail = cx.weak_entity();
        let build = move |_, window: &mut Window, cx: &mut App| cx.new(|cx| TaskDialog::new(mail, task, window, cx));
        let save = |view: &Entity<TaskDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(sm_core::t!("tasks.dialog.edit"), size(px(440.), px(380.)), parent, cx, build, save);
    }
}
