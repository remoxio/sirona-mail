// The reading pane beside or below the list.
use crate::*;

impl MailWindow {
    pub(crate) fn reading_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.message_view(cx);
        self.tabbed(content, window, cx)
    }

    pub(crate) fn message_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let account = self.selected.0;
        if self.tab == 0 && self.selection.len() > 1 {
            let picked = sm_core::t!("reading.selected", count = self.selection.len());
            return placeholder(IconName::Mails, picked, muted).into_any_element();
        }
        let Some((folder, message)) = self.shown() else {
            return placeholder(IconName::Mail, sm_core::t!("reading.none"), muted).into_any_element();
        };
        let key = (account, folder, message.id.clone());
        let body = self.bodies.get(&key);
        let to = sm_core::t!("reading.to", address = self.accounts[account].address);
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
            .child(
                h_flex()
                    .gap_3()
                    .child(self.avatar(&message.from_address, &message.from))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_semibold().child(message.from.clone()))
                            .child(div().text_xs().text_color(muted).child(to)),
                    )
                    .child(div().text_xs().text_color(muted).child(date))
                    .children(
                        [
                            ("pane-reply", IconName::Reply, sm_core::t!("reading.reply"), Respond::Reply),
                            ("pane-reply-all", IconName::ReplyAll, sm_core::t!("reading.reply_all"), Respond::ReplyAll),
                            ("pane-forward", IconName::Forward, sm_core::t!("reading.forward"), Respond::Forward),
                        ]
                        .map(|(id, icon, tip, respond)| {
                            self.respond_button(Button::new(id).ghost().small().icon(icon).tooltip(tip), respond, cx)
                        }),
                    )
                    .children(self.unknown_sender(account, body).map(|sender| {
                        let start = Contact { name: sender.name, emails: vec![sender.address], ..Contact::default() };
                        Button::new("add-sender")
                            .ghost()
                            .small()
                            .icon(IconName::UserPlus)
                            .tooltip(sm_core::t!("reading.add_contact"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_contact(account, None, start.clone(), window, cx)
                            }))
                    })),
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
            .when_some(body.filter(|body| !body.attachments.is_empty()), |pane, body| {
                pane.child(self.attachment_chips(key.clone(), &body.attachments, cx))
            })
            .child(div().h_px().flex_none().bg(cx.theme().border))
            .child(match body {
                Some(_) => self.html_body(key.clone(), cx).into_any_element(),
                None => div().text_sm().text_color(muted).child(sm_core::t!("reading.loading")).into_any_element(),
            })
            .into_any_element()
    }
}
