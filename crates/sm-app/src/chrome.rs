// Around the panes: the account card and module rail, and the toolbar's settings.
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
            .child(account_icon::draw(&account.icon, side * 0.7))
    }

    // Accounts with something to show, in their order: Ctrl+1…9 and the switcher's rows.
    pub(crate) fn rail_accounts(&self) -> Vec<usize> {
        (0..self.accounts.len()).filter(|index| self.on_rail(*index) && self.owner_of(*index) == *index).collect()
    }

    fn unread_of(&self, index: usize) -> u32 {
        match self.offers(index, View::Mail) {
            true => self.accounts.get(index).map_or(0, folder_tree::inbox_unread),
            false => 0,
        }
    }

    pub(crate) fn toggle_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.switcher {
            Some(_) => self.close_switcher(window, cx),
            None => {
                let owner = self.owner_of(self.selected.0);
                let at = self.rail_accounts().iter().position(|index| *index == owner);
                self.switcher = Some(at.unwrap_or_default());
                window.focus(&self.switcher_focus, cx);
                cx.notify();
            }
        }
    }

    fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn step_switcher(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.rail_accounts().len() as isize;
        if let Some(at) = self.switcher.as_mut().filter(|_| count > 0) {
            *at = (*at as isize + step).rem_euclid(count) as usize;
            cx.notify();
        }
    }

    pub(crate) fn pick_account(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.rail_accounts().get(at).copied() {
            self.switch(index, cx);
        }
        if self.switcher.is_some() {
            self.close_switcher(window, cx);
        }
    }

    // The open account over its modules; a click or Ctrl+0 lists the others.
    fn account_card(&self, wide: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (ink, muted) = (theme.foreground, theme.muted_foreground);
        let look = Surfaces::get(cx);
        let (selected, hovered) = (hsla_of(look.selection(look.chrome)), hsla_of(look.hover(look.chrome)));
        let index = self.owner_of(self.selected.0);
        let Some(account) = self.accounts.get(index) else { return div() };
        let open = self.switcher.is_some();
        let card = div()
            .id("account-card")
            .rounded(px(8.))
            .cursor_pointer()
            .when(open, |card| card.bg(selected))
            .when(!open, |card| card.hover(|card| card.bg(hovered)))
            .when(!open, |card| {
                let address = SharedString::from(self.main_address(index));
                card.tooltip(move |window, cx| Tooltip::new(address.clone()).build(window, cx))
            })
            .on_click(cx.listener(|this, _, window, cx| {
                // The same click closed it already.
                if this.switcher_shut.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(300)) {
                    return;
                }
                this.toggle_switcher(window, cx)
            }));
        // The list opens beside the card.
        let chevron =
            Icon::new(if open { IconName::ChevronLeft } else { IconName::ChevronRight }).small().text_color(muted);
        let card = match wide {
            true => card
                .flex_1()
                .min_w_0()
                .mx_1()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .child(Self::account_tile(account, px(32.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_semibold().text_color(ink).truncate().child(account.name.clone()))
                        .child(div().text_xs().text_color(muted).truncate().child(self.main_address(index))),
                ),
            false => card
                .w(px(60.))
                .flex()
                .flex_col()
                .items_center()
                .gap_0p5()
                .py_1p5()
                .child(Self::account_tile(account, px(30.)))
                .child(div().max_w(px(54.)).text_size(px(10.)).text_color(ink).truncate().child(account.name.clone())),
        };
        let mail = cx.weak_entity();
        let card = card.child(chevron).context_menu(move |menu, _, cx| match mail.upgrade() {
            Some(this) => this.read(cx).account_menu(index, menu, mail.clone()),
            None => menu,
        });
        div().relative().w_full().flex().justify_center().px_1().child(card).children(self.switcher_list(cx))
    }

    // Beside the card, over the panes: the accounts with their unread mail, arrows and Enter to pick.
    fn switcher_list(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let highlighted = self.switcher?;
        let theme = cx.theme();
        let (muted, accent, hover) = (theme.muted_foreground, theme.primary, theme.list_hover);
        let rows = self.rail_accounts().into_iter().enumerate().map(|(at, index)| {
            let account = &self.accounts[index];
            let unread = self.unread_of(index);
            let on = index == self.owner_of(self.selected.0);
            h_flex()
                .id(("switch-account", at))
                .h(px(44.))
                .px_2()
                .gap_3()
                .rounded(px(6.))
                .cursor_pointer()
                .when(at == highlighted, |row| row.bg(accent.opacity(0.15)))
                .when(at != highlighted, |row| row.hover(|row| row.bg(hover)))
                .child(Self::account_tile(account, px(22.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(account.name.clone()))
                        .child(div().text_xs().text_color(muted).truncate().child(self.main_address(index))),
                )
                .when(unread > 0, |row| {
                    row.child(div().px_1p5().rounded_full().bg(muted.opacity(0.2)).text_xs().child(compact(unread)))
                })
                .child(
                    div().w(px(16.)).when(on, |slot| slot.child(Icon::new(IconName::Check).small().text_color(accent))),
                )
                .when(at < 9, |row| {
                    let keys = format!("{}{}", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" }, at + 1);
                    row.child(div().w(px(44.)).text_xs().text_color(muted).text_right().child(keys))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.pick_account(at, window, cx)))
        });
        let manage = Button::new("switcher-manage")
            .ghost()
            .xsmall()
            .icon(IconName::Settings)
            .tooltip(sm_core::t!("rail.menu.accounts"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_switcher(window, cx);
                this.manage_accounts(window, cx)
            }));
        let add = Button::new("switcher-add")
            .ghost()
            .small()
            .icon(IconName::Plus)
            .label(sm_core::t!("rail.add_account"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_switcher(window, cx);
                this.edit_account(None, window, cx)
            }));
        let list = v_flex()
            .id("account-switcher")
            .track_focus(&self.switcher_focus)
            .key_context("AccountSwitcher")
            .on_action(cx.listener(|this, _: &SwitcherUp, _, cx| this.step_switcher(-1, cx)))
            .on_action(cx.listener(|this, _: &SwitcherDown, _, cx| this.step_switcher(1, cx)))
            .on_action(cx.listener(|this, _: &SwitcherPick, window, cx| {
                let at = this.switcher.unwrap_or_default();
                this.pick_account(at, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SwitcherClose, window, cx| this.close_switcher(window, cx)))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.switcher_shut.set(Some(std::time::Instant::now()));
                this.close_switcher(window, cx)
            }))
            .absolute()
            .top_0()
            .left_full()
            .ml_1()
            .w(px(340.))
            .p_1()
            .gap_0p5()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .occlude()
            .child(
                h_flex()
                    .px_2()
                    .pt_1()
                    .pb_1p5()
                    .child(div().flex_1().text_base().font_semibold().child(t!("rail.accounts")))
                    .child(manage),
            )
            .children(rows)
            .child(div().h_px().my_1().bg(theme.border))
            .child(
                h_flex().justify_between().child(add).child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("rail.switcher_keys", key = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" })),
                ),
            );
        Some(deferred(list).with_priority(2))
    }

    // How much the rail covers the desktop at its width; none when solid or nothing can show through.
    pub(crate) fn rail_tint(settings: &Settings) -> Option<f32> {
        desktop_look::theme::backdrop_tint(Self::rail_backdrop(settings).opacity)
    }

    fn rail_backdrop(settings: &Settings) -> sm_engine::Backdrop {
        match settings.rail_wide {
            true => settings.rail_backdrop,
            false => settings.narrow_rail_backdrop,
        }
    }

    // A see-through window loses subpixel text, so only while the rail lets the desktop show.
    pub(crate) fn set_backdrop(settings: &Settings, window: &mut Window, cx: &mut App) {
        let see_through = Self::rail_tint(settings).is_some();
        let blur = Self::rail_backdrop(settings).blur && desktop_look::theme::blurs();
        window.set_background_appearance(match (see_through, blur) {
            (false, _) => WindowBackgroundAppearance::Opaque,
            (true, false) => WindowBackgroundAppearance::Transparent,
            (true, true) => WindowBackgroundAppearance::Blurred,
        });
        window.set_see_through(see_through, cx);
    }

    // The open account's modules, Outlook's app bar: icons with short names, or a wide column with the names beside.
    pub(crate) fn module_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (ink, muted, accent, shade, border) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.title_bar, theme.border);
        let look = Surfaces::get(cx);
        let (selected, hovered) = (hsla_of(look.selection(look.chrome)), hsla_of(look.hover(look.chrome)));
        let wide = self.settings.rail_wide;
        // The owner's modules; Mail counts its shared mailboxes' unread too.
        let account = self.owner_of(self.selected.0);
        let unread = self.family(account).into_iter().map(|member| self.unread_of(member)).sum();
        let badge = move |count: u32| {
            div()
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
                .child(compact(count))
        };
        let mut rail = v_flex()
            .w(px(if wide { 200. } else { 72. }))
            .flex_none()
            .h_full()
            .py_2()
            .gap_0p5()
            .items_center()
            .bg(shade.opacity(Self::rail_tint(&self.settings).unwrap_or(1.)))
            .border_r_1()
            .border_color(border)
            .relative()
            .child(self.account_card(wide, cx))
            .child(div().w_full().px_3().py_1p5().child(div().h_px().bg(border)))
            .child(self.rail_glide.mark(Some(self.view as usize), cx, move |slot, window| {
                let top = slot.origin.y + px(8.);
                window.paint_quad(fill(
                    Bounds::new(point(slot.origin.x, top), size(px(3.), slot.size.height - px(16.))),
                    accent,
                ));
            }));
        for (view, icon, _) in VIEWS.into_iter().filter(|(view, ..)| self.offers(account, *view)) {
            let on = view == self.view;
            let count = if view == View::Mail { unread } else { 0 };
            let title = crate::view_title(view);
            let item = div()
                .id(("module", view as usize))
                .relative()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if on { accent } else { muted })
                .when(on, |item| item.bg(selected))
                .when(!on, |item| item.hover(|item| item.text_color(ink).bg(hovered)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // A shared mailbox may hold only mail: the owner's module then.
                    if !this.offers(this.selected.0, view) {
                        this.switch(this.owner_of(this.selected.0), cx);
                    }
                    this.show(view, cx)
                }));
            let item = match wide {
                true => item
                    .flex_1()
                    .mx_2()
                    .h(px(36.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(icon).size(px(18.)))
                    .child(div().flex_1().text_sm().font_medium().truncate().child(title))
                    .when(count > 0, |item| item.child(badge(count))),
                false => item
                    .w(px(60.))
                    .py_1p5()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .items_center()
                    .child(Icon::new(icon).size(px(20.)))
                    .child(div().text_size(px(10.)).font_medium().max_w_full().truncate().child(title.clone()))
                    .when(count > 0, |item| item.child(badge(count).absolute().top(px(2.)).left(px(34.))))
                    .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx)),
            };
            rail = rail.child(
                h_flex().relative().w_full().justify_center().child(self.rail_glide.slot(view as usize)).child(item),
            );
        }
        let focus = self.focus.clone();
        let settings = Button::new("rail-settings").ghost().icon(IconName::Settings);
        let settings = match wide {
            true => settings.label(sm_core::t!("rail.settings")),
            false => settings.tooltip(sm_core::t!("rail.settings")),
        };
        let settings = settings.dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
            menu.action_context(focus.clone())
                .menu(sm_core::t!("rail.menu.accounts"), Box::new(ManageAccounts))
                .menu(sm_core::t!("rail.menu.add_account"), Box::new(AddAccount))
                .separator()
                .menu(sm_core::t!("rail.menu.rules"), Box::new(EditRules))
                .menu(sm_core::t!("rail.menu.settings"), Box::new(OpenSettings))
                .separator()
                .menu(sm_core::t!("rail.menu.shortcuts"), Box::new(ShowShortcuts))
                .menu(sm_core::t!("rail.menu.about"), Box::new(AboutApp))
        });
        let fold = Button::new("rail-wide")
            .ghost()
            .small()
            .icon(if wide { IconName::ChevronLeft } else { IconName::ChevronRight })
            .tooltip(if wide { sm_core::t!("rail.narrow") } else { sm_core::t!("rail.wide") })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_settings(window, cx, |settings| settings.rail_wide = !wide)
            }));
        let foot = match wide {
            true => h_flex().w_full().px_2().justify_between().child(settings).child(fold),
            false => v_flex().items_center().gap_1().child(settings).child(fold),
        };
        rail.child(div().flex_1()).child(foot)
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
