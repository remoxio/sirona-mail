// The bar over mail whose sender asked for a read receipt.
use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::*;
use sm_core::{FolderRole, MessageBody, MessageSummary};
use sm_engine::Command;

use crate::MailWindow;

pub const ANSWERED: &str = "receipts.toml";

// Message-ID → whether a receipt went.
pub type Answered = BTreeMap<String, bool>;

impl MailWindow {
    pub fn receipt_bar(
        &self,
        folder: &str,
        message: &MessageSummary,
        body: &MessageBody,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (to, id) = (body.headers.receipt_to.clone(), body.headers.message_id.clone());
        let own = matches!(self.role_of(folder), Some(FolderRole::Sent | FolderRole::Drafts | FolderRole::Junk));
        if to.is_empty() || id.is_empty() || own || self.answered.contains_key(&id) {
            return None;
        }
        let answer = |send: bool| {
            let (message, to, id) = (message.clone(), to.clone(), id.clone());
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.answer_receipt(&message, &to, &id, send, cx))
        };
        let (send, ignore) = (answer(true), answer(false));
        let theme = cx.theme();
        let bar = h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .bg(theme.muted)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(Icon::new(IconName::MailCheck).small())
            .child(
                div().flex_1().min_w_0().whitespace_normal().child("The sender asked to be told when you read this."),
            )
            .child(Button::new("send-receipt").small().label("Send receipt").on_click(send))
            .child(Button::new("ignore-receipt").small().ghost().label("Ignore").on_click(ignore));
        Some(bar.into_any_element())
    }

    fn answer_receipt(&mut self, message: &MessageSummary, to: &str, id: &str, send: bool, cx: &mut Context<Self>) {
        let account = self.selected.0;
        if send && let Some(me) = self.engine.sender(account) {
            self.composed += 1;
            let receipt = sm_core::respond::receipt(message, to, me, chrono::Local::now());
            self.engine.send(account, Command::Send(self.composed, receipt));
        }
        self.answered.insert(id.to_string(), send);
        // shortcut: a failed save asks again next run; no window here to tell.
        let _ = sm_engine::save_state(&self.profile, ANSWERED, &self.answered);
        cx.notify();
    }
}
