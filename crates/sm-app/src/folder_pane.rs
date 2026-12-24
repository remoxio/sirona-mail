// The folder pane: accounts, their folders and the sign-in form.
use crate::*;

impl MailWindow {
    pub(crate) fn chevron(
        &self,
        id: SharedString,
        key: FolderKey,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id(id)
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle(key.clone(), cx);
            }))
    }

    pub(crate) fn folder_row(
        &self,
        key: &FolderKey,
        folder: &sm_core::Folder,
        depth: usize,
        expanded: Option<bool>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let selected = *key == self.selected && !self.unified;
        let (active, accent, hover, muted) =
            (theme.sidebar_accent, theme.primary, theme.sidebar_accent.opacity(0.5), theme.muted_foreground);
        let drop = theme.drop_target;
        let chevron = expanded.map(|open| self.chevron(key_id("chevron", key), key.clone(), open, cx));
        let (target, into) = (key.clone(), folder.id.clone());
        let (onto, menu_folder, mail) = (folder.clone(), folder.clone(), cx.weak_entity());
        let account = key.0;
        let dragged = folder_actions::own_folder(folder).then(|| folder_actions::DraggedFolder {
            account,
            id: folder.id.clone(),
            name: folder.name.clone(),
        });
        h_flex()
            .id(key_id("folder", key))
            .h(px(30.))
            .pl(px(4. + depth as f32 * 16.))
            .pr_2()
            .gap_1p5()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .map(|row| if selected { row.bg(active).font_semibold() } else { row.hover(|style| style.bg(hover)) })
            .child(div().w(px(16.)).flex_none().children(chevron))
            .child(Icon::new(role_icon(folder.role)).small().text_color(if selected { accent } else { muted }))
            .child(div().flex_1().min_w_0().truncate().child(folder.name.clone()))
            // Outlook: Drafts and Junk show totals, others unread.
            .map(|row| match folder.role {
                Some(FolderRole::Drafts | FolderRole::Junk) if folder.total > 0 => {
                    row.child(div().text_xs().text_color(muted).child(format!("[{}]", folder.total)))
                }
                Some(FolderRole::Drafts | FolderRole::Junk) => row,
                _ if folder.unread > 0 => {
                    row.child(div().text_xs().font_semibold().text_color(accent).child(folder.unread.to_string()))
                }
                _ => row,
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.send_waiting(&target, window, cx);
                this.select(target.clone(), cx)
            }))
            .drag_over::<message_tabs::DraggedMessage>(move |style, _, _, _| style.bg(drop))
            .on_drop(cx.listener(move |this, dragged: &message_tabs::DraggedMessage, window, cx| {
                this.dragging.set(false);
                let (folder, ids) = (dragged.folder.clone(), dragged.ids.clone());
                this.act_on(Act::Move(into.clone()), folder, ids, window, cx);
            }))
            .drag_over::<folder_actions::DraggedFolder>(move |style, _, _, _| style.bg(drop))
            .on_drop(cx.listener(move |this, dragged: &folder_actions::DraggedFolder, _, cx| {
                this.drop_folder(dragged, Some(&onto), cx)
            }))
            .when_some(dragged, |row, dragged| row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())))
            .context_menu(move |menu, _, _| MailWindow::folder_menu(account, &menu_folder, menu, mail.clone()))
    }

    pub(crate) fn sign_in_form(&self, index: usize, reason: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = matches!(self.status[index], Status::Browser);
        let provider = self.engine.signs_in_with(index);
        let hint = match provider {
            Some(provider) if waiting => sm_core::t!("folder.sign_in.waiting", provider = provider),
            Some(provider) => sm_core::t!("folder.sign_in.browser", provider = provider),
            None => sm_core::t!("folder.sign_in.password"),
        };
        let button = match provider {
            Some(provider) => Button::new("sign-in")
                .primary()
                .small()
                .label(match waiting {
                    true => sm_core::t!("folder.sign_in.open_again", provider = provider),
                    false => sm_core::t!("folder.sign_in.with", provider = provider),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.engine.authorize(index);
                    cx.notify();
                })),
            None => Button::new("sign-in")
                .primary()
                .small()
                .label(sm_core::t!("folder.sign_in.button"))
                .on_click(cx.listener(|this, _, window, cx| this.sign_in(window, cx))),
        };
        v_flex()
            .p_3()
            .gap_2()
            .child(
                div()
                    .font_semibold()
                    .child(sm_core::t!("folder.sign_in.title", address = self.accounts[index].address)),
            )
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint))
            .children(reason.map(|reason| div().text_xs().text_color(cx.theme().danger).child(reason.to_string())))
            .when(provider.is_none(), |form| form.child(Input::new(&self.password).small()))
            .child(button)
    }

    pub(crate) fn account_pane(&self, content: Option<AnyElement>, icon: IconName, cx: &mut Context<Self>) -> Div {
        let index = self.selected.0;
        let account = &self.accounts[index];
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child({
                let icon = div().size(px(16.)).flex().items_center().justify_center().text_color(rgb(account.color));
                let (count, x, _) = self.entering;
                match count == 0 || x != 0. || cx.reduce_motion() {
                    true => icon.child(account_icon::draw(&account.icon, px(16.))).into_any_element(),
                    false => {
                        let name = account.icon.clone();
                        icon.with_animation(("header-icon", count), glide::animation(glide::ICON), move |icon, t| {
                            icon.child(account_icon::draw(&name, px(14. + 2. * t)))
                        })
                        .into_any_element()
                    }
                }
            })
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_xs().font_semibold().child(account.name.to_uppercase()))
                    .child(div().text_xs().truncate().text_color(muted).child(account.address.clone())),
            );
        let pane = v_flex().size_full().bg(theme.sidebar).text_sm().child(header);
        match &self.status[index] {
            Status::SignIn(reason) => {
                return pane.child(self.sign_in_form(index, reason.as_deref(), cx)).children(content);
            }
            Status::Browser => return pane.child(self.sign_in_form(index, None, cx)).children(content),
            _ => {}
        }
        let footer = match &self.status[index] {
            Status::Failed(reason) => Some(
                v_flex()
                    .p_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().text_xs().text_color(theme.danger).child(reason.clone()))
                    .child(
                        Button::new("retry")
                            .small()
                            .icon(IconName::RefreshCw)
                            .label(sm_core::t!("folder.retry"))
                            .on_click(cx.listener(move |this, _, _, cx| this.retry(index, cx))),
                    ),
            ),
            Status::Connecting if content.is_some() => {
                Some(v_flex().p_3().text_xs().text_color(muted).child(sm_core::t!("folder.connecting")))
            }
            _ => None,
        };
        let Some(content) = content else {
            let text = match self.status[index] {
                Status::Failed(_) => String::new(),
                Status::Ready => sm_core::t!("folder.loading"),
                _ => sm_core::t!("folder.connecting"),
            };
            return pane.child(loading("folders-loading", icon, text, muted)).children(footer);
        };
        pane.child(content).children(footer)
    }

    pub(crate) fn folder_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let index = self.selected.0;
        let content = (!self.accounts[index].folders.is_empty()).then(|| {
            let mut tree = v_flex().flex_1().min_h_0().p_2();
            let mut heading = true;
            for row in folder_tree::rows(index, &self.accounts[index].folders, &self.collapsed) {
                if heading && row.depth == 0 && row.folder.role.is_none() {
                    heading = false;
                    let muted = cx.theme().muted_foreground;
                    let drop = cx.theme().drop_target;
                    let heading = h_flex()
                        .id("folders-heading")
                        .px_2()
                        .pt_3()
                        .pb_1()
                        .justify_between()
                        .text_xs()
                        .font_semibold()
                        .text_color(muted)
                        .rounded(cx.theme().radius)
                        .child(sm_core::t!("folder.heading"))
                        .child(
                            Button::new("new-folder")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Plus)
                                .tooltip(sm_core::t!("folder.new.tip"))
                                .on_click(cx.listener(|this, _, window, cx| this.new_top_folder(window, cx))),
                        )
                        .drag_over::<folder_actions::DraggedFolder>(move |style, _, _, _| style.bg(drop))
                        .on_drop(cx.listener(|this, dragged: &folder_actions::DraggedFolder, _, cx| {
                            this.drop_folder(dragged, None, cx)
                        }));
                    tree = tree.child(heading);
                }
                tree = tree.child(self.folder_row(&row.key, row.folder, row.depth, row.expanded, cx));
            }
            tree.overflow_y_scrollbar().into_any_element()
        });
        self.account_pane(content, IconName::Mail, cx)
    }
}
