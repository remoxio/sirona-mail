// The body as a page in Chromium (editor.html, editor.js). The page has the text; what it last told is kept here.

use super::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

use gpui_web::{WebView, WebViewEvent};
use serde::Deserialize;
use sm_core::respond::Quoted;
use sm_core::rich;

type Then = Box<dyn FnOnce(&mut Composer, &mut Window, &mut Context<Composer>)>;

// Pictures sent with the message, by Content-ID, shown from their files; a quote's from the web when let in.
#[derive(Clone, Default)]
pub(super) struct Pictures(Arc<RwLock<HashMap<String, PathBuf>>>, bool);

impl Pictures {
    pub(super) fn new(remote: bool) -> Self {
        Self(Default::default(), remote)
    }

    pub(super) fn add(&self, name: &str, path: &Path) {
        self.0.write().unwrap().insert(rich::picture_id(name), path.to_path_buf());
    }

    fn load(&self, url: &str) -> Option<(String, Vec<u8>)> {
        if let Some(id) = url.strip_prefix("cid:") {
            let path = self.0.read().unwrap().get(id).cloned()?;
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            return Some((mime.essence_str().to_string(), std::fs::read(path).ok()?));
        }
        let bytes = self.1.then(|| sm_html::picture(url)).flatten()?;
        let kind = image::guess_format(&bytes).map_or("image/svg+xml", |format| format.to_mime_type());
        Some((kind.to_string(), bytes))
    }
}

// What a message starts with: one taken up again, or new text with an original under it.
#[derive(Default)]
pub(super) struct Opening {
    pub(super) own: String,
    pub(super) quoted: Option<Quoted>,
    pub(super) draft: Option<String>,
}

// What the formatting buttons show.
#[derive(Clone, Default, PartialEq, Deserialize)]
pub(super) struct Caret {
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) strike: bool,
    pub(super) bullets: bool,
    pub(super) numbers: bool,
    pub(super) link: Option<String>,
    pub(super) selected: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Report {
    Caret(Caret),
    Body {
        html: String,
        text: String,
        // Put there by the app, not written.
        #[serde(default)]
        settled: bool,
        #[serde(default)]
        asked: bool,
    },
    Words {
        check: u64,
        lines: Vec<String>,
    },
}

#[derive(Default)]
pub(super) struct Page {
    // Opened when first shown: tabs restored at the start cost nothing until then.
    view: Option<(Entity<WebView>, Subscription)>,
    failed: bool,
    // Just read for closing.
    read: bool,
    opening: Opening,
    focus: bool,
    pub(super) caret: Caret,
    pub(super) html: String,
    pub(super) text: String,
    then: Option<Then>,
    window: Option<AnyWindowHandle>,
    theme: Option<(bool, Hsla)>,
}

impl Page {
    pub(super) fn new(opening: Opening, text: String) -> Self {
        let quoted = opening.quoted.as_ref().map(|quoted| quoted.html.as_str()).unwrap_or_default();
        let html = opening.draft.clone().unwrap_or_else(|| format!("{}{quoted}", opening.own));
        Self { opening, html, text, ..Self::default() }
    }
}

// A script's call with its values as JSON.
macro_rules! call {
    ($name:literal $(, $value:expr)*) => {
{
        let values: &[String] = &[$(serde_json::json!($value).to_string()),*];
        format!(concat!("sirona.", $name, "({})"), values.join(","))
    }
    };
}
pub(super) use call;

fn css(color: Hsla) -> String {
    let color = color.to_rgb();
    let part = |part: f32| (part * 255.).round() as u8;
    format!("rgb({},{},{})", part(color.r), part(color.g), part(color.b))
}

// Bytes to JavaScript's UTF-16 units.
fn units(text: &str, range: std::ops::Range<usize>) -> [usize; 2] {
    let start = text[..range.start].encode_utf16().count();
    [start, start + text[range].encode_utf16().count()]
}

impl Composer {
    pub(super) fn script(&self, script: &str, cx: &App) {
        if let Some((view, _)) = &self.page.view {
            view.read(cx).run(script);
        }
    }

    // A script of a button's, and back to writing.
    pub(super) fn command(&mut self, script: String, window: &mut Window, cx: &mut Context<Self>) {
        self.script(&script, cx);
        self.focus_body(window, cx);
        cx.notify();
    }

    pub(super) fn focus_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page.view {
            Some((view, _)) => window.focus(&view.focus_handle(cx), cx),
            None => self.page.focus = true,
        }
    }

    // With the last keys in, which the page may still have to tell.
    pub(super) fn when_read(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.page.view.is_none() {
            return then(self, window, cx);
        }
        self.page.then = Some(Box::new(then));
        self.read(cx);
    }

    // Goes on without the page's answer when that takes too long.
    fn read(&self, cx: &mut Context<Self>) {
        self.script(&call!("read"), cx);
        let window = self.page.window;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let _ = window?.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    if let Some(then) = this.page.then.take() {
                        then(this, window, cx);
                    }
                })
            });
            Some(())
        })
        .detach();
    }

    // Closes itself once the last keys are in and kept; false when there is no page to wait for.
    pub(super) fn close_when_read(&mut self, cx: &mut Context<Self>) -> bool {
        if self.page.view.is_none() || std::mem::take(&mut self.page.read) {
            return false;
        }
        if self.page.then.is_none() {
            self.page.then = Some(Box::new(|this, window, cx| {
                this.page.read = true;
                if this.may_close(cx) {
                    this.close(window, cx);
                }
            }));
            self.read(cx);
        }
        true
    }

    fn open_page(&mut self, dark: bool, background: Hsla, window: &mut Window, cx: &mut Context<Self>) {
        let html = include_str!("editor.html")
            .replace("BACKGROUND", &css(background))
            .replace("THEME", if dark { "dark" } else { "" });
        let Ok(folder) = self.mail.read_with(cx, |mail, _| mail.profile.file("cache").join("chromium")) else { return };
        let pictures = self.pictures.clone();
        let view = WebView::open(&html, &folder, Arc::new(move |url: &str| pictures.load(url)), cx);
        self.page.failed = view.is_none();
        let Some(view) = view else { return };
        let events = cx.subscribe_in(&view, window, |this, _, event: &WebViewEvent, window, cx| match event {
            WebViewEvent::Loaded => this.fill(cx),
            WebViewEvent::Message(message) => match serde_json::from_str(message) {
                Ok(report) => this.told(report, window, cx),
                Err(error) => eprintln!("the editor's page answered something else: {error}"),
            },
            WebViewEvent::PastedImage(image) => this.paste_picture(image, window, cx),
            WebViewEvent::Link(_) => {}
            // Opened again with what it last told.
            WebViewEvent::Crashed => {
                this.page.opening = Opening { draft: Some(this.page.html.clone()), ..Opening::default() };
                (this.page.view, this.page.focus) = (None, true);
                cx.notify();
            }
        });
        if std::mem::take(&mut self.page.focus) {
            window.focus(&view.focus_handle(cx), cx);
        }
        (self.page.view, self.page.theme) = (Some((view, events)), Some((dark, background)));
        self.page.window = Some(window.window_handle());
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        let Opening { own, quoted, draft } = std::mem::take(&mut self.page.opening);
        let opening = serde_json::json!({ "own": own, "quoted": quoted, "draft": draft, "font": self.font.css() });
        self.script(include_str!("editor.js"), cx);
        self.script(&call!("open", opening), cx);
    }

    fn told(&mut self, report: Report, window: &mut Window, cx: &mut Context<Self>) {
        match report {
            Report::Caret(caret) => {
                if std::mem::replace(&mut self.page.caret, caret.clone()) != caret {
                    cx.notify();
                }
            }
            Report::Body { html, text, settled, asked } => {
                let (fresh, kept) = (settled && !self.written(cx), settled && self.snapshot(cx) == self.saved);
                (self.page.html, self.page.text) = (html, text);
                if fresh {
                    self.untouched = self.snapshot(cx);
                }
                if kept {
                    self.saved = self.snapshot(cx);
                }
                if let Some(then) = self.page.then.take_if(|_| asked) {
                    then(self, window, cx);
                }
            }
            Report::Words { check, lines } => self.spell(check, lines, cx),
        }
    }

    fn spell(&self, check: u64, lines: Vec<String>, cx: &mut Context<Self>) {
        let speller = cx.global::<crate::spelling::Speller>().clone();
        if !speller.loaded() {
            return cx
                .spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    let _ = this.update(cx, |this, cx| this.script(&call!("spell"), cx));
                })
                .detach();
        }
        let wrong: Vec<Vec<[usize; 2]>> = lines
            .iter()
            .map(|line| speller.misspelled(line).into_iter().map(|range| units(line, range)).collect())
            .collect();
        self.script(&call!("mark", check, wrong), cx);
    }

    pub(super) fn body_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Light view: the message is written on white in a dark theme too, as it is read.
        let light = self.mail.upgrade().is_some_and(|mail| mail.read(cx).settings.light_mail);
        let dark = cx.theme().is_dark() && !light;
        let background = if dark { cx.theme().background } else { gpui::white() };
        if self.page.view.is_none() && !self.page.failed {
            self.open_page(dark, background, window, cx);
        }
        if self.page.view.is_some() && self.page.theme.replace((dark, background)) != Some((dark, background)) {
            self.script(&call!("theme", dark, css(background)), cx);
        }
        div()
            .flex_1()
            .min_h(px(120.))
            .bg(background)
            .children(self.page.view.as_ref().map(|(view, _)| view.clone()))
            .when(self.page.failed, |body| {
                body.child(div().p_4().text_color(cx.theme().danger).child(t!("composer.no_editor")))
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_as_javascript_does() {
        assert_eq!(super::units("ő😀 wrng", 7..11), [4, 8]);
    }

    #[test]
    fn calls_with_json() {
        assert_eq!(call!("exec", "bold"), "sirona.exec(\"bold\")");
        assert_eq!(call!("theme", true, "a\"b"), "sirona.theme(true,\"a\\\"b\")");
        assert_eq!(call!("read"), "sirona.read()");
    }
}
