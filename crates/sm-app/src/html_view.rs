// A mail as a page in Chromium (html_view/page.html, page.js), in the reading pane and in a window of its own.
use std::cell::Cell;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::question;
use gpui_web::{WebView, WebViewEvent};
use serde::Deserialize;
use sm_core::MessageBody;
use sm_engine::Settings;

use crate::web::{self, call};
use crate::{MailWindow, loading};

pub type BodyKey = (usize, String, String);

actions!(message, [Copy, SelectAll]);

#[derive(Clone, PartialEq)]
struct Spec {
    key: BodyKey,
    dark: bool,
    remote: bool,
    zoom: u32,
    // The language shown in, when translated.
    translated: Option<String>,
}

struct Page {
    view: Entity<WebView>,
    loaded: bool,
    _events: Subscription,
}

#[derive(Default)]
pub struct HtmlState {
    // One that never gets a web picture and one that does, so no late request of a mail's slips through as
    // another's is let in. Each opened when first needed.
    pages: [Option<Page>; 2],
    // Chromium did not start: mails are shown as text.
    failed: bool,
    // The mail whose page ended Chromium's process last; those that did it twice are shown as text.
    crashed: Option<BodyKey>,
    broken: std::collections::HashSet<BodyKey>,
    wanted: Option<Spec>,
    shown: Option<Spec>,
    // Counts the mails written into a page; reports of earlier ones are late.
    mail: u64,
    blocked: bool,
    fit: f32,
    width: f32,
    selected: bool,
    // The link under the pointer, shown at the viewer's foot.
    hovered: Option<SharedString>,
    pub(crate) remote: std::collections::HashSet<BodyKey>,
    pub top: f32,
    pub restore: Cell<Option<f32>>,
}

#[derive(Deserialize)]
pub struct Report {
    mail: u64,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum What {
    Shown,
    Loaded,
    Blocked,
    Fit { fit: f32, width: f32 },
    Scroll { top: f32 },
    Selected { some: bool },
    Hover { url: Option<String> },
    Link { url: String, text: String },
    Zoom { up: bool },
}

pub const SCRIPT: &str = include_str!("html_view/page.js");

pub fn template(remote: bool, background: Hsla) -> String {
    include_str!("html_view/page.html")
        .replace("IMAGES", if remote { "data: http: https:" } else { "data:" })
        .replace("BACKGROUND", &web::css(background))
}

pub fn pictures(remote: bool) -> gpui_web::Pictures {
    if remote { std::sync::Arc::new(web::picture) } else { web::no_pictures() }
}

// Only what a mail may lead to; the address is the sender's.
fn openable(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme))
}

fn zoom_step<T: HtmlHost>(
    id: &'static str,
    icon: IconName,
    tip: String,
    steps: i32,
    zoom: u32,
    cx: &mut Context<T>,
) -> Button {
    let to = sm_core::zoom::step(zoom, steps);
    crate::ribbon::sized(id)
        .ghost()
        .small()
        .icon(icon)
        .tooltip(tip)
        .disabled(to == zoom)
        .on_click(cx.listener(move |this, _, _, cx| this.set_zoom(to, cx)))
}

pub trait HtmlHost: Sized + 'static {
    fn html(&self) -> &HtmlState;
    fn html_mut(&mut self) -> &mut HtmlState;
    fn reading(&self) -> &FocusHandle;
    fn settings(&self) -> &Settings;
    fn body(&self, key: &BodyKey) -> Option<&MessageBody>;
    // The body to lay out, if any.
    fn open_key(&self) -> Option<BodyKey>;
    fn page_shown(&mut self, cx: &mut Context<Self>);
    fn always_pictures(&mut self, sender: String, window: &mut Window, cx: &mut Context<Self>);
    fn set_zoom(&mut self, zoom: u32, cx: &mut Context<Self>);
    // The language, HTML and text a body is shown translated in.
    fn translated(&self, _key: &BodyKey) -> Option<(String, Option<String>, String)> {
        None
    }

    fn forced_light(&self, cx: &App) -> bool {
        self.settings().light_mail && cx.theme().is_dark()
    }

    fn text_only(&self, key: &BodyKey) -> bool {
        self.html().failed || self.html().broken.contains(key)
    }

    fn laid_out(&self, key: &BodyKey) -> bool {
        self.text_only(key) || self.html().shown.as_ref().is_some_and(|page| page.key == *key)
    }

    // Web pictures shown: for all mail, this one, or its sender.
    fn remote_pictures(&self, key: &BodyKey) -> bool {
        self.settings().show_pictures
            || self.html().remote.contains(key)
            || sm_core::checks::listed(&self.settings().picture_senders, &self.sender_of(key))
    }

    fn sender_of(&self, key: &BodyKey) -> String {
        let from = self.body(key).and_then(|body| body.headers.from.first());
        from.map(|from| from.address.clone()).unwrap_or_default()
    }

    // Writes the open mail into its page, once that is there; the pages not in use rest.
    fn sync_html(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.open_key().map(|key| Spec {
            remote: self.remote_pictures(&key),
            dark: cx.theme().is_dark() && !self.settings().light_mail,
            zoom: self.settings().mail_zoom,
            translated: self.translated(&key).map(|(to, _, _)| to),
            key,
        });
        let used = |at: usize| {
            let spec = |spec: &Option<Spec>| spec.as_ref().is_some_and(|spec| usize::from(spec.remote) == at);
            wanted.is_some() && (spec(&wanted) || spec(&self.html().shown))
        };
        for (at, page) in self.html().pages.iter().enumerate() {
            if let Some(page) = page {
                page.view.read(cx).hide(!used(at));
            }
        }
        let Some(spec) = wanted else { return };
        if self.text_only(&spec.key) || self.html().wanted.as_ref() == Some(&spec) {
            return;
        }
        let at = usize::from(spec.remote);
        let Some(page) = &self.html().pages[at] else { return self.open_page(spec.remote, window, cx) };
        if !page.loaded {
            return;
        }
        let view = page.view.clone();
        let zoom = spec.zoom as f32 / 100.;
        let before = self.html().wanted.as_ref().filter(|before| before.key == spec.key);
        if before.is_some_and(|before| Spec { zoom: spec.zoom, ..before.clone() } == spec) {
            view.read(cx).run(&call!("zoom", zoom));
            self.html_mut().wanted = Some(spec.clone());
            self.html_mut().shown = self.html().shown.is_some().then_some(spec);
            return;
        }
        let Some(html) = self.page_html(&spec.key, cx) else { return };
        // Shown another way, it stays where it was read.
        let top = match before {
            Some(_) => self.html().top,
            // Sessions of older versions kept it below zero.
            None => self.html().restore.take().unwrap_or_default().abs(),
        };
        let state = self.html_mut();
        state.mail += 1;
        (state.top, state.blocked, state.fit) = (top, false, 1.);
        let look = serde_json::json!({ "dark": spec.dark, "zoom": zoom, "top": top });
        state.wanted = Some(spec);
        let script = call!("open", state.mail, html, look);
        view.read(cx).run(&script);
    }

    fn page_html(&self, key: &BodyKey, cx: &App) -> Option<String> {
        let body = self.body(key)?;
        let (html, text) = match self.translated(key) {
            Some((_, html, text)) => (html, text),
            None => (body.html.clone(), body.text.clone()),
        };
        Some(html.unwrap_or_else(|| {
            let theme = cx.theme();
            let (color, background) = match self.forced_light(cx) {
                true => (black(), white()),
                false => (theme.foreground, theme.background),
            };
            sm_core::mime::page_of_text(&text, &theme.font_family, &web::css(color), &web::css(background))
        }))
    }

    fn open_page(&mut self, remote: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = web::open(&template(remote, cx.theme().background), pictures(remote), cx) else {
            self.html_mut().failed = true;
            return cx.notify();
        };
        let at = usize::from(remote);
        let events = cx.subscribe_in(&view, window, move |this, view, event: &WebViewEvent, window, cx| match event {
            WebViewEvent::Loaded => {
                view.read(cx).run(SCRIPT);
                if let Some(page) = &mut this.html_mut().pages[at] {
                    page.loaded = true;
                }
                cx.notify();
            }
            WebViewEvent::Message(message) => match serde_json::from_str::<Report>(message) {
                Ok(report) if report.mail == this.html().mail => this.told(report.what, window, cx),
                Ok(_) => {}
                Err(error) => eprintln!("the reader's page answered something else: {error}"),
            },
            WebViewEvent::Crashed => {
                let state = this.html_mut();
                (state.pages[at], state.shown) = (None, None);
                let key = state.wanted.take().map(|spec| spec.key);
                if state.crashed == key {
                    state.broken.extend(key.clone());
                }
                state.crashed = key;
                cx.notify();
            }
            // Links are told by the page, with their text; anything else here a mail tried by itself.
            WebViewEvent::Link(_) | WebViewEvent::PastedImage(_) | WebViewEvent::Printed(_) => {}
        });
        self.html_mut().pages[at] = Some(Page { view, loaded: false, _events: events });
    }

    fn told(&mut self, what: What, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.html_mut();
        match what {
            What::Shown => {
                let first = state.shown.as_ref().map(|spec| &spec.key) != state.wanted.as_ref().map(|spec| &spec.key);
                state.shown = state.wanted.clone();
                (state.selected, state.hovered) = (false, None);
                if first {
                    self.page_shown(cx);
                }
            }
            What::Loaded => return,
            What::Blocked => state.blocked = true,
            What::Fit { fit, width } => (state.fit, state.width) = (fit, width),
            What::Scroll { top } => {
                state.top = top;
                return;
            }
            What::Selected { some } => state.selected = some,
            What::Hover { url } => state.hovered = url.map(|url| sm_core::links::cleaned(&url).into()),
            What::Link { url, text } => return self.follow(&url, &text, window, cx),
            What::Zoom { up } => {
                return self.set_zoom(sm_core::zoom::step(self.settings().mail_zoom, if up { 1 } else { -1 }), cx);
            }
        }
        cx.notify();
    }

    fn follow(&self, url: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = sm_core::links::cleaned(url);
        if !openable(&url) {
            return;
        }
        let Some((named, real)) = sm_core::links::misleading(text, &url) else { return cx.open_url(&url) };
        let title = sm_core::t!("reading.link.title", url = real);
        let text = sm_core::t!("reading.link.text", named = named, url = real);
        question(title, text, sm_core::t!("reading.link.open"), true, window, cx, move |_, cx| cx.open_url(&url));
    }

    fn page_in_view(&self) -> Option<&Entity<WebView>> {
        let shown = self.html().shown.as_ref().or(self.html().wanted.as_ref())?;
        self.html().pages[usize::from(shown.remote)].as_ref().map(|page| &page.view)
    }

    fn scroll_to(&self, top: f32, cx: &App) {
        if let Some(view) = self.page_in_view() {
            view.read(cx).run(&call!("scroll", top));
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.page_in_view() {
            view.read(cx).copy();
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.page_in_view() {
            view.read(cx).run("document.execCommand('selectAll')");
        }
    }

    // The link under the pointer, or what the mail is; the zoom on the right.
    fn status_bar(&self, key: &BodyKey, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom = self.settings().mail_zoom;
        let theme = cx.theme();
        let (muted, border, background) = (theme.muted_foreground, theme.border, theme.background);
        let left = match self.html().hovered.clone() {
            Some(url) => {
                // About 6.5px a character at the small size, so it fits beside the zoom.
                let fits = ((self.html().width - 220.) / 6.5).max(20.) as usize;
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(Icon::new(IconName::Link).xsmall().text_color(muted))
                    .child(div().truncate().child(sm_core::links::shortened(&url, fits)))
            }
            None => {
                let body = self.body(key);
                let page = self.html().shown.as_ref().filter(|page| page.key == *key);
                let mut facts = Vec::new();
                if let Some(body) = body {
                    facts.push(match body.html {
                        Some(_) => sm_core::t!("viewer.status.html"),
                        None => sm_core::t!("viewer.status.plain"),
                    });
                    if !body.attachments.is_empty() {
                        facts.push(sm_core::t!("viewer.status.attachments", count = body.attachments.len()));
                    }
                }
                if let Some(page) = page {
                    if self.html().blocked && !page.remote {
                        facts.push(sm_core::t!("viewer.status.pictures_blocked"));
                    } else if page.remote && body.is_some_and(|body| body.html.is_some()) {
                        facts.push(sm_core::t!("viewer.status.pictures_shown"));
                    }
                    if self.html().fit < 0.99 {
                        facts.push(sm_core::t!(
                            "viewer.status.fitted",
                            percent = (self.html().fit * 100.).round() as u32
                        ));
                    }
                }
                h_flex().min_w_0().text_color(muted).child(div().truncate().child(facts.join("  ·  ")))
            }
        };
        h_flex()
            .flex_none()
            .py(px(2.))
            // Out over the pane's padding to both edges, the text kept in line with the mail.
            .ml(px(-16.))
            .pl(px(28.))
            .pr(px(16.))
            .gap_3()
            .border_t_1()
            .border_color(border)
            .bg(background)
            .text_xs()
            .child(left.flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .child(zoom_step("zoom-out", IconName::Minus, sm_core::t!("viewer.zoom.out"), -1, zoom, cx))
                    .child(
                        crate::ribbon::sized("zoom-reset")
                            .ghost()
                            .small()
                            .min_w(px(44.))
                            .label(format!("{zoom}%"))
                            .tooltip(sm_core::t!("viewer.zoom.reset"))
                            .on_click(cx.listener(|this, _, _, cx| this.set_zoom(100, cx))),
                    )
                    .child(zoom_step("zoom-in", IconName::Plus, sm_core::t!("viewer.zoom.in"), 1, zoom, cx)),
            )
    }

    fn html_body(&self, key: BodyKey, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, panel) = (theme.muted_foreground, theme.muted);
        let page = self.html().shown.as_ref().filter(|page| page.key == key);
        let banner = page.filter(|page| self.html().blocked && !page.remote).map(|_| {
            h_flex()
                .flex_none()
                .gap_2()
                .px_3()
                .py_2()
                .mr(px(16.))
                .mb_2()
                .rounded(theme.radius)
                .bg(panel)
                .text_xs()
                .text_color(muted)
                .child(Icon::new(IconName::ImageOff).small())
                .child(div().flex_1().min_w_0().whitespace_normal().child(sm_core::t!("reading.pictures.hidden")))
                .child(
                    crate::ribbon::sized("show-pictures").small().label(sm_core::t!("reading.pictures.show")).on_click(
                        cx.listener({
                            let key = key.clone();
                            move |this, _, _, cx| {
                                this.html_mut().remote.insert(key.clone());
                                cx.notify();
                            }
                        }),
                    ),
                )
                .children(Some(self.sender_of(&key)).filter(|sender| !sender.is_empty()).map(|sender| {
                    crate::ribbon::sized("always-pictures")
                        .small()
                        .label(sm_core::t!("reading.pictures.always"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.always_pictures(sender.to_lowercase(), window, cx);
                        }))
                }))
        });
        let (pane, light) = (cx.theme().background, self.forced_light(cx));
        // One being opened or written lies under the one shown until it is drawn.
        let shown = self.html().shown.as_ref().map_or(0, |spec| usize::from(spec.remote));
        let pages = [1 - shown, shown].into_iter().filter_map(|at| self.html().pages[at].as_ref());
        let pages: Vec<_> = pages.map(|page| div().absolute().inset_0().child(page.view.clone())).collect();
        let content = match self.text_only(&key) {
            true => {
                let text = self.body(&key).map(|body| body.text.clone()).unwrap_or_default();
                div().id("message-text").size_full().overflow_y_scroll().p_4().child(text).into_any_element()
            }
            false => div()
                .relative()
                .size_full()
                .children(pages)
                .when(!self.laid_out(&key), |area| {
                    let waiting = loading("body-loading", IconName::Mail, sm_core::t!("reading.loading"), muted);
                    area.child(div().absolute().inset_0().occlude().bg(pane).child(waiting))
                })
                .into_any_element(),
        };
        let (mail, reading) = (cx.entity().downgrade(), self.reading().clone());
        v_flex()
            .id("message")
            .relative()
            .flex_1()
            .min_h_0()
            // Over the pane's padding, so the scrollbar sits at the edge as in the list.
            .mr(px(-16.))
            .mb(px(-16.))
            .key_context("Message")
            .track_focus(self.reading())
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .children(banner)
            .child(div().flex_1().min_h_0().when(light, |area| area.bg(white())).child(content))
            .child(self.status_bar(&key, cx))
            // Spark Commander's viewer menu.
            .context_menu(move |menu, _, cx| {
                let some = mail.read_with(cx, |this, _| this.html().selected).unwrap_or(false);
                menu.action_context(reading.clone()).menu_with_disabled(
                    sm_core::t!("reading.copy"),
                    Box::new(Copy),
                    !some,
                )
            })
    }
}

impl HtmlHost for MailWindow {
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
        self.bodies.get(key)
    }

    fn open_key(&self) -> Option<BodyKey> {
        let (folder, message) = self.shown().filter(|_| self.view == crate::View::Mail)?;
        let key = (self.selected.0, folder, message.id);
        self.bodies.contains_key(&key).then_some(key)
    }

    fn page_shown(&mut self, cx: &mut Context<Self>) {
        self.schedule_read(cx);
    }

    fn always_pictures(&mut self, sender: String, window: &mut Window, cx: &mut Context<Self>) {
        self.change_settings(window, cx, |settings| settings.picture_senders.push(sender));
    }

    fn translated(&self, key: &BodyKey) -> Option<(String, Option<String>, String)> {
        self.translation_shown(key)
    }

    fn set_zoom(&mut self, zoom: u32, cx: &mut Context<Self>) {
        self.settings.mail_zoom = zoom;
        if let Err(problem) = sm_engine::save_settings(&self.profile, &self.settings) {
            eprintln!("the zoom could not be kept: {problem}");
        }
        cx.notify();
    }
}

impl MailWindow {
    pub fn mail_shown(&self) -> bool {
        self.open_key().is_some_and(|key| self.laid_out(&key))
    }
}

#[cfg(test)]
mod tests {
    use super::{Report, What, openable, pictures, template};
    use gpui_kit::black;

    #[test]
    fn a_page_gets_web_pictures_only_when_let_in() {
        assert!(template(false, black()).contains("img-src data:;"));
        assert!(template(true, black()).contains("img-src data: http: https:;"));
        assert!(pictures(false)("https://tracker.example/pixel.gif").is_none());
    }

    #[test]
    fn opens_only_web_and_mail_addresses() {
        assert!(openable("https://example.com") && openable("MAILTO:a@example.com"));
        assert!(!openable("file:///etc/passwd") && !openable("javascript:alert(1)") && !openable("smb://host/share"));
    }

    #[test]
    fn reads_what_the_page_tells() {
        let report: Report =
            serde_json::from_str(r#"{"kind":"link","mail":3,"url":"https://x.org","text":"X"}"#).unwrap();
        assert!(report.mail == 3 && matches!(report.what, What::Link { url, .. } if url == "https://x.org"));
    }
}
