// The original under a reply or forward, as the reader shows it; sent inside the HTML part.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::{MessageBody, t};
use sm_engine::Settings;

use super::Composer;
use crate::html_view::{BodyKey, HtmlHost, HtmlState};

impl Composer {
    fn quote_key(&self) -> BodyKey {
        (usize::MAX, "composer".into(), self.number.to_string())
    }

    // Formatted, listed or with an original: HTML beside the text.
    pub(super) fn html(&self, cx: &App) -> Option<String> {
        let text = self.body.read(cx).value();
        let own = sm_core::rich::html_for(&text, &self.rich, &self.font);
        let Some(quote) = self.quoted.as_ref().and_then(|quoted| quoted.html.as_deref()) else { return own };
        Some(sm_core::respond::with_quote(&own.unwrap_or_else(|| self.rich.to_html(&text)), quote))
    }

    pub(super) fn quote_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.quoted.as_ref()?;
        let open = self.quote_open;
        if open {
            self.sync_html(window, cx);
            self.step_scroll(window);
        }
        let border = cx.theme().border;
        let head = h_flex().flex_none().px_2().py_0p5().border_t_1().border_color(border).child(
            Button::new("quote-open")
                .ghost()
                .xsmall()
                .icon(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                .label(t!("composer.original"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.quote_open = !this.quote_open;
                    cx.notify();
                })),
        );
        // The reader's mail sits in a padded pane, its scrollbar out over the padding.
        let body =
            open.then(|| div().flex_1().min_h_0().flex().px_4().pb_4().child(self.html_body(self.quote_key(), cx)));
        Some(
            v_flex()
                .flex_1()
                .min_h_0()
                .when(!open, |pane| pane.flex_none())
                .child(head)
                .children(body)
                .into_any_element(),
        )
    }
}

impl HtmlHost for Composer {
    fn html(&self) -> &HtmlState {
        &self.html
    }

    fn html_mut(&mut self) -> &mut HtmlState {
        &mut self.html
    }

    fn reading(&self) -> &FocusHandle {
        &self.reading
    }

    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn body(&self, key: &BodyKey) -> Option<&MessageBody> {
        self.quoted.as_ref().filter(|_| *key == self.quote_key())
    }

    fn open_key(&self) -> Option<BodyKey> {
        self.quoted.as_ref().map(|_| self.quote_key())
    }

    fn page_shown(&mut self, _: &mut Context<Self>) {}

    fn always_pictures(&mut self, sender: String, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.picture_senders.push(sender.clone());
        let _ = self
            .mail
            .update(cx, |mail, cx| mail.change_settings(window, cx, |settings| settings.picture_senders.push(sender)));
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: u32, cx: &mut Context<Self>) {
        self.settings.mail_zoom = zoom;
        let _ = self.mail.update(cx, |mail, cx| mail.set_zoom(zoom, cx));
        cx.notify();
    }
}
