// Around the panes: the account tabs, the module rail and the toolbar's settings.
use crate::*;

impl MailWindow {
    pub(crate) fn act_button(&self, button: Button, act: Act, cx: &mut Context<Self>) -> Button {
        let disabled = self.targets().is_none();
        button.disabled(disabled).on_click(cx.listener(move |this, _, window, cx| this.act(act.clone(), window, cx)))
    }

    pub(crate) fn move_button(&self, look: Look, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let account = self.selected.0;
        let here = self.targets().map(|(folder, _)| folder);
        let rows: Vec<(String, String, usize)> =
            folder_tree::rows(account, &self.accounts[account].folders, &HashSet::new())
                .into_iter()
                .filter(|row| Some(&row.folder.id) != here.as_ref())
                .map(|row| (row.folder.id.clone(), row.folder.name.clone(), row.depth))
                .collect();
        let mail = cx.weak_entity();
        look.button(Button::new("move"), Icon::default().path("icons/folder-input.svg"), sm_core::t!("toolbar.move"))
            .disabled(here.is_none())
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.scrollable(true).max_h(px(420.));
                for (id, name, depth) in &rows {
                    let (mail, id) = (mail.clone(), id.clone());
                    let label = format!("{}{name}", "    ".repeat(*depth));
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |this, cx| this.act(Act::Move(id.clone()), window, cx));
                    }));
                }
                menu
            })
    }

    // Gmail: labels to add, and the one shown to take away.
    pub(crate) fn label_button(&self, look: Look, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let account = self.selected.0;
        let here = self.targets().map(|(folder, _)| folder);
        let rows: Vec<(String, String, usize)> =
            folder_tree::rows(account, &self.accounts[account].folders, &HashSet::new())
                .into_iter()
                .filter(|row| row.folder.role.is_none() && Some(&row.folder.id) != here.as_ref())
                .map(|row| (row.folder.id.clone(), row.folder.name.clone(), row.depth))
                .collect();
        let labelled = here.as_ref().filter(|here| self.role_of(here).is_none()).map(|here| self.folder_name(here));
        let mail = cx.weak_entity();
        look.button(Button::new("label"), Icon::default().path("icons/tag.svg"), sm_core::t!("toolbar.label"))
            .disabled(here.is_none())
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.scrollable(true).max_h(px(420.));
                if let Some(name) = &labelled {
                    let mail = mail.clone();
                    let remove = PopupMenuItem::new(sm_core::t!("toolbar.label.remove", name = name))
                        .icon(Icon::default().path("icons/tag-x.svg"));
                    menu = menu.item(remove.on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |this, cx| this.act(Act::Unlabel, window, cx));
                    }));
                    menu = menu.separator();
                }
                for (id, name, depth) in &rows {
                    let (mail, id) = (mail.clone(), id.clone());
                    let label = format!("{}{name}", "    ".repeat(*depth));
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |this, cx| this.act(Act::Label(id.clone()), window, cx));
                    }));
                }
                menu
            })
    }

    // Waits for the body, which holds the headers and text it needs.
    pub(crate) fn respond_button(&self, button: Button, respond: Respond, cx: &mut Context<Self>) -> Button {
        let account = self.selected.0;
        let ready =
            self.shown().is_some_and(|(folder, message)| self.bodies.contains_key(&(account, folder, message.id)));
        button.disabled(!ready).on_click(cx.listener(move |this, _, window, cx| this.respond(respond, window, cx)))
    }

    // An account's tile: its colour and icon, or its picture on white.
    fn account_tile(account: &Account, side: Pixels) -> Div {
        let picture = account_icon::picture(&account.icon).is_some();
        div()
            .size(side)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(side * 0.25)
            // A picture on a light tile: a red icon on a red one would vanish.
            .bg(if picture { white() } else { rgb(account.color).into() })
            .text_color(white())
            .child(account_icon::draw(&account.icon, if picture { side * 0.8 } else { side * 0.6 }))
    }

    // The open account's modules, Outlook's app bar.
    pub(crate) fn module_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (ink, muted, accent, shade) = (theme.foreground, theme.muted_foreground, theme.primary, theme.title_bar);
        let account = self.selected.0;
        let unread = self.accounts.get(account).map_or(0, folder_tree::inbox_unread);
        let mut rail = v_flex()
            .w(px(64.))
            .h_full()
            .py_1()
            .gap_0p5()
            .items_center()
            .bg(shade)
            .border_r_1()
            .border_color(theme.border)
            .relative()
            .child(self.rail_glide.mark(Some(self.view as usize), cx, move |slot, window| {
                let top = slot.origin.y + px(10.);
                window.paint_quad(fill(
                    Bounds::new(point(slot.origin.x, top), size(px(3.), slot.size.height - px(20.))),
                    accent,
                ));
            }));
        for (view, icon, _) in VIEWS.into_iter().filter(|(view, ..)| self.offers(account, *view)) {
            let on = view == self.view;
            let count = if view == View::Mail { unread } else { 0 };
            let title = crate::view_title(view);
            let item = v_flex()
                .id(("module", view as usize))
                .relative()
                .w(px(56.))
                .py_1p5()
                .gap_0p5()
                .items_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if on { accent } else { muted })
                .when(on, |item| item.bg(accent.opacity(0.12)))
                .when(!on, |item| item.hover(|item| item.text_color(ink).bg(ink.opacity(0.06))))
                .child(Icon::new(icon).size(px(20.)))
                .child(div().text_size(px(10.)).font_medium().max_w_full().truncate().child(title.clone()))
                .when(count > 0, |item| {
                    item.child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .left(px(32.))
                            .h(px(16.))
                            .min_w(px(16.))
                            .px_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(accent)
                            .text_color(white())
                            .text_size(px(9.))
                            .font_semibold()
                            .child(compact(count)),
                    )
                })
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.show(view, cx)));
            rail = rail.child(
                h_flex().relative().w_full().justify_center().child(self.rail_glide.slot(view as usize)).child(item),
            );
        }
        let focus = self.focus.clone();
        rail.child(div().flex_1()).child(
            Button::new("rail-settings").ghost().icon(IconName::Settings).dropdown_menu_with_anchor(
                Anchor::BottomLeft,
                move |menu, _, _| {
                    menu.action_context(focus.clone())
                        .menu(sm_core::t!("rail.menu.accounts"), Box::new(ManageAccounts))
                        .menu(sm_core::t!("rail.menu.add_account"), Box::new(AddAccount))
                        .separator()
                        .menu(sm_core::t!("rail.menu.rules"), Box::new(EditRules))
                        .menu(sm_core::t!("rail.menu.settings"), Box::new(OpenSettings))
                        .separator()
                        .menu(sm_core::t!("rail.menu.shortcuts"), Box::new(ShowShortcuts))
                        .menu(sm_core::t!("rail.menu.about"), Box::new(AboutApp))
                },
            ),
        )
    }

    // One tab an account, as the desktop's own tab bar looks (gpui-helper's: Breeze's, Finder's…).
    pub(crate) fn account_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (accent, text, muted) = (theme.primary, theme.foreground, theme.muted_foreground);
        let pill = move |count: u32, on: bool| {
            div()
                .h(px(16.))
                .min_w(px(16.))
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(if on { accent } else { muted.opacity(0.25) })
                .text_color(if on { white() } else { text })
                .text_size(px(10.))
                .font_semibold()
                .child(compact(count))
        };
        // The right-clicked tab's account, for the bar's menu.
        let clicked = Rc::new(Cell::new(self.selected.0));
        let mut keys = Vec::new();
        let mut tabs = Vec::new();
        for (index, account) in self.accounts.iter().enumerate().filter(|(index, _)| self.on_rail(*index)) {
            let unread = if self.offers(index, View::Mail) { folder_tree::inbox_unread(account) } else { 0 };
            let on = index == self.selected.0;
            let address = SharedString::from(account.address.clone());
            let label = h_flex()
                .gap_2()
                .min_w_0()
                .child(Self::account_tile(account, px(18.)))
                .child(div().max_w(px(180.)).truncate().child(account.name.clone()))
                .when(unread > 0, |label| label.child(pill(unread, on)));
            let right = clicked.clone();
            tabs.push(
                Tab::new()
                    .aria_label(account.name.clone())
                    .child(div().px_1().child(label))
                    .tooltip(move |window, cx| Tooltip::new(address.clone()).build(window, cx))
                    .on_mouse_down(MouseButton::Right, move |_, _, _| right.set(index)),
            );
            keys.push(index);
        }
        let selected = keys.iter().position(|index| *index == self.selected.0).unwrap_or_default();
        let bar = TabBar::new("accounts")
            .selected_index(selected)
            .children(tabs)
            .on_click(cx.listener(move |this, at: &usize, _, cx| this.open_tab_of(keys[*at] + 1, cx)));
        let add = Button::new("add-account")
            .icon(IconName::Plus)
            .tooltip(sm_core::t!("rail.add_account"))
            .on_click(cx.listener(|this, _, window, cx| this.edit_account(None, window, cx)));
        let mail = cx.weak_entity();
        div().child(gpui_look::tab_bar_with_new(bar, add, cx)).context_menu(move |menu, _, cx| match mail.upgrade() {
            Some(this) => this.read(cx).account_menu(clicked.get(), menu, mail.clone()),
            None => menu,
        })
    }

    fn open_tab_of(&mut self, key: usize, cx: &mut Context<Self>) {
        self.switch(key - 1, cx);
    }

    // Labels with the mail buttons when the window has room for them in this language.
    pub(crate) fn roomy(&self, style: ToolbarStyle, window: &Window, cx: &App) -> bool {
        let keys = ["toolbar.delete", "toolbar.archive", "toolbar.move", "snooze.button", "toolbar.report_junk"];
        let keys = keys.iter().chain(&[
            "toolbar.reply",
            "toolbar.reply_all",
            "toolbar.forward_mail",
            "toolbar.read_unread",
            "toolbar.flag",
        ]);
        // Sized as the Qt style's tool button, where it draws them.
        let tool = cx.try_global::<gpui_kit::component::ToolkitControls>().and_then(|qt| qt.tool.as_ref());
        let (icon, inset) = tool.map_or((16., 9.), |tool| (f32::from(tool.icon), f32::from(tool.inset)));
        // shortcut: about 7 px a letter; the rest of the bar takes 360.
        let buttons: f32 = keys
            .map(|key| sm_core::l10n::tr(key).chars().count() as f32 * 7.)
            .map(|text| match style {
                ToolbarStyle::TextUnder => text.max(icon),
                _ => icon + 4. + text,
            })
            .map(|width| width + inset * 2. + 4.)
            .sum();
        window.viewport_size().width >= px(buttons + 360.)
    }

    fn kde() -> bool {
        desktop_look::theme::on_desktop("KDE")
    }

    // The styles offered, in KDE's order there: none on GNOME, whose apps show icons alone.
    fn toolbar_styles() -> Vec<(ToolbarStyle, String)> {
        let label = |style| match style {
            ToolbarStyle::Icons => sm_core::t!("toolbar.style.icons"),
            ToolbarStyle::Text => sm_core::t!("toolbar.style.text"),
            ToolbarStyle::IconsAndText => sm_core::t!("toolbar.style.icons_text"),
            ToolbarStyle::TextUnder => sm_core::t!("toolbar.style.text_under"),
        };
        let styles = match () {
            _ if desktop_look::theme::on_desktop("GNOME") => vec![],
            _ if Self::kde() => {
                vec![ToolbarStyle::Icons, ToolbarStyle::Text, ToolbarStyle::IconsAndText, ToolbarStyle::TextUnder]
            }
            _ if cfg!(target_os = "macos") => vec![ToolbarStyle::Icons, ToolbarStyle::IconsAndText, ToolbarStyle::Text],
            _ => vec![ToolbarStyle::Icons, ToolbarStyle::IconsAndText],
        };
        styles.into_iter().map(|style| (style, label(style))).collect()
    }

    // KDE's choice for its apps' toolbars, from System Settings.
    fn desktop_toolbar() -> ToolbarStyle {
        let kde = Self::kde().then(|| desktop_look::desktop::kde_setting("Toolbar style", "ToolButtonStyle")).flatten();
        match kde.as_deref() {
            Some("NoText") => ToolbarStyle::Icons,
            Some("TextOnly") => ToolbarStyle::Text,
            Some("TextUnderIcon") => ToolbarStyle::TextUnder,
            _ => ToolbarStyle::IconsAndText,
        }
    }

    // One not offered here, as text alone set on macOS, shows as the default.
    fn style_of(settings: &Settings) -> ToolbarStyle {
        let style = settings.toolbar.unwrap_or_else(Self::desktop_toolbar);
        match Self::toolbar_styles().iter().any(|(offered, _)| *offered == style) {
            true => style,
            false => ToolbarStyle::default(),
        }
    }

    pub(crate) fn toolbar_style(&self) -> ToolbarStyle {
        Self::style_of(&self.settings)
    }

    // What Qt's tool buttons are drawn for; the simplified ribbon's as a toolbar's with small icons.
    pub(crate) fn toolbar_layout(settings: &Settings) -> gpui_look::ToolbarLayout {
        if settings.command_bar == sm_engine::CommandBar::Simplified {
            return gpui_look::ToolbarLayout { icon: Self::kde().then_some(16), under: false };
        }
        let icon = settings.toolbar_icons.filter(|_| Self::kde());
        gpui_look::ToolbarLayout { icon, under: Self::style_of(settings) == ToolbarStyle::TextUnder }
    }

    pub(crate) fn toolbar_menu(
        menu: PopupMenu,
        mail: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let settings = mail.upgrade().map(|this| this.read(cx).settings.clone()).unwrap_or_default();
        let current = Self::style_of(&settings);
        let set = |mail: &WeakEntity<Self>, change: Box<dyn Fn(&mut Settings)>| {
            let mail = mail.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = mail.update(cx, |this, cx| this.change_settings(window, cx, |settings| change(settings)));
            }
        };
        let styles = {
            let mail = mail.clone();
            move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                Self::toolbar_styles().into_iter().fold(menu, |menu, (style, label)| {
                    let click = set(&mail, Box::new(move |settings| settings.toolbar = Some(style)));
                    menu.item(PopupMenuItem::new(label).checked(current == style).on_click(click))
                })
            }
        };
        if !Self::kde() {
            return styles(menu, window, cx);
        }
        let icons = settings.toolbar_icons;
        let sizes = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let sizes = [
                (None, sm_core::t!("toolbar.icon_size.default")),
                (Some(16), sm_core::t!("toolbar.icon_size.small")),
                (Some(22), sm_core::t!("toolbar.icon_size.medium")),
                (Some(32), sm_core::t!("toolbar.icon_size.large")),
                (Some(48), sm_core::t!("toolbar.icon_size.huge")),
            ];
            sizes.into_iter().fold(menu, |menu, (size, label)| {
                let click = set(&mail, Box::new(move |settings| settings.toolbar_icons = size));
                menu.item(PopupMenuItem::new(label).checked(icons == size).on_click(click))
            })
        };
        menu.submenu(sm_core::t!("toolbar.text_position"), window, cx, styles).submenu(
            sm_core::t!("toolbar.icon_size"),
            window,
            cx,
            sizes,
        )
    }
}
