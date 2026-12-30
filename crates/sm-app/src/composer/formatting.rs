// The body: gpui-rich's editor, its formatting buttons, and the HTML that goes out.

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use gpui_rich::gpui::asset::{AssetProvider, ImageAssetData, ImageAssetError};
use gpui_rich::gpui::view::{Copy as CopyRich, Cut as CutRich, Paste as PasteRich};
use gpui_rich::model::block::{ListKind, NumberStyle};
use gpui_rich::model::codec::EncodedDocument;
use gpui_rich::model::command::{MarkKind, MoveDirection, MoveUnit};
use gpui_rich::model::decoration::{
    BlockByteRange, DecorationContext, DecorationProvider, DecorationWriter, InlineDecorationStyle,
};
use gpui_rich::model::inline::{ImageAssetId, InlineVAlign};
use gpui_rich::model::query::{FormattingSnapshot, FormattingState, PlainText, SelectedPlainText};
use gpui_rich::model::style::{Edges, LineHeight, LinkTarget, NamedStyle, RgbaColor, StyleId, UnderlineKind};
use gpui_rich::prelude::*;
use sm_core::rich;

// How the Linux clipboard carries HTML beside the text (gpui-pre-linux's clipboard_html).
const HTML_MARK: &str = "text/html\n";
// A picture's widest in the body, in points.
const PICTURE_WIDTH: f32 = 480.;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Paint {
    Text,
    Highlight,
}

fn color(rgb: u32) -> RgbaColor {
    RgbaColor::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

// Pictures sent with the message, by Content-ID, shown from their files; a quote's from the web when let in.
#[derive(Clone, Default)]
pub(super) struct Pictures(pub(super) Arc<RwLock<HashMap<String, PathBuf>>>, pub(super) bool);

impl Pictures {
    pub(super) fn add(&self, name: &str, path: &Path) {
        self.0.write().unwrap().insert(rich::picture_id(name), path.to_path_buf());
    }
}

impl AssetProvider for Pictures {
    fn load_image(
        &self,
        asset_id: &ImageAssetId,
    ) -> Pin<Box<dyn Future<Output = Result<ImageAssetData, ImageAssetError>> + Send + 'static>> {
        let path = asset_id.as_str().strip_prefix("cid:").and_then(|id| self.0.read().unwrap().get(id).cloned());
        let asset_id = asset_id.clone();
        let web = self.1 && ["http://", "https://"].iter().any(|scheme| asset_id.as_str().starts_with(scheme));
        Box::pin(async move {
            if web {
                let bytes =
                    sm_html::picture(asset_id.as_str()).ok_or_else(|| ImageAssetError::not_found(asset_id.clone()))?;
                let format = image::guess_format(&bytes)
                    .ok()
                    .and_then(|format| ImageFormat::from_mime_type(format.to_mime_type()))
                    .ok_or_else(|| ImageAssetError::decode(asset_id.clone(), "unknown picture"))?;
                return Ok(ImageAssetData::encoded(format, bytes));
            }
            let path = path.ok_or_else(|| ImageAssetError::not_found(asset_id.clone()))?;
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            let format = ImageFormat::from_mime_type(mime.essence_str())
                .ok_or_else(|| ImageAssetError::decode(asset_id.clone(), mime.essence_str()))?;
            let bytes = std::fs::read(&path).map_err(|error| ImageAssetError::provider(asset_id, error.to_string()))?;
            Ok(ImageAssetData::encoded(format, bytes))
        })
    }
}

// Misspelled words get a wavy line, each paragraph checked once; quotes and tables are someone else's.
struct Spelling(crate::spelling::Speller, RefCell<HashMap<String, Vec<Range<usize>>>>);

impl DecorationProvider for Spelling {
    fn collect_decorations(&self, context: &DecorationContext<'_>, writer: &mut DecorationWriter<'_>) {
        let Some(text) = context.block.kind().inline_content().map(|inline| inline.text.as_str()) else { return };
        if context.document.path_for_block(context.block.id()).is_none_or(|path| path.len() > 1) {
            return;
        }
        let mut seen = self.1.borrow_mut();
        if seen.len() > 1000 {
            seen.clear();
        }
        let wrong = match (seen.get(text), self.0.loaded()) {
            (Some(wrong), _) => wrong.clone(),
            (None, false) => return,
            (None, true) => seen.entry(text.to_string()).or_insert_with(|| self.0.misspelled(text)).clone(),
        };
        let line = InlineDecorationStyle {
            underline: Some(UnderlineKind::Wavy(RgbaColor::rgb(0xE0, 0x30, 0x30))),
            ..InlineDecorationStyle::new()
        };
        for range in wrong {
            let _ = writer.push_inline(BlockByteRange::from_usize_range(range), line.clone());
        }
    }
}

// The message's font as the editor's normal text, its lines as close as mail readers set them.
fn sheet(font: &rich::Font) -> StyleSheet {
    let mut sheet = StyleSheet::default();
    if let Some(normal) = sheet.styles.get_mut(&StyleId::NORMAL) {
        let NamedStyle { text, space_after_pt, line_height, .. } = normal;
        text.font_family = font.family.as_deref().map(Into::into);
        if let Some(size) = font.size {
            text.font_size_pt = Some(size as f32);
        }
        (*space_after_pt, *line_height) = (0., LineHeight::Multiplier(1.25));
    }
    sheet
}

// Across the whole pane, not a sheet of paper.
pub(super) fn document(html: &str) -> Document {
    let mut document =
        HtmlCodec::new(false).decode(&EncodedDocument::from_raw(html)).unwrap_or_else(|_| Document::new());
    document.config.horizontal_layout = HorizontalLayout::Fill;
    document.config.fill_margins_pt = Edges::xy(9., 6.);
    document
}

impl Composer {
    pub(super) fn editor(
        html: &str,
        font: &rich::Font,
        pictures: Pictures,
        cx: &mut Context<Self>,
    ) -> (Entity<RichDocumentView>, Subscription) {
        let speller = cx.global::<crate::spelling::Speller>().clone();
        let mut policy = InteractionPolicy::editable();
        policy.reading.heading_collapse = false;
        let config = ViewConfig::default()
            .with_policy(policy)
            .with_theme(ThemeSource::FollowApp)
            .with_style_override(Some(sheet(font)));
        let body = cx.new(|cx| {
            let mut view = RichDocumentView::new_with_config(document(html), config, cx).with_asset_provider(pictures);
            view.add_decoration_provider(Spelling(speller, Default::default()));
            view
        });
        // The buttons follow the caret; redrawn only when what they show changes.
        let follow = cx.subscribe(&body, |this, body, event: &RichDocumentEvent, cx| {
            if let RichDocumentEvent::SelectionChanged { .. } | RichDocumentEvent::DocumentMutated { .. } = event {
                let now = body.read(cx).query(FormattingState);
                if this.styles.as_ref() != Some(&now) {
                    this.styles = Some(now);
                    cx.notify();
                }
            }
        });
        (body, follow)
    }

    // The body as the editor writes HTML, without the message around it.
    pub(super) fn fragment(&self, cx: &App) -> String {
        HtmlCodec::new(false)
            .encode(self.body.read(cx).document())
            .map(|encoded| encoded.as_str().to_string())
            .unwrap_or_default()
    }

    pub(super) fn text(&self, cx: &App) -> String {
        self.body.read(cx).query(PlainText)
    }

    // Formatted, listed, quoted or with a font: HTML beside the text.
    pub(super) fn html(&self, cx: &App) -> Option<String> {
        rich::message_html(&self.fragment(cx), &self.font)
    }

    pub(super) fn set_body(&mut self, html: &str, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.replace_document(document(html), cx));
    }

    pub(super) fn command(&mut self, command: RichCommand, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.dispatch_command(command, cx));
        window.focus(&self.body.focus_handle(cx), cx);
        cx.notify();
    }

    fn current(&self, cx: &App) -> FormattingSnapshot {
        self.styles.clone().unwrap_or_else(|| self.body.read(cx).query(FormattingState))
    }

    fn paint(&mut self, paint: Paint, rgb: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing to unset a colour with: plain text is black, no highlight a clear one.
        let mut style = InlineStyle::default();
        match paint {
            Paint::Text => style.color = Some(color(rgb.unwrap_or(0))),
            Paint::Highlight => style.background = Some(rgb.map_or(RgbaColor::rgba(0, 0, 0, 0), color)),
        }
        self.painting = None;
        self.command(RichCommand::SetInlineStyle(style), window, cx);
    }

    // The link the caret is in, or the selection when it reads like an address.
    fn start_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.current(cx).active_link.map(|link| link.href);
        let selected = self.body.read(cx).query(SelectedPlainText).unwrap_or_default();
        let like_link = !selected.contains(char::is_whitespace) && (selected.contains('.') || selected.contains('@'));
        let typed = known.or(like_link.then_some(selected)).unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("https://"));
        input.update(cx, |input, cx| {
            input.set_value(typed, window, cx);
            input.select_all(window, cx);
            input.focus(window, cx);
        });
        self._link = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.finish_link(true, window, cx);
            }
        }));
        self.linking = Some(input);
        cx.notify();
    }

    fn finish_link(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.linking.take() else { return };
        self._link = None;
        let target = if keep { rich::link_target(&input.read(cx).value()) } else { None };
        let selected = self.body.read(cx).query(SelectedPlainText).unwrap_or_default();
        let command = match target {
            // Nothing selected: the address goes in as its own link.
            Some(href) if selected.is_empty() => {
                let shown = href.trim_start_matches("mailto:").to_string();
                let html = format!("<a href=\"{}\">{}</a>", rich::escape(&href), rich::escape(&shown));
                RichCommand::PasteHtml { html, plain_text: Some(shown) }
            }
            target => RichCommand::SetLink(target.map(|href| LinkTarget { href, title: None })),
        };
        self.command(command, window, cx);
    }

    fn pick_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("composer.format.picture").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |composer, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = composer.update_in(cx, |composer, window, cx| composer.insert_pictures(paths, window, cx));
            }
        })
        .detach();
    }

    // Each picture is attached and shown in place, which the HTML refers to by its Content-ID.
    fn insert_pictures(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let (pictures, others): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|path| mime_guess::from_path(path).first().is_some_and(|kind| kind.type_() == "image"));
        if let Some(other) = others.first().and_then(|path| path.file_name()) {
            self.problem = Some(t!("composer.format.picture.not_image", name = other.to_string_lossy()).into());
        }
        self.attach(pictures.clone(), cx);
        let attached: Vec<PathBuf> =
            pictures.into_iter().filter(|path| self.files.iter().any(|(known, _)| known == path)).collect();
        for path in &attached {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let Ok(asset_id) = ImageAssetId::new(&rich::picture_src(&name)) else { continue };
            let (width, height) =
                image::image_dimensions(path).map_or((PICTURE_WIDTH, PICTURE_WIDTH / 2.), |(w, h)| {
                    let (w, h) = (w as f32 * 0.75, h as f32 * 0.75);
                    let scale = (PICTURE_WIDTH / w).min(1.);
                    (w * scale, h * scale)
                });
            let picture = InlineObject::Image {
                asset_id,
                alt: name,
                width_pt: width,
                height_pt: height,
                valign: InlineVAlign::Middle,
            };
            self.command(RichCommand::InsertInlineObject(picture), window, cx);
        }
    }

    // For the whole message, and the next ones.
    fn set_font(&mut self, font: rich::Font, cx: &mut Context<Self>) {
        self.font = font.clone();
        let sheet = sheet(&font);
        self.body.update(cx, |body, cx| {
            body.configure(ViewConfigPatch::new().with_style_override(ConfigChange::Set(sheet)), cx)
        });
        let _ = self.mail.update(cx, |mail, _| {
            mail.settings.font = font;
            let _ = sm_engine::save_settings(&mail.profile, &mail.settings);
        });
        cx.notify();
    }

    // A pasted picture goes in as one; anything else is the editor's.
    fn paste(&mut self, _: &PasteRich, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard().filter(|item| item.text().is_none()) else { return };
        let Some(image) = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image),
            _ => None,
        }) else {
            return;
        };
        let name = format!("{}-{:x}.{}", t!("composer.format.pasted"), image.id, image.format.extension());
        let path = std::env::temp_dir().join("sironamail-pasted").join(name);
        let saved =
            std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|_| std::fs::write(&path, &image.bytes));
        match saved {
            Ok(()) => self.insert_pictures(vec![path], window, cx),
            Err(error) => self.problem = Some(error.to_string().into()),
        }
        cx.stop_propagation();
    }

    // Copied with plain HTML, which other programs read from the clipboard.
    fn copy(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.body.read(cx).clipboard_item_for_selection() else { return };
        let html = item
            .metadata()
            .and_then(|metadata| serde_json::from_str::<serde_json::Value>(metadata).ok())
            .and_then(|metadata| metadata.get("gpui_rich_html")?.as_str().map(str::to_string));
        let (Some(text), Some(html)) = (item.text(), html) else { return };
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, format!("{HTML_MARK}{html}")));
        if cut {
            let delete = RichCommand::Delete { direction: MoveDirection::Backward, unit: MoveUnit::Grapheme };
            self.command(delete, window, cx);
        }
        cx.stop_propagation();
    }

    // The editor, with the clipboard as other programs share it.
    pub(super) fn body_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Light view: the message is written on white in a dark theme too, as it is read.
        let light = cx.theme().is_dark() && self.mail.upgrade().is_some_and(|mail| mail.read(cx).settings.light_mail);
        if self.light.replace(light) != light {
            let theme =
                if light { ThemeSource::Explicit(Box::new(RichTheme::light())) } else { ThemeSource::FollowApp };
            self.body
                .update(cx, |body, cx| body.configure(ViewConfigPatch::new().with_theme(ConfigChange::Set(theme)), cx));
        }
        div()
            .when(light, |body| body.bg(gpui::white()))
            .flex_1()
            .min_h(px(120.))
            .capture_action(cx.listener(Composer::paste))
            .capture_action(cx.listener(|composer, _: &CopyRich, window, cx| composer.copy(false, window, cx)))
            .capture_action(cx.listener(|composer, _: &CutRich, window, cx| composer.copy(true, window, cx)))
            .child(RichEditor::new(&self.body).size_full())
    }

    // The formatting buttons, for the composer's bar and the main window's ribbon alike.
    pub(crate) fn mark_buttons(&self, size: Size, cx: &App) -> Vec<Button> {
        let style = self.current(cx);
        let shortcut = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let keyed = |name: String, key: &str| format!("{name} ({shortcut}{key})");
        [
            ("bold", IconName::Bold, MarkKind::Bold, keyed(t!("composer.format.bold"), "B")),
            ("italic", IconName::Italic, MarkKind::Italic, keyed(t!("composer.format.italic"), "I")),
            ("underline", IconName::Underline, MarkKind::Underline, keyed(t!("composer.format.underline"), "U")),
            ("strike", IconName::Strikethrough, MarkKind::Strikethrough, t!("composer.format.strike")),
        ]
        .into_iter()
        .map(|(id, icon, mark, tip)| {
            size(Button::new(id))
                .icon(icon)
                .selected(style.is_mark_active(mark))
                .tooltip(tip)
                .on_click(self.act(move |this, window, cx| this.command(RichCommand::ToggleMark(mark), window, cx)))
        })
        .chain(
            [
                (Paint::Text, "text-color", IconName::Baseline, t!("composer.format.color")),
                (Paint::Highlight, "highlight", IconName::Highlighter, t!("composer.format.highlight")),
            ]
            .map(|(paint, id, icon, tip)| {
                size(Button::new(id)).icon(icon).selected(self.painting == Some(paint)).tooltip(tip).on_click(self.act(
                    move |this, _, cx| {
                        this.painting = if this.painting == Some(paint) { None } else { Some(paint) };
                        cx.notify();
                    },
                ))
            }),
        )
        .chain([size(Button::new("plain"))
            .icon(IconName::RemoveFormatting)
            .tooltip(t!("composer.format.clear"))
            .on_click(self.act(|this, window, cx| this.command(RichCommand::ClearFormatting, window, cx)))])
        .collect()
    }

    pub(crate) fn list_buttons(&self, size: Size, cx: &App) -> [Button; 2] {
        let list = self.current(cx).active_list_kind;
        [
            (ListKind::Bullet, "bullets", IconName::List, t!("composer.format.bullets")),
            (ListKind::Ordered(NumberStyle::Decimal), "numbers", IconName::ListOrdered, t!("composer.format.numbers")),
        ]
        .map(|(kind, id, icon, tip)| {
            size(Button::new(id))
                .icon(icon)
                .selected(list == Some(kind))
                .tooltip(tip)
                .on_click(self.act(move |this, window, cx| this.command(RichCommand::ToggleList(kind), window, cx)))
        })
    }

    pub(crate) fn link_button(&self, button: Button, cx: &App) -> Button {
        button
            .selected(self.current(cx).active_link.is_some())
            .on_click(self.act(|this, window, cx| this.start_link(window, cx)))
    }

    pub(crate) fn picture_button(&self, button: Button) -> Button {
        button.on_click(self.act(|this, window, cx| this.pick_pictures(window, cx)))
    }

    pub(crate) fn font_buttons(&self, size: Size) -> [AnyElement; 2] {
        let composer = self.this.clone();
        let pick = move |font: rich::Font| {
            let composer = composer.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = composer.update(cx, |this, cx| this.set_font(font.clone(), cx));
            }
        };
        let font = self.font.clone();
        let families = size(Button::new("font"))
            .label(font.family.clone().unwrap_or_else(|| t!("composer.format.font.reader")))
            .tooltip(t!("composer.format.font"))
            .dropdown_menu({
                let (font, pick) = (font.clone(), pick.clone());
                move |menu, _, _| {
                    let reader = rich::Font { family: None, ..font.clone() };
                    let menu = menu
                        .item(
                            PopupMenuItem::new(t!("composer.format.font.reader"))
                                .checked(font.family.is_none())
                                .on_click(pick(reader)),
                        )
                        .separator();
                    rich::FONTS.iter().fold(menu, |menu, (name, _)| {
                        let chosen = rich::Font { family: Some(name.to_string()), ..font.clone() };
                        menu.item(
                            PopupMenuItem::new(*name)
                                .checked(font.family.as_deref() == Some(*name))
                                .on_click(pick(chosen)),
                        )
                    })
                }
            });
        let sizes = size(Button::new("font-size"))
            .label(font.size.map_or_else(|| t!("composer.format.size.reader"), |size| size.to_string()))
            .tooltip(t!("composer.format.size"))
            .dropdown_menu(move |menu, _, _| {
                let reader = rich::Font { size: None, ..font.clone() };
                let menu = menu
                    .item(
                        PopupMenuItem::new(t!("composer.format.size.reader"))
                            .checked(font.size.is_none())
                            .on_click(pick(reader)),
                    )
                    .separator();
                rich::SIZES.iter().fold(menu, |menu, size| {
                    let chosen = rich::Font { size: Some(*size), ..font.clone() };
                    menu.item(
                        PopupMenuItem::new(size.to_string()).checked(font.size == Some(*size)).on_click(pick(chosen)),
                    )
                })
            });
        [families.into_any_element(), sizes.into_any_element()]
    }

    // The bar over the body, left out while the main window's ribbon holds its buttons; the link and colour rows stay.
    pub(super) fn format_bar(&self, bar: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let size: Size = |button| button.ghost().xsmall();
        let line = || div().w(px(1.)).h(px(16.)).mx_1().bg(border).into_any_element();
        let mut marks = self.mark_buttons(size, cx);
        let mut paints = marks.split_off(4);
        let clear = paints.pop();
        let bar = bar.then(|| {
            h_flex()
                .px_2()
                .py_1()
                .gap_0p5()
                .border_b_1()
                .border_color(border)
                .children(self.font_buttons(size))
                .child(line())
                .children(marks)
                .child(line())
                .children(self.list_buttons(size, cx))
                .child(line())
                .child(self.link_button(
                    size(Button::new("link")).icon(IconName::Link).tooltip(t!("composer.format.link")),
                    cx,
                ))
                .child(line())
                .children(paints)
                .child(line())
                .child(self.picture_button(
                    size(Button::new("picture")).icon(IconName::ImagePlus).tooltip(t!("composer.format.picture")),
                ))
                .children(clear)
        });
        let linking = self.linking.as_ref().map(|input| {
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .border_b_1()
                .border_color(border)
                .child(div().text_sm().child(t!("composer.format.link.address")))
                .child(div().flex_1().child(Input::new(input).small()))
                .child(
                    Button::new("link-apply")
                        .primary()
                        .xsmall()
                        .label(t!("composer.format.link.apply"))
                        .on_click(cx.listener(|this, _, window, cx| this.finish_link(true, window, cx))),
                )
                .child(
                    Button::new("link-remove")
                        .ghost()
                        .xsmall()
                        .label(t!("composer.format.link.remove"))
                        .on_click(cx.listener(|this, _, window, cx| this.finish_link(false, window, cx))),
                )
                .child(
                    Button::new("link-cancel")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(t!("common.close"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            (this.linking, this._link) = (None, None);
                            cx.notify();
                        })),
                )
        });
        let painting = self.painting.map(|paint| {
            let colors: &[u32] = match paint {
                Paint::Text => &rich::TEXT_COLORS,
                Paint::Highlight => &rich::HIGHLIGHTS,
            };
            h_flex()
                .px_3()
                .py_1()
                .gap_1p5()
                .border_b_1()
                .border_color(border)
                .children(colors.iter().map(|&color| {
                    div()
                        .id(("swatch", color))
                        .size(px(18.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(border)
                        .bg(rgb(color))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| this.paint(paint, Some(color), window, cx)))
                }))
                .child(
                    Button::new("no-color")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Ban)
                        .label(t!("composer.format.color.none"))
                        .on_click(cx.listener(move |this, _, window, cx| this.paint(paint, None, window, cx))),
                )
        });
        v_flex().children(bar).children(linking).children(painting)
    }
}

#[cfg(test)]
mod tests {
    use super::document;
    use gpui_rich::prelude::{Document, DocumentCodec, HtmlCodec};
    use sm_core::rich;

    fn encoded(document: &Document) -> String {
        HtmlCodec::new(false).encode(document).unwrap().as_str().to_string()
    }

    #[test]
    fn a_reply_comes_back_the_same_from_drafts() {
        let quote = sm_core::respond::quote_html(
            &["On Tue, Ada wrote:".into()],
            "<html><body><p style=\"color:#336699\">Hi &middot; <b>there</b></p><table><tr><td>a</td></tr></table></body></html>",
            true,
        );
        let opening = rich::paragraphs("Thanks\n\n-- \nRoland") + &quote;
        let written = encoded(&document(&opening));
        assert!(written.contains("<p>-- </p><p>Roland</p>"), "{written}");
        let font = rich::Font { family: Some("Georgia".into()), size: Some(12) };
        let sent = rich::message_html(&written, &font).unwrap();
        assert_eq!(rich::font_of(&sent), font);
        assert_eq!(encoded(&document(&rich::unwrapped(&sent))), written);
        assert_eq!(rich::message_html(&encoded(&document(&rich::paragraphs("just text"))), &Default::default()), None);
    }
}
