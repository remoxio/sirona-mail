// Write from notes, or rewrite the selection, by the model server; the answer is kept only when asked.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use sm_core::ai::{self, Task};
use sm_core::t;

use gpui_rich::prelude::RichCommand;

use super::Composer;
use crate::ribbon::Look;

pub struct Writing {
    input: Entity<InputState>,
    // The range asked about and the body then.
    asked: Option<(Option<gpui_rich::prelude::DocumentSelection>, String)>,
    answer: Option<Result<String, String>>,
    _enter: Subscription,
}

impl Composer {
    pub(crate) fn ai_button(&self, look: Look) -> Option<Button> {
        self.ai.then(|| {
            look.button(Button::new("ai-write"), IconName::Sparkles, t!("composer.ai"))
                .selected(self.writing.is_some())
                .disabled(self.sending)
                .tooltip(t!("composer.ai.tooltip"))
                .on_click(self.act(|this, window, cx| match this.writing {
                    Some(_) => this.close_writing(cx),
                    None => this.open_writing(window, cx),
                }))
        })
    }

    fn open_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("composer.ai.placeholder")));
        let enter = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.ask_ai(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.writing = Some(Writing { input, asked: None, answer: None, _enter: enter });
        cx.notify();
    }

    fn close_writing(&mut self, cx: &mut Context<Self>) {
        self.writing = None;
        cx.notify();
    }

    fn ask_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = &self.writing else { return };
        let typed = writing.input.read(cx).value().trim().to_string();
        if typed.is_empty() || writing.asked.is_some() && writing.answer.is_none() {
            return;
        }
        let (body, editor) = (self.text(cx), self.body.read(cx));
        let range = editor.query(gpui_rich::model::query::SelectionState).selection;
        let selected = editor.query(gpui_rich::model::query::SelectedPlainText).unwrap_or_default();
        let (task, text) = match selected.trim().is_empty() {
            true => (Task::Write(typed), self.quote.clone()),
            false => (Task::Rewrite(typed), selected),
        };
        let subject = self.subject.read(cx).value().to_string();
        if let Some(held) = ai::held_back(&subject, &text, &[]) {
            return window.push_notification(Notification::warning(crate::ai::held_note(held)), cx);
        }
        let request = ai::request(&task, &text, &ai::language());
        let (mail, composer) = (self.mail.clone(), cx.weak_entity());
        window.defer(cx, move |window, cx| {
            let started = composer.clone();
            let start = move |cx: &mut App| {
                let _ = started.update(cx, |this, cx| {
                    if let Some(writing) = &mut this.writing {
                        (writing.asked, writing.answer) = (Some((range, body)), None);
                    }
                    cx.notify();
                });
            };
            let done = move |answer, _: &mut Window, cx: &mut App| {
                let _ = composer.update(cx, |this, cx| {
                    if let Some(writing) = &mut this.writing {
                        writing.answer = Some(answer);
                    }
                    cx.notify();
                });
            };
            crate::ai::ask(mail, request, window, cx, start, done);
        });
    }

    // In place of what was asked about, or at the cursor when the body changed meanwhile.
    fn keep_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = self.writing.take() else { return };
        let (Some((range, then)), Some(Ok(answer))) = (writing.asked, writing.answer) else { return };
        if self.text(cx) == then {
            let select = RichCommand::SetSelection(range.map(Box::new));
            self.body.update(cx, |body, cx| body.dispatch_programmatic_command(select, cx));
        }
        self.command(RichCommand::PasteText(answer), window, cx);
    }

    pub(super) fn writing_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let writing = self.writing.as_ref()?;
        let theme = cx.theme();
        let waiting = writing.asked.is_some() && writing.answer.is_none();
        let ask = Button::new("ai-ask")
            .primary()
            .small()
            .label(if waiting { t!("composer.ai.asking") } else { t!("composer.ai.ask") })
            .disabled(waiting)
            .on_click(cx.listener(|this, _, window, cx| this.ask_ai(window, cx)));
        let close = Button::new("ai-close")
            .ghost()
            .small()
            .icon(IconName::Close)
            .tooltip(t!("common.close"))
            .on_click(cx.listener(|this, _, _, cx| this.close_writing(cx)));
        let prompt =
            h_flex().gap_2().child(div().flex_1().child(Input::new(&writing.input).small())).child(ask).child(close);
        let answer = writing.answer.as_ref().map(|answer| match answer {
            Ok(text) => v_flex()
                .gap_2()
                .child(div().id("ai-draft").max_h(px(200.)).overflow_y_scroll().whitespace_normal().child(text.clone()))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("ai-keep")
                                .primary()
                                .small()
                                .label(t!("composer.ai.keep"))
                                .on_click(cx.listener(|this, _, window, cx| this.keep_ai(window, cx))),
                        )
                        .child(
                            Button::new("ai-discard")
                                .outline()
                                .small()
                                .label(t!("composer.ai.discard"))
                                .on_click(cx.listener(|this, _, _, cx| this.close_writing(cx))),
                        ),
                ),
            Err(problem) => v_flex().text_color(theme.danger).child(t!("ai.failed", reason = problem)),
        });
        Some(
            v_flex()
                .flex_none()
                .gap_2()
                .px_3()
                .py_2()
                .text_sm()
                .bg(theme.muted)
                .border_b_1()
                .border_color(theme.border)
                .child(prompt)
                .children(answer),
        )
    }
}
