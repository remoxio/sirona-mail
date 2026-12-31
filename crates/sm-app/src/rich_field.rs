// Formatted text in a field of a settings page: the composer's editor page with a few buttons, pictures kept inside
// the HTML.
use std::path::Path;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_web::{WebView, WebViewEvent};
use sm_core::{rich, t};

use crate::web::{self, Caret, EditorReport, call, css};

// A signature's logo, not a photo album.
const MOST_BYTES: u64 = 512 * 1024;
const PICTURE_WIDTH: u32 = 480;

type Then = Box<dyn FnOnce(String, String, &mut Window, &mut App)>;

pub struct RichField {
    view: Option<(Entity<WebView>, Subscription)>,
    failed: bool,
    // As last told by the page.
    html: String,
    text: String,
    caret: Caret,
    linking: Option<(Entity<InputState>, Subscription)>,
    problem: Option<String>,
    height: Pixels,
    then: Option<Then>,
}

impl RichField {
    pub fn new(html: String, height: Pixels) -> Self {
        let text = sm_core::mime::text_of_html(&html);
        Self {
            view: None,
            failed: false,
            html,
            text,
            caret: Caret::default(),
            linking: None,
            problem: None,
            height,
            then: None,
        }
    }

    fn script(&self, script: &str, cx: &App) {
        if let Some((view, _)) = &self.view {
            view.read(cx).run(script);
        }
    }

    // The HTML and its text, with the last keys in, which the page may still have to tell.
    pub fn read(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(String, String, &mut Window, &mut App) + 'static,
    ) {
        if self.view.is_none() {
            return then(self.html.clone(), self.text.clone(), window, cx);
        }
        self.then = Some(Box::new(then));
        self.script(&call!("read"), cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let _ = this.update_in(cx, |this, window, cx| this.answer(window, cx));
        })
        .detach();
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(then) = self.then.take() {
            let (html, text) = (self.html.clone(), self.text.clone());
            window.defer(cx, move |window, cx| then(html, text, window, cx));
        }
    }

    fn open_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let html = include_str!("composer/editor.html").replace("BACKGROUND", &css(gpui::white())).replace("THEME", "");
        // The account's own text, so its pictures may come from the web.
        let view = web::open(&html, Arc::new(web::picture), cx);
        self.failed = view.is_none();
        let Some(view) = view else { return };
        let events = cx.subscribe_in(&view, window, |this, _, event: &WebViewEvent, window, cx| match event {
            WebViewEvent::Loaded => {
                let own = this.html.is_empty().then(String::new);
                let draft = own.is_none().then(|| this.html.clone());
                let opening = serde_json::json!({ "own": own, "quoted": null, "draft": draft, "font": "" });
                this.script(include_str!("composer/editor.js"), cx);
                this.script(&call!("open", opening), cx);
            }
            WebViewEvent::Message(message) => match serde_json::from_str(message) {
                Ok(EditorReport::Caret(caret)) => {
                    this.caret = caret;
                    cx.notify();
                }
                Ok(EditorReport::Body { html, text, asked, .. }) => {
                    (this.html, this.text) = (html, text);
                    if asked {
                        this.answer(window, cx);
                    }
                }
                Ok(EditorReport::Words { .. }) => {}
                Err(error) => eprintln!("the editor's page answered something else: {error}"),
            },
            WebViewEvent::PastedImage(image) => {
                this.insert(image.format.mime_type(), &image.bytes, cx);
            }
            WebViewEvent::Link(_) | WebViewEvent::Printed(_) => {}
            WebViewEvent::Crashed => {
                this.view = None;
                cx.notify();
            }
        });
        self.view = Some((view, events));
    }

    fn insert(&mut self, mime: &str, bytes: &[u8], cx: &mut Context<Self>) {
        self.problem = None;
        if bytes.len() as u64 > MOST_BYTES {
            self.problem = Some(t!("rich.picture_too_large", size = crate::attachments_view::size_text(MOST_BYTES)));
            return cx.notify();
        }
        let size = image::load_from_memory(bytes).map_or(String::new(), |picture| {
            let shown = picture.width().min(PICTURE_WIDTH);
            format!(" width=\"{shown}\" height=\"{}\"", picture.height() * shown / picture.width().max(1))
        });
        self.script(&call!("insert", format!("<img src=\"{}\"{size}>", rich::data_url(mime, bytes))), cx);
    }

    fn pick_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("composer.format.picture").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update_in(cx, |this, _, cx| this.insert_file(&paths[0], cx));
        })
        .detach();
    }

    fn insert_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let kind = mime_guess::from_path(path).first().filter(|kind| kind.type_() == "image");
        match (kind, std::fs::read(path)) {
            (None, _) => self.problem = Some(t!("composer.format.picture.not_image", name = name)),
            (_, Err(error)) => self.problem = Some(format!("{name}: {error}")),
            (Some(kind), Ok(bytes)) => return self.insert(kind.essence_str(), &bytes, cx),
        }
        cx.notify();
    }

    fn start_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("https://"));
        let known = self.caret.link.clone().unwrap_or_default();
        input.update(cx, |input, cx| {
            input.set_value(known, window, cx);
            input.focus(window, cx);
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.finish_link(cx);
            }
        });
        self.linking = Some((input, enter));
        cx.notify();
    }

    // An emptied address takes the link away.
    fn finish_link(&mut self, cx: &mut Context<Self>) {
        let Some((input, _)) = self.linking.take() else { return };
        let target = rich::link_target(&input.read(cx).value());
        let shown = target.as_deref().map(|href| href.trim_start_matches("mailto:"));
        self.script(&call!("link", target, shown), cx);
        cx.notify();
    }

    fn bar(&self, cx: &Context<Self>) -> Div {
        let now = &self.caret;
        let mark = |id: &'static str, icon: IconName, command: &'static str, on: bool, tip: String| {
            Button::new(id)
                .ghost()
                .tool_button()
                .small()
                .icon(icon)
                .selected(on)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.script(&call!("exec", command, None::<&str>), cx)))
        };
        let swatch = |color: u32| {
            div()
                .id(("rich-color", color))
                .size(px(16.))
                .rounded(px(3.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(rgb(color))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.script(&call!("exec", "foreColor", format!("#{color:06x}")), cx)
                }))
        };
        h_flex()
            .px_2()
            .py_1()
            .gap_0p5()
            .flex_wrap()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(mark("rich-bold", IconName::Bold, "bold", now.bold, t!("composer.format.bold")))
            .child(mark("rich-italic", IconName::Italic, "italic", now.italic, t!("composer.format.italic")))
            .child(mark("rich-under", IconName::Underline, "underline", now.underline, t!("composer.format.underline")))
            .child(mark("rich-dots", IconName::List, "insertUnorderedList", now.bullets, t!("composer.format.bullets")))
            .child(mark(
                "rich-numbers",
                IconName::ListOrdered,
                "insertOrderedList",
                now.numbers,
                t!("composer.format.numbers"),
            ))
            .child(
                Button::new("rich-link")
                    .ghost()
                    .tool_button()
                    .small()
                    .icon(IconName::Link)
                    .selected(now.link.is_some())
                    .tooltip(t!("composer.format.link"))
                    .on_click(cx.listener(|this, _, window, cx| this.start_link(window, cx))),
            )
            .child(
                Button::new("rich-picture")
                    .ghost()
                    .tool_button()
                    .small()
                    .icon(IconName::ImagePlus)
                    .tooltip(t!("composer.format.picture"))
                    .on_click(cx.listener(|this, _, window, cx| this.pick_picture(window, cx))),
            )
            .child(mark("rich-plain", IconName::RemoveFormatting, "removeFormat", false, t!("composer.format.clear")))
            .child(h_flex().pl_2().gap_1().children(rich::TEXT_COLORS.map(swatch)))
    }
}

impl Render for RichField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.view.is_none() && !self.failed {
            self.open_page(window, cx);
        }
        let (border, danger) = (cx.theme().border, cx.theme().danger);
        let linking = self.linking.as_ref().map(|(input, _)| {
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .border_b_1()
                .border_color(border)
                .child(t!("composer.format.link.address"))
                .child(div().flex_1().child(Input::new(input)))
                .child(
                    Button::new("rich-link-apply")
                        .primary()
                        .label(t!("composer.format.link.apply"))
                        .on_click(cx.listener(|this, _, _, cx| this.finish_link(cx))),
                )
        });
        v_flex()
            .w_full()
            .border_1()
            .border_color(border)
            .rounded(px(6.))
            .overflow_hidden()
            .child(self.bar(cx))
            .children(linking)
            .child(
                div()
                    .h(self.height)
                    .bg(gpui::white())
                    .children(self.view.as_ref().map(|(view, _)| view.clone()))
                    .when(self.failed, |body| {
                        body.child(div().p_4().text_color(danger).child(t!("composer.no_editor")))
                    }),
            )
            .children(self.problem.clone().map(|problem| div().px_3().py_1().text_color(danger).child(problem)))
    }
}
