// The "Unsubscribe" bar over mail from a list.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, WindowExt, h_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::question;
use sm_core::checks::{self, Unsubscribe};
use sm_core::{FolderRole, MessageBody};

use crate::MailWindow;

impl MailWindow {
    // Not in Junk: answering spam tells it the address works.
    pub fn unsubscribe_bar(&self, folder: &str, body: &MessageBody, cx: &mut Context<Self>) -> Option<AnyElement> {
        let way = checks::unsubscribe(&body.headers)?;
        if self.role_of(folder) == Some(FolderRole::Junk) || self.unsubscribed.contains(&body.headers.unsubscribe) {
            return None;
        }
        let sender = body.headers.from.first().map(|from| from.address.clone()).unwrap_or_default();
        let key = body.headers.unsubscribe.clone();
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
            .child(Icon::new(IconName::MailMinus).small())
            .child(div().flex_1().child("This mail comes from a mailing list."))
            .child(Button::new("unsubscribe").small().label("Unsubscribe").on_click(
                cx.listener(move |this, _, window, cx| this.unsubscribe(way.clone(), key.clone(), &sender, window, cx)),
            ));
        Some(bar.into_any_element())
    }

    fn unsubscribe(
        &mut self,
        way: Unsubscribe,
        key: String,
        sender: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match way {
            Unsubscribe::Mail(link) => {
                self.unsubscribed.insert(key);
                self.open_link(&link, window, cx);
            }
            Unsubscribe::Open(link) => {
                self.unsubscribed.insert(key);
                cx.open_url(&link);
            }
            Unsubscribe::Post(url) => {
                let mail = cx.weak_entity();
                let title = format!("Unsubscribe from {sender}?");
                let text = "The list is told at once; no page opens.".to_string();
                question(title, text, "Unsubscribe".into(), false, window, cx, move |window, cx| {
                    let (url, key) = (url.clone(), key.clone());
                    let _ = mail.update(cx, |this, cx| {
                        let task = this.engine.unsubscribe(url);
                        this.unsubscribed.insert(key.clone());
                        cx.notify();
                        cx.spawn_in(window, async move |this, cx| {
                            let result = task.await.map_err(|error| error.to_string()).and_then(|result| result);
                            let _ = this.update_in(cx, |this, window, cx| {
                                let note = match result {
                                    Ok(()) => Notification::info("Unsubscribed. It can take the list a few days."),
                                    Err(reason) => {
                                        this.unsubscribed.remove(&key);
                                        Notification::error(format!("Not unsubscribed: {reason}"))
                                    }
                                };
                                window.push_notification(note, cx);
                                cx.notify();
                            });
                        })
                        .detach();
                    });
                });
            }
        }
        cx.notify();
    }
}
