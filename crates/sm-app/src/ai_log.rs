// What went to the model server in the last days, in a window of its own: it can grow long.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use sm_core::ai::Sent;
use sm_core::t;

use crate::MailWindow;

pub fn open(mail: WeakEntity<MailWindow>, sent: Vec<Sent>, window: &mut Window, cx: &mut App) {
    let build = move |_, _: &mut Window, cx: &mut App| cx.new(|_| AiLog { mail, sent, open: None });
    dialog_window::show(t!("settings.ai.sent"), size(px(720.), px(560.)), window, cx, build, |_, _, _| true);
}

struct AiLog {
    mail: WeakEntity<MailWindow>,
    sent: Vec<Sent>,
    open: Option<usize>,
}

impl Render for AiLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let rows = self.sent.iter().enumerate().rev().map(|(at, sent)| {
            let when = chrono::DateTime::from_timestamp(sent.at, 0)
                .map(|date| date.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            let open = self.open == Some(at);
            let user = sent.text.split_once("\n\n").map_or(sent.text.as_str(), |(_, user)| user);
            let first = user.lines().find(|line| !line.trim().is_empty()).unwrap_or_default();
            let row = h_flex()
                .id(("ai-sent", at))
                .gap_2()
                .cursor_pointer()
                .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
                .child(div().flex_none().child(format!("{when} · {}", sent.model)))
                .child(div().flex_1().min_w_0().truncate().text_color(muted).child(first.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open = (this.open != Some(at)).then_some(at);
                    cx.notify();
                }));
            v_flex()
                .text_sm()
                .child(row)
                .when(open, |el| el.child(div().p_2().child(crate::ai::selectable("ai-sent-text", &sent.text))))
        });
        let forget = Button::new("ai-forget").outline().small().label(t!("settings.forget")).on_click(cx.listener(
            |this, _, _, cx| {
                let _ = this.mail.update(cx, |mail, _| crate::ai::forget_log(mail));
                this.sent.clear();
                this.open = None;
                cx.notify();
            },
        ));
        v_flex()
            .size_full()
            .gap_2()
            .child(div().text_sm().text_color(muted).child(t!("settings.ai.sent_hint")))
            .child(
                div()
                    .id("ai-sent-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(v_flex().gap_1().children(rows)),
            )
            .when(!self.sent.is_empty(), |el| el.child(h_flex().child(forget)))
    }
}
