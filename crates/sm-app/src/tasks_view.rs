// The account's tasks, as a module and beside the calendar: CalDAV, Microsoft To Do or Exchange.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::Task;
use sm_engine::Command;

use crate::{MailWindow, View, loading, placeholder};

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

    // The account's lists and tasks, or what to show instead.
    fn task_state(&self, muted: Hsla) -> Result<(&[sm_core::TaskList], &[Task], String), AnyElement> {
        match self.tasks.get(&self.selected.0) {
            None => Err(loading("tasks-loading", IconName::ListTodo, sm_core::t!("tasks.loading"), muted)),
            Some(Err(reason)) => Err(placeholder(IconName::ListTodo, reason, muted).into_any_element()),
            Some(Ok((lists, _))) if lists.is_empty() => {
                Err(placeholder(IconName::ListTodo, sm_core::t!("tasks.no_lists"), muted).into_any_element())
            }
            Some(Ok((lists, tasks))) => {
                let chosen = self.task_list.clone().filter(|chosen| lists.iter().any(|list| list.id == *chosen));
                Ok((lists, tasks, chosen.unwrap_or_else(|| lists[0].id.clone())))
            }
        }
    }

    fn task_row(&self, at: usize, task: &Task, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, hover, danger) = (theme.muted_foreground, theme.list_hover, theme.danger);
        let (toggled, deleted, edited) = (task.clone(), task.clone(), task.clone());
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let overdue = !task.done && task.due.as_deref().is_some_and(|due| due < today.as_str());
        h_flex()
            .id(("task", at))
            .px_3()
            .py_1()
            .gap_2()
            .items_center()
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
                        let color = if overdue { danger } else { muted };
                        div().text_xs().text_color(color).child(sm_core::t!("tasks.due", due = due))
                    })),
            )
            .child(
                crate::ribbon::sized(("edit-task", at))
                    .ghost()
                    .small()
                    .icon(IconName::Pencil)
                    .tooltip(sm_core::t!("tasks.edit"))
                    .on_click(cx.listener(move |this, _, window, cx| this.edit_task(edited.clone(), window, cx))),
            )
            .child(
                crate::ribbon::sized(("delete-task", at))
                    .ghost()
                    .small()
                    .icon(IconName::Trash)
                    .tooltip(sm_core::t!("tasks.delete"))
                    .on_click(cx.listener(move |this, _, _, cx| this.change_task(deleted.clone(), None, cx))),
            )
    }

    fn pick_list(&mut self, id: String, cx: &mut Context<Self>) {
        self.task_list = Some(id);
        cx.notify();
    }

    // Beside the calendar.
    pub fn tasks_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().text_base().font_semibold().child(sm_core::t!("tasks.title")));
        let pane = v_flex().size_full().border_l_1().border_color(border).child(header);
        let (lists, tasks, chosen) = match self.task_state(muted) {
            Ok(found) => found,
            Err(instead) => return pane.child(instead),
        };
        let picker = h_flex().flex_wrap().gap_1().px_2().pt_2().children(lists.iter().map(|list| {
            let id = list.id.clone();
            crate::ribbon::sized(SharedString::from(format!("task-list-{}", list.id)))
                .ghost()
                .small()
                .label(list.name.clone())
                .selected(list.id == chosen)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_list(id.clone(), cx)))
        }));
        let add = div().p_2().child(Input::new(&self.new_task).small());
        let rows: Vec<_> = tasks
            .iter()
            .filter(|task| task.list == chosen)
            .enumerate()
            .map(|(at, task)| self.task_row(at, task, cx))
            .collect();
        pane.child(picker).child(add).child(div().id("tasks").flex_1().min_h_0().overflow_y_scroll().children(rows))
    }

    // The Tasks module's side: the lists, with their open tasks counted.
    pub fn task_lists_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover, selected) = (theme.muted_foreground, theme.list_hover, theme.list_active);
        let pane = v_flex().size_full().pt_2().px_2().gap_0p5();
        let (lists, tasks, chosen) = match self.task_state(muted) {
            Ok(found) => found,
            Err(_) => return pane,
        };
        pane.children(lists.iter().map(|list| {
            let open = tasks.iter().filter(|task| task.list == list.id && !task.done).count();
            let id = list.id.clone();
            h_flex()
                .id(SharedString::from(format!("list-{}", list.id)))
                .h(px(30.))
                .px_2()
                .gap_2()
                .rounded(px(4.))
                .cursor_pointer()
                .when(list.id == chosen, |row| row.bg(selected))
                .when(list.id != chosen, |row| row.hover(|row| row.bg(hover)))
                .child(Icon::new(IconName::ListTodo).small().text_color(muted))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(list.name.clone()))
                .when(open > 0, |row| row.child(div().text_xs().text_color(muted).child(open.to_string())))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_list(id.clone(), cx)))
        }))
    }

    // The Tasks module: the chosen list, the open ones first, then the completed.
    pub fn task_list_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let pane = v_flex().size_full().border_l_1().border_color(border);
        let (lists, tasks, chosen) = match self.task_state(muted) {
            Ok(found) => found,
            Err(instead) => return pane.child(instead),
        };
        let name = lists.iter().find(|list| list.id == chosen).map(|list| list.name.clone()).unwrap_or_default();
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().text_base().font_semibold().child(name))
            .child(self.search_button(crate::Look::ICON, cx));
        let query = &self.query[View::Tasks as usize];
        let shown: Vec<&Task> = tasks
            .iter()
            .filter(|task| task.list == chosen && crate::matches(query, &[&task.title, &task.notes]))
            .collect();
        let mut rows = v_flex();
        let done = shown.iter().filter(|task| task.done).count();
        for (at, task) in shown.iter().enumerate() {
            if task.done && (at == 0 || !shown[at - 1].done) {
                let heading = sm_core::t!("tasks.completed", count = done);
                rows =
                    rows.child(div().px_3().pt_3().pb_1().text_xs().font_semibold().text_color(muted).child(heading));
            }
            rows = rows.child(self.task_row(at, task, cx));
        }
        let body = match shown.is_empty() {
            true => {
                let text = if query.is_empty() { sm_core::t!("tasks.empty") } else { sm_core::t!("tasks.no_results") };
                placeholder(IconName::ListTodo, text, muted).into_any_element()
            }
            false => div().id("task-rows").flex_1().min_h_0().overflow_y_scroll().child(rows).into_any_element(),
        };
        pane.child(header)
            .children(self.search_row(cx))
            .child(div().p_2().child(Input::new(&self.new_task)))
            .child(body)
    }

    pub fn task_entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_task(window, cx);
    }
}
