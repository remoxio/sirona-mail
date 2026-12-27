use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::question;
use image::{Frame, RgbaImage};
use sm_core::MessageBody;
use sm_engine::Settings;
use sm_html::{Link, Options};

use crate::{MailWindow, glide, loading};

pub type BodyKey = (usize, String, String);

actions!(message, [Copy, SelectAll]);

#[derive(Clone, PartialEq)]
pub struct Spec {
    key: BodyKey,
    width: u32,
    scale: f32,
    dark: bool,
    remote: bool,
    zoom: u32,
}

pub struct HtmlPage {
    spec: Spec,
    width: f32,
    height: f32,
    tiles: Vec<(Arc<RenderImage>, f32)>,
    links: Vec<Link>,
    text: sm_html::Text,
    blocked: bool,
    fit: f32,
}

#[derive(Default)]
pub struct HtmlState {
    page: Option<HtmlPage>,
    wanted: Option<Spec>,
    task: Option<Task<()>>,
    width: Rc<Cell<f32>>,
    remote: std::collections::HashSet<BodyKey>,
    pub scroll: ScrollHandle,
    pub target: Cell<Option<f32>>,
    pub restore: Cell<Option<f32>>,
    tick: Cell<Option<Instant>>,
    speed: Cell<f32>,
    selection: Option<(usize, usize)>,
    origin: Rc<Cell<Point<Pixels>>>,
    // The link under the pointer, shown at the viewer's foot.
    hovered: Option<SharedString>,
    // The status bar's zoom slider, made when first drawn, and the zoom it last showed.
    zoom: std::cell::RefCell<Option<(Entity<SliderState>, Subscription)>>,
    zoomed: Cell<u32>,
}

const ZOOMS: (f32, f32) = (50., 200.);

fn prepare(spec: Spec, page: sm_html::Page) -> HtmlPage {
    let tiles = page
        .tiles
        .into_iter()
        .filter_map(|tile| {
            let mut bgra = tile.rgba;
            bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.swap(0, 2));
            let image = RgbaImage::from_raw(page.width, tile.height, bgra)?;
            Some((Arc::new(RenderImage::new(vec![Frame::new(image)])), tile.height as f32 / page.scale))
        })
        .collect();
    HtmlPage {
        width: page.width as f32 / page.scale,
        height: page.height as f32 / page.scale,
        spec,
        tiles,
        links: page.links,
        text: page.text,
        blocked: page.blocked,
        fit: page.fit,
    }
}

// A critically damped spring: eases in and out, and notches in a row run into one glide.
const STIFFNESS: f32 = 22.;

// One frame of the spring, in small steps so a slow frame stays steady.
fn spring(mut at: f32, mut speed: f32, target: f32, elapsed: f32) -> (f32, f32) {
    let steps = (elapsed / 0.004).ceil().max(1.);
    let dt = elapsed / steps;
    for _ in 0..steps as u32 {
        speed += (STIFFNESS * STIFFNESS * (target - at) - 2. * STIFFNESS * speed) * dt;
        at += speed * dt;
    }
    (at, speed)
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

    fn scroll_to_top(&self) {
        self.html().target.set(None);
        self.html().speed.set(0.);
        self.html().restore.set(None);
        self.html().scroll.set_offset(point(px(0.), px(0.)));
    }

    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.modifiers.secondary(cx) {
            let up = event.delta.pixel_delta(window.line_height()).y > px(0.);
            let zoom = self.settings().mail_zoom as f32 + if up { 10. } else { -10. };
            self.set_zoom(zoom.clamp(ZOOMS.0, ZOOMS.1) as u32, cx);
            cx.stop_propagation();
            return;
        }
        let ScrollDelta::Lines(lines) = event.delta else {
            self.html().target.set(None);
            self.html().speed.set(0.);
            return;
        };
        if cx.reduce_motion() {
            return;
        }
        let max = f32::from(self.html().scroll.max_offset().y);
        let from = self.html().target.get().unwrap_or_else(|| f32::from(self.html().scroll.offset().y));
        self.html().target.set(Some((from + lines.y * f32::from(window.line_height())).clamp(-max, 0.)));
        cx.stop_propagation();
        cx.notify();
    }

    fn step_scroll(&self, window: &Window) {
        let Some(target) = self.html().target.get() else { return };
        let now = Instant::now();
        let elapsed = self.html().tick.replace(Some(now)).map_or(1. / 60., |last| (now - last).as_secs_f32()).min(0.05);
        let offset = self.html().scroll.offset();
        let (next, speed) = spring(f32::from(offset.y), self.html().speed.get(), target, elapsed);
        let done = (target - next).abs() < 0.5 && speed.abs() < 20.;
        self.html().scroll.set_offset(point(offset.x, px(if done { target } else { next })));
        self.html().speed.set(if done { 0. } else { speed });
        if done {
            self.html().target.set(None);
            self.html().tick.set(None);
        } else {
            window.request_animation_frame();
        }
    }

    fn smooth_scroll(&self, content: impl IntoElement, cx: &mut Context<Self>) -> impl IntoElement {
        let wheel = cx.listener(|this, event: &ScrollEvent, window, cx| this.wheel(event, window, cx));
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("message-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.html().scroll)
                    .child(div().w_full().on_scroll(wheel).child(content)),
            )
            .vertical_scrollbar(&self.html().scroll)
    }

    fn forced_light(&self, cx: &App) -> bool {
        self.settings().light_mail && cx.theme().is_dark()
    }

    fn laid_out(&self, key: &BodyKey) -> bool {
        self.html().page.as_ref().is_some_and(|page| page.spec.key == *key)
    }

    fn sender_of(&self, key: &BodyKey) -> String {
        let from = self.body(key).and_then(|body| body.headers.from.first());
        from.map(|from| from.address.clone()).unwrap_or_default()
    }

    fn sync_html(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(key) = self.open_key() else { return };
        let width = self.html().width.get().round() as u32;
        if width < 80 {
            return;
        }
        let spec = Spec {
            remote: self.settings().show_pictures
                || self.html().remote.contains(&key)
                || sm_core::checks::listed(&self.settings().picture_senders, &self.sender_of(&key)),
            key,
            width,
            scale: window.scale_factor(),
            dark: cx.theme().is_dark() && !self.settings().light_mail,
            zoom: self.settings().mail_zoom,
        };
        if self.html().wanted.as_ref() == Some(&spec) {
            return;
        }
        let Some(body) = self.body(&spec.key) else { return };
        let html = body.html.clone().unwrap_or_else(|| {
            let theme = cx.theme();
            let css = |color: Hsla| {
                format!("hsla({}, {}%, {}%, {})", color.h * 360., color.s * 100., color.l * 100., color.a)
            };
            let (color, background) = match self.forced_light(cx) {
                true => (css(black()), css(white())),
                false => (css(theme.foreground), css(theme.background)),
            };
            sm_html::plain(&body.text, &theme.font_family, &color, &background)
        });
        self.html_mut().wanted = Some(spec.clone());
        let resizing = self.html().page.as_ref().is_some_and(|page| page.spec.key == spec.key);
        self.html_mut().task = Some(cx.spawn(async move |this, cx| {
            if resizing {
                cx.background_executor().timer(Duration::from_millis(150)).await;
            }
            let zoom = spec.zoom as f32 / 100.;
            let options =
                Options { width: spec.width as f32, scale: spec.scale, dark: spec.dark, remote: spec.remote, zoom };
            let (page, loading) = cx
                .background_spawn(async move {
                    let page = sm_html::render(&html, &options);
                    let loading = page.loading;
                    (prepare(spec, page), loading)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let first = this.html_mut().page.as_ref().is_none_or(|old| old.spec.key != page.spec.key);
                if first {
                    this.html_mut().selection = None;
                    this.html_mut().hovered = None;
                }
                if let Some(old) = this.html_mut().page.replace(page) {
                    old.tiles.into_iter().for_each(|(image, _)| cx.drop_image(image, None));
                }
                if first {
                    if let Some(y) = this.html_mut().restore.take() {
                        this.html_mut().scroll.set_offset(point(px(0.), px(y)));
                    }
                    this.page_shown(cx);
                }
                cx.notify();
            });
            if let Some(drawn) = loading {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                cx.background_spawn(async move { sm_html::wait_for_pictures(drawn, Duration::from_secs(20)) }).await;
                let _ = this.update(cx, |this, cx| {
                    this.html_mut().wanted = None;
                    cx.notify();
                });
            }
        }));
    }

    fn caret(&self, position: Point<Pixels>) -> Option<usize> {
        let at = position - self.html().origin.get();
        Some(self.html().page.as_ref()?.text.caret(f32::from(at.x), f32::from(at.y)))
    }

    fn word(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let at = position - self.html().origin.get();
        Some(self.html().page.as_ref()?.text.word(f32::from(at.x), f32::from(at.y)))
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let Some(((from, to), page)) = self.html().selection.zip(self.html().page.as_ref()) else { return };
        let text = page.text.selected(from, to);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let all = self.html().page.as_ref().map(|page| (0, page.text.glyphs.len()));
        self.html_mut().selection = all;
        cx.notify();
    }

    fn page_view(&self, page: &HtmlPage, cx: &mut Context<Self>) -> Div {
        let tiles = page.tiles.iter().map(|(image, height)| img(image.clone()).w(px(page.width)).h(px(*height)));
        let shade = cx.theme().selection.opacity(0.5);
        let marks = self.html().selection.map(|(from, to)| page.text.marks(from, to)).unwrap_or_default();
        let marks = marks.into_iter().map(move |mark| {
            div().absolute().left(px(mark.x)).top(px(mark.y)).w(px(mark.width)).h(px(mark.height)).bg(shade)
        });
        let origin = self.html().origin.clone();
        let links = page.links.iter().enumerate().map(|(index, link)| {
            let url = sm_core::links::cleaned(&link.url);
            let misleading = sm_core::links::misleading(&link.text, &url);
            let tip = SharedString::from(url.clone());
            div()
                .id(("link", index))
                .absolute()
                .left(px(link.x))
                .top(px(link.y))
                .w(px(link.width))
                .h(px(link.height))
                .cursor_pointer()
                .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                    if *inside {
                        this.html_mut().hovered = Some(tip.clone());
                    } else if this.html_mut().hovered.as_ref() == Some(&tip) {
                        this.html_mut().hovered = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.html_mut().selection.is_some_and(|(from, to)| from != to) {
                        return;
                    }
                    let Some((named, real)) = misleading.clone() else { return cx.open_url(&url) };
                    let (title, url) = (sm_core::t!("reading.link.title", url = real), url.clone());
                    let text = sm_core::t!("reading.link.text", named = named, url = real);
                    question(title, text, sm_core::t!("reading.link.open"), true, window, cx, move |_, cx| {
                        cx.open_url(&url)
                    });
                }))
        });
        div()
            .relative()
            .flex_none()
            .w(px(page.width))
            .h(px(page.height))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.html_mut().selection = match event.click_count {
                        2 => this.word(event.position),
                        _ => this.caret(event.position).map(|caret| (caret, caret)),
                    };
                    window.focus(&this.reading().clone(), cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some((anchor, _)) =
                    this.html_mut().selection.filter(|_| event.pressed_button == Some(MouseButton::Left))
                else {
                    return;
                };
                if let Some(caret) = this.caret(event.position) {
                    this.html_mut().selection = Some((anchor, caret));
                    cx.notify();
                }
            }))
            .child(canvas(move |bounds, _, _| origin.set(bounds.origin), |_, _, _, _| {}).absolute().size_full())
            .child(v_flex().children(tiles))
            .children(marks)
            .children(links)
    }

    // The link under the pointer, or what the mail is; the zoom on the right.
    fn status_bar(&self, key: &BodyKey, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom = self.settings().mail_zoom;
        let slider = self
            .html()
            .zoom
            .borrow_mut()
            .get_or_insert_with(|| {
                let state =
                    cx.new(|_| SliderState::new().min(ZOOMS.0).max(ZOOMS.1).step(10.).default_value(zoom as f32));
                let changed = cx.subscribe(&state, |this, _, event: &SliderEvent, cx| {
                    if let SliderEvent::Release(value) = event {
                        this.set_zoom(value.end().round() as u32, cx);
                    }
                });
                (state, changed)
            })
            .0
            .clone();
        // Changed elsewhere: the other window, Ctrl+wheel.
        if self.html().zoomed.replace(zoom) != zoom {
            slider.update(cx, |slider, cx| slider.set_value(zoom as f32, window, cx));
        }
        let shown = slider.read(cx).value().end().round() as u32;
        let theme = cx.theme();
        let (muted, border, background) = (theme.muted_foreground, theme.border, theme.background);
        let left = match self.html().hovered.clone() {
            Some(url) => {
                // About 6.5px a character at the small size, so it fits beside the zoom.
                let fits = ((self.html().width.get() - 220.) / 6.5).max(20.) as usize;
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(Icon::new(IconName::Link).xsmall().text_color(muted))
                    .child(div().truncate().child(sm_core::links::shortened(&url, fits)))
            }
            None => {
                let body = self.body(key);
                let page = self.html().page.as_ref().filter(|page| page.spec.key == *key);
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
                    if page.blocked && !page.spec.remote {
                        facts.push(sm_core::t!("viewer.status.pictures_blocked"));
                    } else if page.spec.remote && body.is_some_and(|body| body.html.is_some()) {
                        facts.push(sm_core::t!("viewer.status.pictures_shown"));
                    }
                    if page.fit < 0.99 {
                        facts.push(sm_core::t!("viewer.status.fitted", percent = (page.fit * 100.).round() as u32));
                    }
                }
                h_flex().min_w_0().text_color(muted).child(div().truncate().child(facts.join("  ·  ")))
            }
        };
        h_flex()
            .flex_none()
            .h(px(26.))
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
                    .gap_2()
                    .child(Icon::new(IconName::ZoomOut).xsmall().text_color(muted))
                    .child(
                        div().w(px(110.)).child(Slider::new(&slider).accessibility_label(sm_core::t!("viewer.zoom"))),
                    )
                    .child(Icon::new(IconName::ZoomIn).xsmall().text_color(muted))
                    .child(
                        Button::new("zoom-reset")
                            .ghost()
                            .xsmall()
                            .w(px(44.))
                            .label(format!("{shown}%"))
                            .tooltip(sm_core::t!("viewer.zoom.reset"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some((slider, _)) = this.html().zoom.borrow().as_ref() {
                                    slider.update(cx, |slider, cx| slider.set_value(100., window, cx));
                                }
                                this.set_zoom(100, cx);
                            })),
                    ),
            )
    }

    fn html_body(&self, key: BodyKey, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, panel) = (theme.muted_foreground, theme.muted);
        let page = self.html().page.as_ref().filter(|page| page.spec.key == key);
        let banner = page.filter(|page| page.blocked && !page.spec.remote).map(|_| {
            h_flex()
                .flex_none()
                .gap_2()
                .px_3()
                .py_2()
                .mb_2()
                .rounded(theme.radius)
                .bg(panel)
                .text_xs()
                .text_color(muted)
                .child(Icon::new(IconName::ImageOff).small())
                .child(div().flex_1().min_w_0().whitespace_normal().child(sm_core::t!("reading.pictures.hidden")))
                .child(Button::new("show-pictures").small().label(sm_core::t!("reading.pictures.show")).on_click(
                    cx.listener({
                        let key = key.clone();
                        move |this, _, _, cx| {
                            this.html_mut().remote.insert(key.clone());
                            cx.notify();
                        }
                    }),
                ))
                .children(Some(self.sender_of(&key)).filter(|sender| !sender.is_empty()).map(|sender| {
                    Button::new("always-pictures").small().label(sm_core::t!("reading.pictures.always")).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.always_pictures(sender.to_lowercase(), window, cx);
                        }),
                    )
                }))
        });
        let content = match page {
            Some(page) => div()
                .size_full()
                .child(self.page_view(page, cx))
                .with_animation("body-in", glide::animation(glide::ARRIVE), |body, t| body.opacity(t))
                .into_any_element(),
            None => loading("body-loading", IconName::Mail, sm_core::t!("reading.loading"), muted),
        };
        let measured = self.html().width.clone();
        let entity = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width);
                if (measured.get() - width).abs() >= 1. {
                    measured.set(width);
                    cx.defer(move |cx| {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        );
        let (mail, reading) = (cx.entity().downgrade(), self.reading().clone());
        let light = self.forced_light(cx);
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
            // Fill the whole area, not just the mail's height.
            .when(light, |area| area.bg(white()))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(measure.absolute().top_0().left_0().bottom_0().right(px(16.)))
                    .child(self.smooth_scroll(v_flex().children(banner).child(content), cx)),
            )
            .child(self.status_bar(&key, window, cx))
            // Spark Commander's viewer menu.
            .context_menu(move |menu, _, cx| {
                let none = mail.read_with(cx, |this, _| this.html().selection.is_none_or(|(from, to)| from == to));
                menu.action_context(reading.clone()).menu_with_disabled(
                    sm_core::t!("reading.copy"),
                    Box::new(Copy),
                    none.unwrap_or(true),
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
    #[test]
    fn the_spring_settles_on_the_target_without_overshoot() {
        let (mut at, mut speed, mut most) = (0., 0., 0f32);
        for _ in 0..30 {
            (at, speed) = super::spring(at, speed, -60., 1. / 60.);
            most = most.min(at);
        }
        assert!((at + 60.).abs() < 0.5 && most >= -60.01, "{at} {most}");
        let (first, _) = super::spring(0., 0., -60., 1. / 60.);
        assert!(first > -10., "starts gently: {first}");
    }
}
