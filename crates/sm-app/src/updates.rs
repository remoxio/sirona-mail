use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable, WindowExt};
use gpui_kit::*;
use sm_core::{about, t};
use sm_engine::update::Release;

use crate::MailWindow;

// Once a run, not again when the accounts change.
static CHECKED: AtomicBool = AtomicBool::new(false);

impl MailWindow {
    pub fn check_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.check_updates || CHECKED.swap(true, Ordering::Relaxed) {
            return;
        }
        sm_engine::update::clear_old();
        let task = self.engine.newer_release();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(release)) = task.await else { return };
            let _ = cx.update(|window, cx| {
                let note =
                    Notification::info(t!("app.update.available", name = about::NAME, version = release.version))
                        .autohide(false)
                        .action(move |_, _, _| match release.files.is_some() {
                            true => {
                                let (release, this) = (release.clone(), this.clone());
                                crate::ribbon::sized("update-install")
                                    .primary()
                                    .small()
                                    .label(t!("app.update.install"))
                                    .on_click(move |_, window, cx| {
                                        let _ = this
                                            .update(cx, |this, cx| this.install_update(release.clone(), window, cx));
                                    })
                            }
                            false => {
                                let page = release.page.clone();
                                crate::ribbon::sized("update-page")
                                    .ghost()
                                    .small()
                                    .label(t!("app.update.whats_new"))
                                    .on_click(move |_, _, cx| cx.open_url(&page))
                            }
                        });
                window.push_notification(note, cx);
            });
        })
        .detach();
    }

    fn install_update(&mut self, release: Release, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(Notification::info(t!("app.update.installing", version = release.version)), cx);
        let task = self.engine.install_release(release);
        cx.spawn_in(window, async move |_, cx| {
            let done = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = cx.update(|window, cx| {
                let note = match done {
                    Err(reason) => Notification::error(t!("app.update.failed", reason = reason)),
                    Ok(exe) => Notification::success(t!("app.update.installed", name = about::NAME))
                        .autohide(false)
                        .action(move |_, _, _| {
                            let exe = exe.clone();
                            crate::ribbon::sized("update-restart")
                                .primary()
                                .small()
                                .label(t!("app.update.restart"))
                                .on_click(move |_, _, cx| {
                                    cx.set_restart_path(exe.clone());
                                    cx.restart();
                                })
                        }),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }
}
