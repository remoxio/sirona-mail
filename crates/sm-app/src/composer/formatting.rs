// The formatting bar and the styles drawn over the body; the model is sm_core::rich.

use super::*;
use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::component::input::{Paste, TextDecoration};
use sm_core::rich::{self, Mark, Paint, Style};

actions!(composer, [Bold, Italic, Underline]);

// How the Linux clipboard carries HTML beside the text (gpui-pre-linux's clipboard_html).
const HTML_MARK: &str = "text/html\n";

fn highlight(style: &Style, link: Hsla) -> HighlightStyle {
    let line = UnderlineStyle { thickness: px(1.), color: None, wavy: false };
    HighlightStyle {
        font_weight: style.bold.then_some(FontWeight::BOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        underline: (style.underline || style.link.is_some()).then_some(line),
        strikethrough: style.strike.then_some(StrikethroughStyle { thickness: px(1.), color: None }),
        // On a highlight, text as the recipient sees it on white.
        color: match (&style.link, style.color, style.highlight) {
            (Some(_), _, _) => Some(link),
            (_, Some(color), _) => Some(rgb(color).into()),
            (_, None, Some(_)) => Some(rgb(0x000000).into()),
            _ => None,
        },
        background_color: style.highlight.map(|color| rgb(color).into()),
        ..HighlightStyle::default()
    }
}

impl Composer {
    // Follows every change of the body, and carries a list on after a line break.
    pub(super) fn body_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.body.read(cx).value().to_string();
        if text == self.last {
            return;
        }
        let old = std::mem::replace(&mut self.last, text.clone());
        self.history.edited(&mut self.rich, &old, &text, self.pending.take());
        let cursor = self.body.read(cx).cursor();
        if text.len() == old.len() + 1
            && text[..cursor].ends_with('\n')
            && let Some((range, mark)) = rich::continue_list(&text, cursor)
        {
            self.edit_body(range, &mark, window, cx);
        }
        self.show_styles(cx);
    }

    // After the body was set whole: what changed stays unformatted.
    pub(super) fn body_set(&mut self, cx: &mut Context<Self>) {
        let text = self.body.read(cx).value().to_string();
        let old = std::mem::replace(&mut self.last, text.clone());
        self.rich.edited(&old, &text, Some(Style::default()));
        self.show_styles(cx);
    }

    pub(super) fn edit_body(&mut self, range: Range<usize>, with: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.last.replace_range(range.clone(), with);
        self.rich.replaced(range.clone(), with.len(), Style::default());
        let with = with.to_string();
        self.body.update(cx, |body, cx| {
            body.set_selected_range(range, cx);
            body.replace(with, window, cx);
        });
    }

    pub(super) fn show_styles(&mut self, cx: &mut Context<Self>) {
        self.history.keep(&self.last, &self.rich);
        let link = cx.theme().link;
        let decorations = self
            .rich
            .spans()
            .iter()
            .map(|(range, style)| TextDecoration::new(range.clone(), highlight(style, link)))
            .collect();
        self.body.update(cx, |body, cx| body.set_decorations(decorations, cx));
        cx.notify();
    }

    fn current(&self, cx: &App) -> Style {
        let range = self.body.read(cx).selected_range();
        match &self.pending {
            Some(style) => style.clone(),
            None if range.is_empty() => self.rich.typing_at(range.start),
            None => self.rich.style_at(range.start),
        }
    }

    pub(super) fn toggle(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.body.read(cx).selected_range();
        if range.is_empty() {
            let mut style = self.current(cx);
            style.set(mark, !style.has(mark));
            self.pending = Some(style);
        } else {
            self.rich.toggle(range, mark);
            self.show_styles(cx);
        }
        self.body.update(cx, |body, cx| body.focus(window, cx));
        cx.notify();
    }

    fn paint(&mut self, paint: Paint, color: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.body.read(cx).selected_range();
        if range.is_empty() {
            let mut style = self.current(cx);
            style.set_paint(paint, color);
            self.pending = Some(style);
        } else {
            self.rich.set_paint(range, paint, color);
            self.show_styles(cx);
        }
        self.painting = None;
        self.body.update(cx, |body, cx| body.focus(window, cx));
        cx.notify();
    }

    fn list(&mut self, numbered: bool, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.body.read(cx).selected_range();
        for (range, mark) in rich::toggle_list(&self.last, range, numbered) {
            self.edit_body(range, &mark, window, cx);
        }
        self.show_styles(cx);
        self.body.update(cx, |body, cx| body.focus(window, cx));
    }

    fn clear_formatting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.body.read(cx).selected_range();
        self.rich.clear(range);
        self.pending = None;
        self.show_styles(cx);
        self.body.update(cx, |body, cx| body.focus(window, cx));
    }

    // The selection, or the link the cursor is in.
    fn start_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut range = self.body.read(cx).selected_range();
        let at = self.rich.spans().iter().find(|(span, style)| {
            style.link.is_some()
                && span.start <= range.start
                && range.end <= span.end
                && !(range.is_empty() && span.end == range.start)
        });
        let known = at.and_then(|(span, style)| {
            if range.is_empty() {
                range = span.clone();
            }
            style.link.clone()
        });
        let selected = self.last[range.clone()].to_string();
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
        self.linking = Some((range, input));
        cx.notify();
    }

    fn finish_link(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((mut range, input)) = self.linking.take() else { return };
        self._link = None;
        let target = if keep { rich::link_target(&input.read(cx).value()) } else { None };
        if range.is_empty()
            && let Some(target) = &target
        {
            let shown = target.trim_start_matches("mailto:").to_string();
            self.edit_body(range.clone(), &shown, window, cx);
            range = range.start..range.start + shown.len();
        }
        let end = range.end;
        self.rich.set_link(range, target);
        self.show_styles(cx);
        self.body.update(cx, |body, cx| {
            body.set_selected_range(end..end, cx);
            body.focus(window, cx);
        });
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

    // Each picture is attached and shown in the text as its name, which the HTML turns into the picture.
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
        let mut at = self.body.read(cx).selected_range();
        for path in &attached {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let (shown, link) = rich::picture(&name);
            self.edit_body(at.clone(), &shown, window, cx);
            let range = at.start..at.start + shown.len();
            self.rich.set_link(range.clone(), Some(link));
            at = range.end..range.end;
        }
        self.show_styles(cx);
        self.body.update(cx, |body, cx| {
            body.set_selected_range(at, cx);
            body.focus(window, cx);
        });
    }

    // For the whole message, and the next ones.
    fn set_font(&mut self, font: rich::Font, cx: &mut Context<Self>) {
        self.font = font.clone();
        let _ = self.mail.update(cx, |mail, _| {
            mail.settings.font = font;
            let _ = sm_engine::save_settings(&mail.profile, &mail.settings);
        });
        cx.notify();
    }

    // Formatted text and pictures paste as such; anything else is the text box's.
    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let html = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::String(text) => text.metadata.as_deref()?.strip_prefix(HTML_MARK),
            _ => None,
        });
        if let Some(html) = html {
            let (text, pasted) = rich::pasted(html);
            let range = self.body.read(cx).selected_range();
            self.edit_body(range.clone(), &text, window, cx);
            self.rich.insert(range.start, &pasted);
            self.show_styles(cx);
            return cx.stop_propagation();
        }
        let image = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image),
            _ => None,
        });
        if let Some(image) = image.filter(|_| item.text().is_none()) {
            let name = format!("{}-{:x}.{}", t!("composer.format.pasted"), image.id, image.format.extension());
            let path = std::env::temp_dir().join("sironamail-pasted").join(name);
            let saved = std::fs::create_dir_all(path.parent().unwrap_or(&path))
                .and_then(|_| std::fs::write(&path, &image.bytes));
            match saved {
                Ok(()) => self.insert_pictures(vec![path], window, cx),
                Err(error) => self.problem = Some(error.to_string().into()),
            }
            cx.stop_propagation();
        }
    }

    // A formatted selection is copied with its HTML, so it pastes formatted here and in other programs.
    pub(super) fn copy(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.body.read(cx).selected_range();
        let piece = self.rich.slice(range.clone());
        let Some(html) = rich::html_for(&self.last[range.clone()], &piece, &self.font) else { return };
        let item =
            ClipboardItem::new_string_with_metadata(self.last[range.clone()].to_string(), format!("{HTML_MARK}{html}"));
        cx.write_to_clipboard(item);
        if cut {
            self.edit_body(range, "", window, cx);
            self.show_styles(cx);
        }
        cx.stop_propagation();
    }

    // The formatting buttons, for the composer's bar and the main window's ribbon alike.
    pub(crate) fn mark_buttons(&self, size: Size, cx: &App) -> Vec<Button> {
        let style = self.current(cx);
        let shortcut = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let keyed = |name: String, key: &str| format!("{name} ({shortcut}{key})");
        [
            ("bold", IconName::Bold, Mark::Bold, keyed(t!("composer.format.bold"), "B")),
            ("italic", IconName::Italic, Mark::Italic, keyed(t!("composer.format.italic"), "I")),
            ("underline", IconName::Underline, Mark::Underline, keyed(t!("composer.format.underline"), "U")),
            ("strike", IconName::Strikethrough, Mark::Strike, t!("composer.format.strike")),
        ]
        .into_iter()
        .map(|(id, icon, mark, tip)| {
            size(Button::new(id))
                .icon(icon)
                .selected(style.has(mark))
                .tooltip(tip)
                .on_click(self.act(move |this, window, cx| this.toggle(mark, window, cx)))
        })
        .chain(
            [
                (Paint::Text, "text-color", IconName::Baseline, t!("composer.format.color")),
                (Paint::Highlight, "highlight", IconName::Highlighter, t!("composer.format.highlight")),
            ]
            .map(|(paint, id, icon, tip)| {
                size(Button::new(id))
                    .icon(icon)
                    .selected(style.paint(paint).is_some() || self.painting == Some(paint))
                    .tooltip(tip)
                    .on_click(self.act(move |this, _, cx| {
                        this.painting = if this.painting == Some(paint) { None } else { Some(paint) };
                        cx.notify();
                    }))
            }),
        )
        .chain([size(Button::new("plain"))
            .icon(IconName::RemoveFormatting)
            .tooltip(t!("composer.format.clear"))
            .on_click(self.act(|this, window, cx| this.clear_formatting(window, cx)))])
        .collect()
    }

    pub(crate) fn list_buttons(&self, size: Size) -> [Button; 2] {
        [
            size(Button::new("bullets"))
                .icon(IconName::List)
                .tooltip(t!("composer.format.bullets"))
                .on_click(self.act(|this, window, cx| this.list(false, window, cx))),
            size(Button::new("numbers"))
                .icon(IconName::ListOrdered)
                .tooltip(t!("composer.format.numbers"))
                .on_click(self.act(|this, window, cx| this.list(true, window, cx))),
        ]
    }

    pub(crate) fn link_button(&self, button: Button, cx: &App) -> Button {
        button
            .selected(self.current(cx).link.is_some())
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
        let [marks, paints] = {
            let mut marks = self.mark_buttons(size, cx);
            let rest = marks.split_off(4);
            [marks, rest]
        };
        let mut paints = paints;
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
                .children(self.list_buttons(size))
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
        let linking = self.linking.as_ref().map(|(_, input)| {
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
