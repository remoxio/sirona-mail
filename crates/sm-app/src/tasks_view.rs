// The account's tasks beside the calendar: CalDAV task lists or Microsoft To Do.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::Task;
use sm_engine::Command;

use crate::{MailWindow, loading, placeholder};

impl MailWindow {
    pub fn toggle_tasks(&mut self, cx: &mut Context<Self>) {
        self.tasks_shown = !self.tasks_shown;
        if self.tasks_shown && !self.tasks.contains_key(&self.selected.0) {
            self.engine.send(self.selected.0, Command::Tasks);
        }
        cx.notify();
    }

    pub fn tasks_loaded(&mut self, account: usize, loaded: Result<(Vec<sm_core::TaskList>, Vec<Task>), String>) {
        // Offline the kept ones stay shown.
        if loaded.is_err() && matches!(self.tasks.get(&account), Some(Ok(_))) {
            return;
        }
        self.tasks.insert(account, loaded);
    }

    pub fn task_changed(&mut self, account: usize, result: Result<(), String>, window: &mut Window, cx: &mut App) {
        if let Err(reason) = result {
            window.push_notification(Notification::error(sm_core::t!("tasks.change_failed", reason = reason)), cx);
        }
        self.engine.send(account, Command::Tasks);
    }

    fn add_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.new_task.read(cx).value().trim().to_string();
        let account = self.selected.0;
        let Some(Ok((lists, _))) = self.tasks.get(&account) else { return };
        let list = self.task_list.clone().filter(|chosen| lists.iter().any(|list| list.id == *chosen));
        let Some(list) = list.or_else(|| lists.first().map(|list| list.id.clone())) else { return };
        if title.is_empty() {
            return;
        }
        self.new_task.update(cx, |input, cx| input.set_value("", window, cx));
        self.engine.send(account, Command::SaveTask(None, Task { list, title, ..Task::default() }));
    }

    pub fn change_task(&mut self, before: Task, after: Option<Task>, cx: &mut Context<Self>) {
        let account = self.selected.0;
        // Shown at once; the server's answer replaces it.
        if let Some(Ok((_, tasks))) = self.tasks.get_mut(&account) {
            match &after {
                Some(after) => {
                    tasks.iter_mut().filter(|task| task.id == before.id).for_each(|task| *task = after.clone())
                }
                None => tasks.retain(|task| task.id != before.id),
            }
        }
        let command = match after {
            Some(after) => Command::SaveTask(Some(before), after),
            None => Command::DeleteTask(before),
        };
        self.engine.send(account, command);
        cx.notify();
    }

    pub fn tasks_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().text_base().font_semibold().child(sm_core::t!("tasks.title")));
        let pane = v_flex().size_full().border_l_1().border_color(border).child(header);
        let (lists, tasks) = match self.tasks.get(&self.selected.0) {
            None => {
                return pane.child(loading("tasks-loading", IconName::ListTodo, sm_core::t!("tasks.loading"), muted));
            }
            Some(Err(reason)) => return pane.child(placeholder(IconName::ListTodo, reason, muted)),
            Some(Ok((lists, _))) if lists.is_empty() => {
                return pane.child(placeholder(IconName::ListTodo, sm_core::t!("tasks.no_lists"), muted));
            }
            Some(Ok(found)) => found,
        };
        let chosen = self.task_list.clone().filter(|chosen| lists.iter().any(|list| list.id == *chosen));
        let chosen = chosen.unwrap_or_else(|| lists[0].id.clone());
        let picker = h_flex().flex_wrap().gap_1().px_2().pt_2().children(lists.iter().map(|list| {
            let id = list.id.clone();
            Button::new(SharedString::from(format!("task-list-{}", list.id)))
                .ghost()
                .xsmall()
                .label(list.name.clone())
                .selected(list.id == chosen)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.task_list = Some(id.clone());
                    cx.notify();
                }))
        }));
        let add = div().p_2().child(Input::new(&self.new_task).small());
        let rows = tasks.iter().filter(|task| task.list == chosen).enumerate().map(|(at, task)| {
            let (toggled, deleted, edited) = (task.clone(), task.clone(), task.clone());
            let overdue = !task.done
                && task
                    .due
                    .as_deref()
                    .is_some_and(|due| due < chrono::Local::now().format("%Y-%m-%d").to_string().as_str());
            h_flex()
                .id(("task", at))
                .px_3()
                .py_1()
                .gap_2()
                .items_start()
                .hover(|row| row.bg(hover))
                .child(Checkbox::new(("task-done", at)).checked(task.done).on_click(cx.listener(
                    move |this, done: &bool, _, cx| {
                        let after = Task { done: *done, ..toggled.clone() };
                        this.change_task(toggled.clone(), Some(after), cx)
                    },
                )))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .when(task.done, |title| title.line_through().text_color(muted))
                                .child(task.title.clone()),
                        )
                        .when(!task.notes.trim().is_empty(), |texts| {
                            let first = task.notes.trim().lines().next().unwrap_or_default().to_string();
                            texts.child(div().text_xs().text_color(muted).truncate().child(first))
                        })
                        .children(task.due.as_ref().map(|due| {
                            let color = if overdue { cx.theme().danger } else { muted };
                            div().text_xs().text_color(color).child(sm_core::t!("tasks.due", due = due))
                        })),
                )
                .child(
                    Button::new(("edit-task", at))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Pencil)
                        .tooltip(sm_core::t!("tasks.edit"))
                        .on_click(cx.listener(move |this, _, window, cx| this.edit_task(edited.clone(), window, cx))),
                )
                .child(
                    Button::new(("delete-task", at))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Trash)
                        .tooltip(sm_core::t!("tasks.delete"))
                        .on_click(cx.listener(move |this, _, _, cx| this.change_task(deleted.clone(), None, cx))),
                )
        });
        pane.child(picker).child(add).child(div().id("tasks").flex_1().min_h_0().overflow_y_scroll().children(rows))
    }

    pub fn task_entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_task(window, cx);
    }
}
