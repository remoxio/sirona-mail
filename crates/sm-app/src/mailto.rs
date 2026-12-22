// mailto: links (RFC 6068), from the command line or handed over by a later launch.
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui_kit::*;

use crate::MailWindow;

// Polls what later launches hand over.
pub fn listen(asked: Receiver<String>, window: AnyWindowHandle, mail: WeakEntity<MailWindow>, cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            while let Ok(link) = asked.try_recv() {
                let opened = window.update(cx, |_, window, cx| {
                    window.activate_window();
                    mail.update(cx, |mail, cx| mail.open_link(&link, window, cx))
                });
                if !matches!(opened, Ok(Ok(()))) {
                    return;
                }
            }
        }
    })
    .detach();
}

impl MailWindow {
    pub fn open_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = crate::respond::mailto(link) {
            self.compose(Some(draft), window, cx);
        }
    }
}
