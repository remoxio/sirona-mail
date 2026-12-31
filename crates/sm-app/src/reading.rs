// The reading pane beside or below the list.
use crate::html_view::HtmlHost;
use crate::*;

// Learns while drawing whether a mail's header has room for labelled buttons, as OWA's.
pub(crate) fn header_probe(wide: Rc<Cell<bool>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let room = bounds.size.width >= px(600.);
            if wide.replace(room) != room {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

impl MailWindow {
    // The conversation's other mail in this folder, newest first, a click opens one.
    fn conversation_stack(&self, message: &MessageSummary, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != 0 || !self.threaded() {
            return None;
        }
        let listed = self.listed()?;
        let thread = listed.iter().find(|listed| listed.id == message.id).map(conversations::key)?;
        let others: Vec<&MessageSummary> =
            listed.iter().filter(|other| conversations::key(other) == thread && other.id != message.id).collect();
        if others.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (muted, border, hover) = (theme.muted_foreground, theme.border, theme.list_hover);
        let now = chrono::Local::now();
        let cards =
            others.into_iter().map(|other| {
                let id = other.id.clone();
                h_flex()
                    .id(SharedString::from(format!("stacked-{}", other.id)))
                    .px_3()
                    .py_1p5()
                    .gap_3()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|card| card.bg(hover))
                    .child(
                        div()
                            .flex_none()
                            .w(px(140.))
                            .text_sm()
                            .truncate()
                            .when(other.unread, |name| name.font_semibold())
                            .child(other.from.clone()),
                    )
                    .child(div().flex_1().min_w_0().text_xs().text_color(muted).truncate().child(other.preview.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(sm_core::dates::group_and_time(other.date, now).1),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.click_row(id.clone(), Modifiers::default(), window, cx)
                    }))
            });
        Some(
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(sm_core::t!("reading.conversation")))
                .children(cards),
        )
    }

    pub(crate) fn reading_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.message_view(cx);
        self.tabbed(content, window, cx)
    }

    // The reading pane off: the opened mail over the list, with Close and the mails before and after it.
    pub(crate) fn fill_reader(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tool =
            |id: &'static str, icon: IconName, tip: String| Button::new(id).ghost().small().icon(icon).tooltip(tip);
        let bar = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(tool("fill-close", IconName::Close, sm_core::t!("reading.close")).on_click(cx.listener(
                |this, _, window, cx| {
                    this.reading_open = false;
                    window.focus(&this.list_focus, cx);
                    cx.notify();
                },
            )))
            .child(
                tool("fill-previous", IconName::ChevronUp, sm_core::t!("reading.previous"))
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1, false, cx))),
            )
            .child(
                tool("fill-next", IconName::ChevronDown, sm_core::t!("reading.next"))
                    .on_click(cx.listener(|this, _, _, cx| this.step(1, false, cx))),
            );
        let pane = self.reading_pane(window, cx).into_any_element();
        v_flex().size_full().child(bar).child(div().flex_1().min_h_0().child(pane)).into_any_element()
    }

    // Swaps to the next mail once its body is laid out, so the pane never shows half of one.
    fn held(&self, folder: String, message: MessageSummary, cx: &mut Context<Self>) -> (String, MessageSummary) {
        const HOLD: std::time::Duration = std::time::Duration::from_millis(400);
        let drawn = |folder: &str, id: &str| self.laid_out(&(self.selected.0, folder.to_string(), id.to_string()));
        if drawn(&folder, &message.id) {
            self.holding.set(None);
            *self.last_read.borrow_mut() = Some((folder.clone(), message.clone()));
            return (folder, message);
        }
        let last = self.last_read.borrow().clone().filter(|(folder, last)| drawn(folder, &last.id));
        let Some(last) = last else { return (folder, message) };
        let since = self.holding.get().unwrap_or_else(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOLD).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
            std::time::Instant::now()
        });
        self.holding.set(Some(since));
        if since.elapsed() < HOLD { last } else { (folder, message) }
    }

    fn add_sender_button(&self, account: usize, body: Option<&MessageBody>, cx: &mut Context<Self>) -> Option<Button> {
        self.unknown_sender(account, body).map(|sender| {
            let start = Contact { name: sender.name, emails: vec![sender.address], ..Contact::default() };
            Button::new("add-sender")
                .ghost()
                .tool_button()
                .small()
                .icon(IconName::UserPlus)
                .tooltip(sm_core::t!("reading.add_contact"))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.edit_contact(account, None, start.clone(), window, cx)),
                )
        })
    }

    // What else can be done with the mail read.
    fn more_button(&self, folder: &str, message: &MessageSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let (mail, folder, message) = (cx.weak_entity(), folder.to_string(), message.clone());
        let button = Button::new("pane-more").ghost().tool_button().small().icon(IconName::Ellipsis);
        button.tooltip(sm_core::t!("common.more")).dropdown_menu(move |menu, _, _| {
            let menu = menu.item(crate::list::window_item(&mail, &folder, &message)).separator();
            crate::list::file_items(&mail, &folder, &message).into_iter().fold(menu, PopupMenu::item)
        })
    }

    pub(crate) fn message_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let account = self.selected.0;
        if self.tab == 0 && self.selection.len() > 1 {
            let picked = sm_core::t!("reading.selected", count = self.selection.len());
            return placeholder(IconName::Mails, picked, muted).into_any_element();
        }
        if let Some(composer) = self.writing() {
            return composer.into_any_element();
        }
        let Some((folder, message)) = self.shown() else {
            return placeholder(IconName::Mail, sm_core::t!("reading.none"), muted).into_any_element();
        };
        let tab = self.tab.checked_sub(1).and_then(|at| self.tabs.get(at));
        if let Some((tab, view)) = tab.and_then(|tab| Some((tab, tab.attachment.clone()?))) {
            return self.attachment_frame(tab.subject.clone(), view, false, cx);
        }
        let (folder, message) = self.held(folder, message, cx);
        let key = (account, folder, message.id.clone());
        let body = self.bodies.get(&key);
        let date = chrono::DateTime::from_timestamp(message.date, 0)
            .map(|date| {
                sm_core::dates::at(date.with_timezone(&chrono::Local).naive_local(), &sm_core::t!("reading.date"))
            })
            .unwrap_or_default();
        v_flex()
            .size_full()
            .p_4()
            .gap_4()
            .child(div().text_xl().font_semibold().child(message.subject.clone()))
            .children(self.conversation_stack(&message, cx))
            .child(
                h_flex()
                    .gap_3()
                    .child(self.avatar(&message.from_address, &message.from))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_semibold().child(message.from.clone()))
                            .children(recipients(body, muted)),
                    )
                    .relative()
                    .child(header_probe(self.header_wide.clone()))
                    .child(
                        v_flex()
                            .items_end()
                            .gap_1()
                            .child(
                                h_flex()
                                    .children(
                                        [
                                            (
                                                "pane-reply",
                                                IconName::Reply,
                                                sm_core::t!("reading.reply"),
                                                Respond::Reply,
                                            ),
                                            (
                                                "pane-reply-all",
                                                IconName::ReplyAll,
                                                sm_core::t!("reading.reply_all"),
                                                Respond::ReplyAll,
                                            ),
                                            (
                                                "pane-forward",
                                                IconName::Forward,
                                                sm_core::t!("reading.forward"),
                                                Respond::Forward,
                                            ),
                                        ]
                                        .map(|(id, icon, tip, respond)| {
                                            let button = Button::new(id).ghost().tool_button().small().icon(icon);
                                            let button = if self.header_wide.get() {
                                                button.label(tip)
                                            } else {
                                                button.tooltip(tip)
                                            };
                                            self.respond_button(button, respond, cx)
                                        }),
                                    )
                                    .children(self.add_sender_button(account, body, cx))
                                    .child(self.more_button(&key.1, &message, cx)),
                            )
                            .child(div().text_xs().text_color(muted).child(date)),
                    ),
            )
            .children(
                body.and_then(|body| body.invitation.as_deref())
                    .and_then(|text| self.invitation_card(account, text, cx)),
            )
            .when(self.current().is_some_and(|folder| folder.role == Some(FolderRole::Drafts)), |pane| {
                let (folder, message) = (key.1.clone(), message.clone());
                pane.child(
                    div().child(
                        Button::new("edit-draft")
                            .small()
                            .outline()
                            .icon(IconName::Pencil)
                            .label(sm_core::t!("reading.edit_draft"))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.edit_draft(&folder, &message, window, cx)),
                            ),
                    ),
                )
            })
            .children(body.and_then(|body| self.unsubscribe_bar(&key.1, body, cx)))
            .children(body.and_then(|body| self.receipt_bar(&key.1, &message, body, cx)))
            .children(self.ai_bar(&key, cx))
            .children(self.translation_bar(&key, cx))
            .when_some(body.filter(|body| !body.attachments.is_empty()), |pane, body| {
                pane.child(self.attachment_chips(key.clone(), &body.attachments, cx))
            })
            .child(div().h_px().flex_none().bg(cx.theme().border))
            .child(match body {
                Some(_) => self.html_body(key.clone(), cx).into_any_element(),
                None => loading("body-loading", IconName::Mail, sm_core::t!("reading.loading"), muted),
            })
            // An opened attachment covers the whole mail.
            .relative()
            .when_some(self.attachment_pane.as_ref().filter(|(shown, _, _)| *shown == key), |pane, (_, name, view)| {
                pane.child(div().absolute().inset_0().occlude().child(self.attachment_frame(
                    name.clone(),
                    view.clone(),
                    true,
                    cx,
                )))
            })
            .into_any_element()
    }
}

// The To and Cc lines, as the mail names them; the whole list on hover.
pub(crate) fn recipients(body: Option<&MessageBody>, muted: Hsla) -> Vec<AnyElement> {
    // Keeps its height until the mail is here.
    let lines = body.map_or_else(|| vec![" ".to_string()], |body| body.headers.recipients());
    let line = |(at, line): (usize, String)| {
        let whole = SharedString::from(line);
        let shown = whole.clone();
        div()
            .id(("recipients", at))
            .text_xs()
            .text_color(muted)
            .truncate()
            .child(shown)
            .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
            .into_any_element()
    };
    lines.into_iter().enumerate().map(line).collect()
}
