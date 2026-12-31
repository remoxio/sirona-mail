// The formatting buttons, and the links and pictures they put into the body.

use super::*;
use crate::web::call;

use sm_core::rich;

// A picture's widest in the body, in pixels.
const PICTURE_WIDTH: u32 = 640;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Paint {
    Text,
    Highlight,
}

// A picture that came without a file, in one to send.
pub(super) fn kept_picture(name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let path = std::env::temp_dir().join("sironamail-pasted").join(name);
    if std::fs::metadata(&path).is_ok_and(|kept| kept.len() == bytes.len() as u64) {
        return Ok(path);
    }
    std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
    std::fs::write(&path, bytes)?;
    Ok(path)
}

impl Composer {
    // Formatted, listed, quoted or with a font: HTML beside the text.
    pub(super) fn html(&self) -> Option<String> {
        rich::message_html(&self.page.html, &self.font)
    }

    fn exec(&mut self, command: &str, value: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.command(call!("exec", command, value), window, cx);
    }

    fn paint(&mut self, paint: Paint, rgb: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing to unset a colour with: plain text is black, no highlight a clear one.
        let css = |none: &str| rgb.map_or(none.to_string(), |rgb| format!("#{rgb:06x}"));
        self.painting = None;
        match paint {
            Paint::Text => self.exec("foreColor", Some(&css("#000000")), window, cx),
            Paint::Highlight => self.exec("hiliteColor", Some(&css("transparent")), window, cx),
        }
    }

    // The link the caret is in, or the selection when it reads like an address.
    fn start_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.page.caret.link.clone();
        let selected = self.page.caret.selected.clone();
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
        // Nothing selected: the address goes in as its own link.
        let shown = target.as_deref().map(|href| href.trim_start_matches("mailto:"));
        self.command(call!("link", target, shown), window, cx);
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
            let size = image::image_dimensions(path).map_or(String::new(), |(width, height)| {
                let shown = width.min(PICTURE_WIDTH);
                format!(" width=\"{shown}\" height=\"{}\"", height * shown / width.max(1))
            });
            let html = format!("<img src=\"{}\" alt=\"{}\"{size}>", rich::picture_src(&name), rich::escape(&name));
            self.command(call!("insert", html), window, cx);
        }
    }

    // For the whole message, and the next ones.
    fn set_font(&mut self, font: rich::Font, cx: &mut Context<Self>) {
        self.font = font.clone();
        self.script(&call!("font", font.css()), cx);
        let _ = self.mail.update(cx, |mail, _| {
            mail.settings.font = font;
            let _ = sm_engine::save_settings(&mail.profile, &mail.settings);
        });
        cx.notify();
    }

    pub(super) fn paste_picture(&mut self, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("{}-{:x}.{}", t!("composer.format.pasted"), image.id, image.format.extension());
        match kept_picture(&name, &image.bytes) {
            Ok(path) => self.insert_pictures(vec![path], window, cx),
            Err(error) => {
                self.problem = Some(error.to_string().into());
                cx.notify();
            }
        }
    }

    // The formatting buttons, for the composer's bar and the main window's ribbon alike.
    pub(crate) fn mark_buttons(&self, size: Size) -> Vec<Button> {
        let now = &self.page.caret;
        let shortcut = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let keyed = |name: String, key: &str| format!("{name} ({shortcut}{key})");
        [
            ("bold", IconName::Bold, "bold", now.bold, keyed(t!("composer.format.bold"), "B")),
            ("italic", IconName::Italic, "italic", now.italic, keyed(t!("composer.format.italic"), "I")),
            ("underline", IconName::Underline, "underline", now.underline, keyed(t!("composer.format.underline"), "U")),
            ("strike", IconName::Strikethrough, "strikeThrough", now.strike, t!("composer.format.strike")),
        ]
        .into_iter()
        .map(|(id, icon, command, on, tip)| {
            size(crate::ribbon::sized(id))
                .icon(icon)
                .selected(on)
                .tooltip(tip)
                .on_click(self.act(move |this, window, cx| this.exec(command, None, window, cx)))
        })
        .chain(
            [
                (Paint::Text, "text-color", IconName::Baseline, t!("composer.format.color")),
                (Paint::Highlight, "highlight", IconName::Highlighter, t!("composer.format.highlight")),
            ]
            .map(|(paint, id, icon, tip)| {
                size(crate::ribbon::sized(id)).icon(icon).selected(self.painting == Some(paint)).tooltip(tip).on_click(
                    self.act(move |this, _, cx| {
                        this.painting = if this.painting == Some(paint) { None } else { Some(paint) };
                        cx.notify();
                    }),
                )
            }),
        )
        .chain([size(crate::ribbon::sized("plain"))
            .icon(IconName::RemoveFormatting)
            .tooltip(t!("composer.format.clear"))
            .on_click(self.act(|this, window, cx| this.exec("removeFormat", None, window, cx)))])
        .collect()
    }

    pub(crate) fn list_buttons(&self, size: Size) -> [Button; 2] {
        let now = &self.page.caret;
        [
            ("insertUnorderedList", now.bullets, "bullets", IconName::List, t!("composer.format.bullets")),
            ("insertOrderedList", now.numbers, "numbers", IconName::ListOrdered, t!("composer.format.numbers")),
        ]
        .map(|(command, on, id, icon, tip)| {
            size(crate::ribbon::sized(id))
                .icon(icon)
                .selected(on)
                .tooltip(tip)
                .on_click(self.act(move |this, window, cx| this.exec(command, None, window, cx)))
        })
    }

    pub(crate) fn link_button(&self, button: Button) -> Button {
        button
            .selected(self.page.caret.link.is_some())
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
        let families = size(crate::ribbon::sized("font"))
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
        let sizes = size(crate::ribbon::sized("font-size"))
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
        let size: Size = |button| button.ghost().small();
        let line = || div().w(px(1.)).h(px(16.)).mx_1().bg(border).into_any_element();
        let mut marks = self.mark_buttons(size);
        let mut paints = marks.split_off(4);
        let clear = paints.pop();
        let bar = bar.then(|| {
            h_flex()
                .flex_wrap()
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
                    size(crate::ribbon::sized("link")).icon(IconName::Link).tooltip(t!("composer.format.link")),
                ))
                .child(line())
                .children(paints)
                .child(line())
                .child(
                    self.picture_button(
                        size(crate::ribbon::sized("picture"))
                            .icon(IconName::ImagePlus)
                            .tooltip(t!("composer.format.picture")),
                    ),
                )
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
                .child(div().flex_1().child(Input::new(input)))
                .child(
                    crate::ribbon::sized("link-apply")
                        .primary()
                        .small()
                        .label(t!("composer.format.link.apply"))
                        .on_click(cx.listener(|this, _, window, cx| this.finish_link(true, window, cx))),
                )
                .child(
                    crate::ribbon::sized("link-remove")
                        .ghost()
                        .small()
                        .label(t!("composer.format.link.remove"))
                        .on_click(cx.listener(|this, _, window, cx| this.finish_link(false, window, cx))),
                )
                .child(
                    crate::ribbon::sized("link-cancel")
                        .ghost()
                        .small()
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
                    crate::ribbon::sized("no-color")
                        .ghost()
                        .small()
                        .icon(IconName::Ban)
                        .label(t!("composer.format.color.none"))
                        .on_click(cx.listener(move |this, _, window, cx| this.paint(paint, None, window, cx))),
                )
        });
        v_flex().children(bar).children(linking).children(painting)
    }
}
