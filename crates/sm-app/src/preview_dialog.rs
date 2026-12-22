// An attachment's picture or text, with a way to open it in another app.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::footer;
use gpui_look::dialogs::window as dialog_window;
use sm_core::preview::Preview;

pub fn open(name: String, file: PathBuf, kind: Preview, text: Option<String>, window: &mut Window, cx: &mut App) {
    let size = size(px(820.), px(640.));
    let build = move |_, _: &mut Window, cx: &mut App| {
        cx.new(|_| PreviewDialog { file: file.clone(), kind, text: text.clone() })
    };
    dialog_window::show(name, size, window, cx, build, |_, _, _| false);
}

struct PreviewDialog {
    file: PathBuf,
    kind: Preview,
    text: Option<String>,
}

impl Render for PreviewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match (self.kind, &self.text) {
            (Preview::Picture, _) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(img(self.file.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain)),
            (Preview::Text, text) => div().size_full().child(
                div()
                    .id("preview-text")
                    .w_full()
                    .max_h(px(460.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .font_family("monospace")
                    .text_sm()
                    .whitespace_normal()
                    .child(text.clone().unwrap_or_default()),
            ),
        };
        let file = self.file.clone();
        let open = Button::new("preview-open").outline().label(sm_core::t!("attachments.preview.open")).on_click(
            move |_, window, cx| {
                cx.open_with_system(&file);
                dialog_window::close(window, cx);
            },
        );
        let close = Button::new("preview-close")
            .primary()
            .label(sm_core::t!("attachments.preview.close"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        v_flex()
            .size_full()
            .gap_3()
            .child(div().flex_1().min_h_0().child(shown))
            .child(footer(cx).child(h_flex().gap_2().child(open).child(close)))
            .font_normal()
    }
}
