// Outlook's sticky notes (Exchange, grommunio): the list at the side, the open one in an editor.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::Note;
use sm_engine::Command;

use crate::{MailWindow, View, loading, placeholder};

// Saved once typing pauses this long.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(1200);

impl MailWindow {
    pub fn notes_loaded(
        &mut self,
        account: usize,
        loaded: Result<Vec<Note>, String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Offline the kept ones stay shown.
        if loaded.is_err() && matches!(self.notes.get(&account), Some(Ok(_))) {
            return;
        }
        // A new one's id comes with the list: the newest with its text.
        if account == self.selected.0
            && self.note.as_deref() == Some("")
            && let Ok(notes) = &loaded
        {
            let text = self.note_editor.read(cx).value().to_string();
            if let Some(found) = notes.iter().find(|note| note.text == text.trim_end()) {
                self.note = Some(found.id.clone());
            }
        }
        self.notes.insert(account, loaded);
        let _ = window;
    }

    pub fn note_changed(&mut self, account: usize, result: Result<(), String>, window: &mut Window, cx: &mut App) {
        if let Err(reason) = result {
            window.push_notification(Notification::error(sm_core::t!("notes.change_failed", reason = reason)), cx);
        }
        self.engine.send(account, Command::Notes);
    }

    fn shown_note(&self) -> Option<&Note> {
        let id = self.note.as_deref().filter(|id| !id.is_empty())?;
        self.notes.get(&self.selected.0)?.as_ref().ok()?.iter().find(|note| note.id == id)
    }

    pub fn open_note(&mut self, note: Option<Note>, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_note(cx);
        self.note = Some(note.as_ref().map(|note| note.id.clone()).unwrap_or_default());
        let text = note.map(|note| note.text).unwrap_or_default();
        self.note_editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    pub fn note_typed(&mut self, cx: &mut Context<Self>) {
        self.note_typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| this.keep_note(cx));
        }));
    }

    // Sends what the editor holds when it differs; a new one once, its id comes with the next list.
    pub fn keep_note(&mut self, cx: &mut Context<Self>) {
        self.note_typing = None;
        let Some(id) = self.note.clone() else { return };
        let text = self.note_editor.read(cx).value().trim_end().to_string();
        let account = self.selected.0;
        let before = self.shown_note().cloned();
        let command = match before {
            Some(before) if before.text != text => {
                let after = Note { text: text.clone(), modified: chrono::Utc::now().timestamp(), ..before.clone() };
                if let Some(Ok(notes)) = self.notes.get_mut(&account) {
                    notes.iter_mut().filter(|note| note.id == id).for_each(|note| *note = after.clone());
                    sm_core::note_order(notes);
                }
                Command::SaveNote(Some(before), after)
            }
            None if id.is_empty() && !text.is_empty() && !self.note_sending => {
                self.note_sending = true;
                Command::SaveNote(None, Note { text, ..Note::default() })
            }
            _ => return,
        };
        self.engine.send(account, command);
        cx.notify();
    }

    fn delete_note(&mut self, note: Note, cx: &mut Context<Self>) {
        let account = self.selected.0;
        if let Some(Ok(notes)) = self.notes.get_mut(&account) {
            notes.retain(|kept| kept.id != note.id);
        }
        if self.note.as_deref() == Some(note.id.as_str()) {
            (self.note, self.note_typing) = (None, None);
        }
        self.engine.send(account, Command::DeleteNote(note));
        cx.notify();
    }

    pub fn notes_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover, active, border) =
            (theme.muted_foreground, theme.list_hover, theme.list_active, theme.border);
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().text_base().font_semibold().child(crate::view_title(View::Notes)))
            .child(self.search_button(crate::Look::ICON, cx));
        let pane = v_flex().size_full().child(header).children(self.search_row(cx));
        let notes = match self.notes.get(&self.selected.0) {
            None => {
                return pane.child(loading("notes-loading", IconName::StickyNote, sm_core::t!("notes.loading"), muted));
            }
            Some(Err(reason)) => return pane.child(placeholder(IconName::StickyNote, reason, muted)),
            Some(Ok(notes)) => notes,
        };
        let query = &self.query[View::Notes as usize];
        let shown: Vec<&Note> = notes.iter().filter(|note| crate::matches(query, &[&note.text])).collect();
        if shown.is_empty() {
            let text = if query.is_empty() { sm_core::t!("notes.empty") } else { sm_core::t!("notes.no_results") };
            return pane.child(placeholder(IconName::StickyNote, text, muted));
        }
        let now = chrono::Local::now();
        let rows = shown.into_iter().enumerate().map(|(at, note)| {
            let on = self.note.as_deref() == Some(note.id.as_str());
            let rest = note.text.lines().map(str::trim).filter(|line| !line.is_empty()).nth(1).unwrap_or_default();
            let when = (note.modified > 0).then(|| sm_core::dates::group_and_time(note.modified, now).1);
            let (opened, deleted) = (note.clone(), note.clone());
            h_flex()
                .id(("note", at))
                .px_3()
                .py_2()
                .gap_2()
                .border_b_1()
                .border_color(border)
                .cursor_pointer()
                .when(on, |row| row.bg(active))
                .when(!on, |row| row.hover(|row| row.bg(hover)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_semibold()
                                        .child(note.title().to_string()),
                                )
                                .children(when.map(|when| div().flex_none().text_xs().text_color(muted).child(when))),
                        )
                        .child(div().text_xs().text_color(muted).truncate().child(rest.to_string())),
                )
                .child(
                    Button::new(("delete-note", at))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Trash)
                        .tooltip(sm_core::t!("notes.delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_note(deleted.clone(), cx)
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.open_note(Some(opened.clone()), window, cx)))
        });
        pane.child(div().id("notes").flex_1().min_h_0().overflow_y_scroll().children(rows))
    }

    pub fn note_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let pane = v_flex().size_full().border_l_1().border_color(cx.theme().border);
        match self.note {
            None => pane.child(placeholder(IconName::StickyNote, sm_core::t!("notes.none_open"), muted)),
            Some(_) => pane.p_3().child(Textarea::new(&self.note_editor).appearance(false).size_full()),
        }
    }

    pub fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_note(None, window, cx);
    }
}
