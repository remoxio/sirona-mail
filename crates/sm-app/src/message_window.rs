// One mail in a window of its own.
use gpui_kit::component::avatar::Avatar;

use crate::html_view::{BodyKey, HtmlHost, HtmlState};
use crate::*;

pub struct MessageWindow {
    main: WeakEntity<MailWindow>,
    key: BodyKey,
    message: MessageSummary,
    to: String,
    body: Option<MessageBody>,
    settings: Settings,
    html: HtmlState,
    reading: FocusHandle,
    wide: Rc<Cell<bool>>,
    _main: Subscription,
}

impl MessageWindow {
    // Built inside the main window's update, so it takes what it shows instead of reading it.
    fn new(
        main: &Entity<MailWindow>,
        mail: &MailWindow,
        key: BodyKey,
        message: MessageSummary,
        cx: &mut Context<Self>,
    ) -> Self {
        let observed = cx.observe(main, |this: &mut Self, main, cx| {
            let main = main.read(cx);
            let body = this.body.is_none().then(|| main.bodies.get(&this.key).cloned()).flatten();
            let changed = body.is_some() || main.settings != this.settings;
            if body.is_some() {
                this.body = body;
            }
            if changed {
                this.settings = main.settings.clone();
                cx.notify();
            }
        });
        Self {
            to: mail.accounts.get(key.0).map(|account| account.address.clone()).unwrap_or_default(),
            body: mail.bodies.get(&key).cloned(),
            settings: mail.settings.clone(),
            main: main.downgrade(),
            key,
            message,
            html: HtmlState::default(),
            reading: cx.focus_handle(),
            wide: Rc::default(),
            _main: observed,
        }
    }

    fn reply_button(
        &self,
        id: &'static str,
        icon: IconName,
        tip: String,
        respond: Respond,
        cx: &mut Context<Self>,
    ) -> Button {
        let (key, message) = (self.key.clone(), self.message.clone());
        let button = Button::new(id).ghost().tool_button().small().icon(icon);
        let button = if self.wide.get() { button.label(tip) } else { button.tooltip(tip) };
        button.disabled(self.body.is_none()).on_click(cx.listener(move |this, _, window, cx| {
            let _ = this.main.update(cx, |main, cx| main.respond_to(respond, key.0, &key.1, &message, window, cx));
        }))
    }
}

impl HtmlHost for MessageWindow {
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
        self.body.as_ref().filter(|_| *key == self.key)
    }

    fn open_key(&self) -> Option<BodyKey> {
        self.body.as_ref().map(|_| self.key.clone())
    }

    // Opened on purpose, so read at once.
    fn page_shown(&mut self, cx: &mut Context<Self>) {
        if !self.message.unread || !self.settings.mark_read {
            return;
        }
        self.message.unread = false;
        let (account, folder, id) = self.key.clone();
        let _ = self.main.update(cx, |main, cx| {
            if main.selected.0 == account {
                main.set_read(&folder, &id, true, cx);
            }
        });
    }

    fn set_zoom(&mut self, zoom: u32, cx: &mut Context<Self>) {
        self.settings.mail_zoom = zoom;
        let _ = self.main.update(cx, |main, cx| main.set_zoom(zoom, cx));
        cx.notify();
    }

    fn always_pictures(&mut self, sender: String, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self
            .main
            .update(cx, |main, cx| main.change_settings(window, cx, |settings| settings.picture_senders.push(sender)));
    }
}

impl Render for MessageWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_html(window, cx);
        self.step_scroll(window);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let message = &self.message;
        let date = chrono::DateTime::from_timestamp(message.date, 0)
            .map(|date| {
                sm_core::dates::at(date.with_timezone(&chrono::Local).naive_local(), &sm_core::t!("reading.date"))
            })
            .unwrap_or_default();
        let content = match self.body {
            Some(_) => self.html_body(self.key.clone(), cx).into_any_element(),
            None => loading("window-body-loading", IconName::Mail, sm_core::t!("reading.loading"), muted),
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .children(gpui_look::frame::title_bar(message.subject.clone(), window, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .gap_4()
                    .child(div().text_xl().font_semibold().child(message.subject.clone()))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(Avatar::new().name(message.from.clone()))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_sm().font_semibold().child(message.from.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(sm_core::t!("reading.to", address = self.to.clone())),
                                    ),
                            )
                            .relative()
                            .child(crate::reading::header_probe(self.wide.clone()))
                            .child(
                                v_flex()
                                    .items_end()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .child(self.reply_button(
                                                "window-reply",
                                                IconName::Reply,
                                                sm_core::t!("reading.reply"),
                                                Respond::Reply,
                                                cx,
                                            ))
                                            .child(self.reply_button(
                                                "window-reply-all",
                                                IconName::ReplyAll,
                                                sm_core::t!("reading.reply_all"),
                                                Respond::ReplyAll,
                                                cx,
                                            ))
                                            .child(self.reply_button(
                                                "window-forward",
                                                IconName::Forward,
                                                sm_core::t!("reading.forward"),
                                                Respond::Forward,
                                                cx,
                                            )),
                                    )
                                    .child(div().text_xs().text_color(muted).child(date)),
                            ),
                    )
                    .child(div().h_px().flex_none().bg(border))
                    .child(content),
            )
    }
}

impl MailWindow {
    pub fn open_window(
        &mut self,
        folder: String,
        message: MessageSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.want_body(&folder, &message.id);
        let key = (self.selected.0, folder, message.id.clone());
        let app = cx.try_global::<gpui_look::frame::AppWindow>().cloned();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some(message.subject.clone().into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(820.), px(720.)), cx))),
            window_min_size: Some(size(px(420.), px(320.))),
            app_id: app.as_ref().map(|app| app.app_id.to_string()),
            icon: app.and_then(|app| app.icon),
            ..Default::default()
        };
        let main = cx.entity();
        let this = &*self;
        if let Err(error) =
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|cx| MessageWindow::new(&main, this, key, message, cx)))
        {
            window.push_notification(Notification::error(error.to_string()), cx);
        }
    }
}
