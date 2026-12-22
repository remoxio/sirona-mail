use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable, WindowExt};
use gpui_kit::*;
use sm_core::{about, t};

use crate::MailWindow;

// Once a run, not again when the accounts change.
static CHECKED: AtomicBool = AtomicBool::new(false);

impl MailWindow {
    pub fn check_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.check_updates || CHECKED.swap(true, Ordering::Relaxed) {
            return;
        }
        let task = self.engine.newer_release();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Some((version, page))) = task.await else { return };
            let _ = cx.update(|window, cx| {
                let note = Notification::info(t!("app.update.available", name = about::NAME, version = version))
                    .action(move |_, _, _| {
                        let page = page.clone();
                        Button::new("update-page").ghost().small().label(t!("app.update.whats_new")).on_click(
                            move |_, _, cx| {
                                cx.open_url(&page);
                            },
                        )
                    });
                window.push_notification(note, cx);
            });
        })
        .detach();
    }
}
