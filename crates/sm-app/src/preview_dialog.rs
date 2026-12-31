// An attachment's picture, text, PDF or video and sound, with a way to open it in its default app.

use std::path::PathBuf;

use file_viewer_gpui::{media_view::MediaView, pdf_view::PdfView};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::footer;
use gpui_look::dialogs::window as dialog_window;
use sm_core::preview::Preview;

pub fn open(name: String, view: Entity<AttachmentView>, window: &mut Window, cx: &mut App) {
    let size = match view.read(cx).kind {
        Preview::Pdf => size(px(900.), px(700.)),
        _ => size(px(820.), px(640.)),
    };
    dialog_window::show(name, size, window, cx, move |_, _, cx| cx.new(|_| PreviewDialog { view }), |_, _, _| false);
}

// The file itself, in the preview window, the reading pane or a tab.
pub struct AttachmentView {
    pub file: PathBuf,
    kind: Preview,
    text: Option<String>,
    // The PDF or media view.
    view: Option<AnyView>,
}

impl AttachmentView {
    pub fn new(file: PathBuf, kind: Preview, text: Option<String>, cx: &mut Context<Self>) -> Self {
        let view = match kind {
            Preview::Pdf => Some(cx.new(|cx| PdfView::new(file.clone(), cx)).into()),
            Preview::Media => Some(cx.new(|cx| MediaView::new(file.clone(), false, cx)).into()),
            _ => None,
        };
        Self { file, kind, text, view }
    }
}

impl Render for AttachmentView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match self.kind {
            Preview::Pdf | Preview::Media => div().size_full().children(self.view.clone()),
            Preview::Picture => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(img(self.file.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain)),
            Preview::Text => div().size_full().child(
                div()
                    .id("preview-text")
                    .size_full()
                    .overflow_y_scroll()
                    .p_2()
                    .font_family("monospace")
                    .text_sm()
                    .whitespace_normal()
                    .child(self.text.clone().unwrap_or_default()),
            ),
        }
    }
}

struct PreviewDialog {
    view: Entity<AttachmentView>,
}

impl Render for PreviewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let file = self.view.read(cx).file.clone();
        let tall = self.view.read(cx).kind == Preview::Pdf;
        let open = crate::ribbon::sized("preview-open")
            .outline()
            .label(sm_core::t!("attachments.open_external"))
            .on_click(move |_, window, cx| {
                cx.open_with_system(&file);
                dialog_window::close(window, cx);
            });
        let close = crate::ribbon::sized("preview-close")
            .primary()
            .label(sm_core::t!("attachments.preview.close"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        v_flex()
            .size_full()
            .gap_3()
            .child(div().w_full().h(px(if tall { 540. } else { 470. })).child(self.view.clone()))
            .child(footer(cx).child(h_flex().gap_2().child(open).child(close)))
            .font_normal()
    }
}
