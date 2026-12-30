use std::cmp::Ordering;
use std::time::{Duration, Instant};

use desktop_look::theme::{ControlStyle, control_style, on_desktop};
use gpui_kit::assets::IconName;
use gpui_kit::base::MotionReveal;
use gpui_kit::base::animation::ease_out_cubic;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, ToolkitControls, h_flex, state_layers, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::MessageSummary;
use sm_engine::Command;

use crate::MailWindow;
use crate::composer::Composer;
use crate::session;

const TAB_WIDTH: f32 = 220.;
const BAR_IN: Duration = Duration::from_millis(200);
const BAR_OUT: Duration = Duration::from_millis(150);
const CLOSE: &str = "reading-tab-close";
const TAB: &str = "reading-tab";

#[derive(Clone)]
pub struct DraggedMessage {
    pub folder: String,
    pub message: MessageSummary,
    // With the other picked ones, for a folder to take.
    pub ids: Vec<String>,
}

impl Render for DraggedMessage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_2()
            .px_3()
            .py_1p5()
            .max_w(px(TAB_WIDTH + 60.))
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_md()
            .text_sm()
            .child(Icon::new(IconName::Mail).small())
            .child(div().truncate().child(match self.ids.len() {
                1 => subject(&self.message.subject),
                count => sm_core::t!("mail.tab.messages", count = count).into(),
            }))
    }
}

fn subject(text: &str) -> SharedString {
    if text.is_empty() { sm_core::t!("mail.no_subject").into() } else { text.to_string().into() }
}

// Tab to show after closing `closed`; `left` tabs remain.
fn after_close(shown: usize, closed: usize, left: usize) -> usize {
    match shown.cmp(&closed) {
        Ordering::Greater => shown - 1,
        Ordering::Equal => closed.min(left),
        Ordering::Less => shown,
    }
}

// Gone from its folder, not just past the list's window.
fn left_folder(tab: &session::Tab, folder: &str, messages: &[MessageSummary]) -> bool {
    let oldest = messages.iter().map(|message| message.date).min();
    tab.folder == folder
        && oldest.is_none_or(|oldest| tab.date >= oldest)
        && !messages.iter().any(|message| message.id == tab.id)
}

pub fn summary(tab: &session::Tab) -> MessageSummary {
    MessageSummary {
        id: tab.id.clone(),
        from: tab.from.clone(),
        subject: tab.subject.clone(),
        date: tab.date,
        preview: String::new(),
        unread: tab.unread,
        flagged: false,
        ..MessageSummary::default()
    }
}

impl MailWindow {
    // Active tab's message and folder.
    pub fn shown(&self) -> Option<(String, MessageSummary)> {
        if let Some(tab) = self.tab.checked_sub(1).and_then(|at| self.tabs.get(at)) {
            if tab.writing.is_some() {
                return None;
            }
            // The list's copy is fresher, when its folder is loaded.
            let list = self.messages.get(&(self.selected.0, tab.folder.clone()));
            let listed = list.and_then(|list| list.iter().find(|message| message.id == tab.id));
            return Some((tab.folder.clone(), listed.cloned().unwrap_or_else(|| summary(tab))));
        }
        if self.selection.len() > 1 {
            return None;
        }
        let folder = self.current()?.id.clone();
        Some((folder, self.summary(self.message.as_deref()?)?.clone()))
    }

    pub fn want_body(&mut self, folder: &str, id: &str) {
        let account = self.selected.0;
        if !self.bodies.contains_key(&(account, folder.to_string(), id.to_string())) {
            self.engine.send(account, Command::Body(folder.to_string(), id.to_string()));
        }
    }

    pub fn keep_reading(&mut self) {
        if !self.mail_shown() {
            return;
        }
        let y = f32::from(self.html.scroll.offset().y);
        match self.tab.checked_sub(1) {
            None => self.preview_reading = y,
            Some(at) => {
                if let Some(tab) = self.tabs.get_mut(at) {
                    tab.reading = y;
                }
            }
        }
    }

    // Now if drawn, else when its page arrives.
    pub fn reveal(&self, y: f32) {
        self.html.target.set(None);
        match self.mail_shown() {
            true => {
                self.html.restore.set(None);
                self.html.scroll.set_offset(point(px(0.), px(y)));
            }
            false => self.html.restore.set(Some(y)),
        }
    }

    pub fn open_tab(&mut self, folder: String, message: &MessageSummary, show: bool, cx: &mut Context<Self>) {
        let listed = !self.wide() && self.current().is_some_and(|open| open.id == folder);
        let pinned =
            self.tabs.iter().position(|tab| tab.folder == folder && tab.id == message.id && tab.attachment.is_none());
        // Already open: its tab comes forward.
        if let Some(at) = pinned {
            return self.pick_tab(at + 1, cx);
        }
        if listed && self.message.as_ref() == Some(&message.id) {
            return self.open(message.id.clone(), cx);
        }
        // An empty first tab takes it.
        if listed && self.message.is_none() {
            if show || self.tab == 0 {
                return self.open(message.id.clone(), cx);
            }
            self.want_body(&folder, &message.id);
            (self.message, self.preview_reading) = (Some(message.id.clone()), 0.);
            return cx.notify();
        }
        self.want_body(&folder, &message.id);
        self.tabs.push(session::Tab {
            folder,
            id: message.id.clone(),
            from: message.from.clone(),
            subject: message.subject.clone(),
            date: message.date,
            unread: message.unread,
            reading: 0.,
            attachment: None,
            writing: None,
        });
        match show {
            true => self.pick_tab(self.tabs.len(), cx),
            false => cx.notify(),
        }
    }

    pub fn open_attachment_tab(
        &mut self,
        folder: String,
        id: String,
        name: String,
        view: Entity<crate::preview_dialog::AttachmentView>,
        cx: &mut Context<Self>,
    ) {
        let open = self.tabs.iter().position(|tab| tab.id == id && tab.subject == name && tab.attachment.is_some());
        if let Some(at) = open {
            return self.pick_tab(at + 1, cx);
        }
        self.tabs.push(session::Tab { folder, id, subject: name, attachment: Some(view), ..session::Tab::default() });
        self.pick_tab(self.tabs.len(), cx);
    }

    // The message being written in the shown tab.
    pub fn writing(&self) -> Option<Entity<Composer>> {
        self.tab.checked_sub(1).and_then(|at| self.tabs.get(at)?.writing.clone())
    }

    pub fn write_in_tab(&mut self, composer: Entity<Composer>, cx: &mut Context<Self>) {
        self.show(session::View::Mail, cx);
        self.reading_open = true;
        self.tabs.push(session::Tab { writing: Some(composer), ..session::Tab::default() });
        self.pick_tab(self.tabs.len(), cx);
    }

    // Sent, held or discarded: its window or tab goes, without asking.
    pub fn drop_composer(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some((handle, composer)) = self.composers.remove(&number) else { return };
        if let Some(handle) = handle {
            return cx.defer(move |cx| drop(handle.update(cx, |_, window, _| window.remove_window())));
        }
        let at = self.tabs.iter().position(|tab| tab.writing.as_ref().is_some_and(|open| open.downgrade() == composer));
        if let Some(at) = at {
            self.remove_tab(at + 1, cx);
        }
    }

    pub fn pick_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        if at == self.tab || at > self.tabs.len() {
            return;
        }
        self.keep_reading();
        self.tab = at;
        self.arrive(cx);
    }

    fn arrive(&mut self, cx: &mut Context<Self>) {
        let y =
            self.tab.checked_sub(1).and_then(|at| self.tabs.get(at)).map_or(self.preview_reading, |tab| tab.reading);
        if let Some((folder, message)) = self.shown() {
            self.want_body(&folder, &message.id);
        }
        self.reveal(y);
        // Writing shows the composer's ribbon tabs, as Outlook on the web does.
        if self.writing().is_some() {
            self.ribbon_tab = crate::ribbon::COMPOSE;
        }
        self.tab_scroll.scroll_to_item(self.tab);
        self.schedule_read(cx);
        cx.notify();
    }

    // Tab 0 can't be closed; a message being written is kept in Drafts first.
    pub fn close_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        let writing = at.checked_sub(1).and_then(|at| self.tabs.get(at)?.writing.clone());
        let Some(composer) = writing else { return self.remove_tab(at, cx) };
        // Saving the draft reaches this window, so it is asked once this update is over.
        let mail = cx.weak_entity();
        cx.defer(move |cx| {
            if !composer.update(cx, |composer, cx| composer.may_close(cx)) {
                return;
            }
            let _ = mail.update(cx, |mail, cx| {
                mail.composers.retain(|_, (_, open)| *open != composer.downgrade());
                let at = mail.tabs.iter().position(|tab| tab.writing.as_ref() == Some(&composer));
                if let Some(at) = at {
                    mail.remove_tab(at + 1, cx);
                }
            });
        });
    }

    fn remove_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        if at == 0 || at > self.tabs.len() {
            return;
        }
        self.tabs.remove(at - 1);
        let shown = self.tab == at;
        self.tab = after_close(self.tab, at, self.tabs.len());
        match shown {
            true => self.arrive(cx),
            false => cx.notify(),
        }
    }

    pub fn step_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.tabs.len() + 1;
        self.pick_tab(if forward { (self.tab + 1) % count } else { (self.tab + count - 1) % count }, cx);
    }

    pub fn close_gone_tabs(
        &mut self,
        account: usize,
        folder: &str,
        messages: &[MessageSummary],
        cx: &mut Context<Self>,
    ) {
        if account != self.selected.0 {
            return;
        }
        let gone: Vec<usize> =
            (1..=self.tabs.len()).filter(|at| left_folder(&self.tabs[at - 1], folder, messages)).collect();
        for at in gone.into_iter().rev() {
            self.close_tab(at, cx);
        }
    }

    // Spark Commander's terminal tabs: the desktop's close button and placement.
    fn tab_bar(&self, cx: &mut Context<Self>) -> TabBar {
        let mac = gpui_look::mac_tabs(cx).is_some();
        let gnome = control_style() == Some(ControlStyle::Adwaita);
        let mate = on_desktop("MATE");
        let drawn = cx.try_global::<ToolkitControls>().and_then(|controls| {
            let images = controls.tab_close.clone()?;
            Some((controls.size(&images.0[0]), images))
        });
        let close_width = drawn.as_ref().map_or(px(20.), |((width, _), _)| *width);
        let first = self.message.as_deref().and_then(|id| self.summary(id));
        let first = first.map_or(sm_core::t!("mail.tab.no_message").into(), |message| subject(&message.subject));
        let names = std::iter::once(first).chain(self.tabs.iter().map(|tab| match &tab.writing {
            Some(composer) => composer.read(cx).title(cx).into(),
            None => subject(&tab.subject),
        }));
        let tabs = names.enumerate().map(|(at, name)| {
            let clicked = cx.listener(move |this, _, _, cx| this.close_tab(at, cx));
            let close = (at > 0).then(|| match drawn.clone() {
                Some(((width, height), images)) => div()
                    .id(("reading-tab-close", at))
                    .group(CLOSE)
                    .relative()
                    .flex_none()
                    .w(width)
                    .h(height)
                    .mr_1p5()
                    .child(state_layers(CLOSE, images, false))
                    .on_click(clicked)
                    .into_any_element(),
                None => {
                    let button = Button::new(("reading-tab-close", at)).ghost().xsmall();
                    let button = match () {
                        _ if mac => button.icon(IconName::Close).rounded(px(8.)),
                        _ if gnome => button.icon(IconName::Close).rounded_full(),
                        _ => button.label("×"),
                    };
                    button.on_click(clicked).into_any_element()
                }
            });
            // The first tab has no ×; a gap keeps its name where the others' are.
            let gap = || div().w(close_width).into_any_element();
            let tab = match mac {
                true => Tab::new()
                    .group(TAB)
                    .label(name)
                    .prefix(
                        div()
                            .ml_1()
                            .invisible()
                            .group_hover(TAB, |style| style.visible())
                            .child(close.unwrap_or_else(gap)),
                    )
                    .suffix(div().mr_1().w(px(20.))),
                false if gnome => Tab::new().group(TAB).label(name).prefix(div().ml_1().w(px(20.))).suffix(
                    div()
                        .mr_1()
                        .when(at != self.tab, |el| el.invisible().group_hover(TAB, |style| style.visible()))
                        .child(close.unwrap_or_else(gap)),
                ),
                false if mate => Tab::new()
                    .flex_1()
                    .label(name)
                    .prefix(div().ml_1p5().w(close_width))
                    .suffix(close.unwrap_or_else(gap)),
                false => Tab::new().label(name).when_some(close, |tab, close| tab.suffix(close)),
            };
            tab.when(at > 0, |tab| {
                tab.on_mouse_up(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.close_tab(at, cx)))
            })
        });
        TabBar::new("reading-tabs")
            .small()
            .track_scroll(&self.tab_scroll)
            .max_width(px(TAB_WIDTH))
            .selected_index(self.tab)
            .children(tabs.collect::<Vec<_>>())
            .on_click(cx.listener(|this, at: &usize, _, cx| this.pick_tab(*at, cx)))
    }

    // Tab bar from two tabs up; drop target for messages.
    pub fn tabbed(&self, content: AnyElement, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wanted = !self.tabs.is_empty();
        if wanted != self.bar_shown.replace(wanted) {
            self.bar_moved.set((!cx.reduce_motion()).then(Instant::now));
        }
        let length = if wanted { BAR_IN } else { BAR_OUT };
        let moving = self.bar_moved.get().map(|start| start.elapsed().as_secs_f32() / length.as_secs_f32());
        let shown = match moving.filter(|done| *done < 1.) {
            Some(done) => {
                window.request_animation_frame();
                let eased = ease_out_cubic(done);
                if wanted { eased } else { 1. - eased }
            }
            None => f32::from(u8::from(wanted)),
        };
        // Leaving, it shows the first tab alone as it closes.
        let bar = (shown > 0.).then(|| {
            let bar = div().opacity(shown).child(self.tab_bar(cx)).into_any_element();
            MotionReveal::new("reading-tabs-reveal", shown, bar)
        });
        let (primary, background) = (cx.theme().primary, cx.theme().background);
        if self.reveal_tab.get() && self.tab_scroll.bounds_for_item(self.tab).is_some() {
            self.reveal_tab.set(false);
            self.tab_scroll.scroll_to_item(self.tab);
        }
        // Ignore other drags, e.g. pane dividers.
        if !cx.has_active_drag() {
            self.dragging.set(false);
        }
        let strip = (self.dragging.get() && cx.has_active_drag()).then(|| {
            h_flex()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(40.))
                .justify_center()
                .gap_2()
                .bg(background.blend(primary.opacity(0.14)))
                .border_b_2()
                .border_color(primary)
                .text_sm()
                .text_color(primary)
                .child(Icon::new(IconName::Plus).small())
                .child(sm_core::t!("mail.tab.drop_here"))
        });
        let (top, under) = if self.settings.tabs_bottom { (None, bar) } else { (bar, None) };
        v_flex()
            .id("reading-pane")
            .relative()
            .size_full()
            .children(top)
            .child(div().flex_1().min_h_0().child(content))
            .children(under)
            .children(strip)
            .drag_over::<DraggedMessage>(move |style, _, _, _| style.bg(primary.opacity(0.04)))
            .on_drop(cx.listener(|this, dragged: &DraggedMessage, _, cx| {
                this.dragging.set(false);
                this.open_tab(dragged.folder.clone(), &dragged.message, true, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{MessageSummary, after_close, left_folder, session};

    #[test]
    fn closing_a_tab_shows_its_neighbour_and_keeps_the_others_in_place() {
        assert_eq!(after_close(2, 2, 2), 2);
        assert_eq!(after_close(3, 3, 2), 2);
        assert_eq!(after_close(1, 1, 0), 0);
        assert_eq!(after_close(3, 1, 2), 2);
        assert_eq!(after_close(1, 3, 2), 1);
        assert_eq!(after_close(0, 1, 0), 0);
    }

    #[test]
    fn closes_a_tab_only_when_its_message_left_the_folder() {
        let message = |id: &str, date| MessageSummary { id: id.into(), date, ..sample() };
        let tab =
            |id: &str, date| session::Tab { folder: "INBOX".into(), id: id.into(), date, ..session::Tab::default() };
        let list = [message("7", 300), message("5", 200)];
        assert!(!left_folder(&tab("7", 300), "INBOX", &list));
        assert!(left_folder(&tab("6", 250), "INBOX", &list));
        assert!(!left_folder(&tab("2", 100), "INBOX", &list));
        assert!(!left_folder(&tab("6", 250), "Archive", &list));
        assert!(left_folder(&tab("2", 100), "INBOX", &[]));
    }

    fn sample() -> MessageSummary {
        MessageSummary {
            id: String::new(),
            from: String::new(),
            subject: String::new(),
            date: 0,
            preview: String::new(),
            unread: false,
            flagged: false,
            ..MessageSummary::default()
        }
    }
}
