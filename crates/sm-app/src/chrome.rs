// Around the panes: the account rail, the view tabs and the toolbar.
use crate::*;

impl MailWindow {
    pub(crate) fn act_button(&self, button: Button, act: Act, cx: &mut Context<Self>) -> Button {
        let disabled = self.targets().is_none();
        button.disabled(disabled).on_click(cx.listener(move |this, _, window, cx| this.act(act.clone(), window, cx)))
    }

    pub(crate) fn move_button(&self, roomy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let account = self.selected.0;
        let here = self.targets().map(|(folder, _)| folder);
        let rows: Vec<(String, String, usize)> =
            folder_tree::rows(account, &self.accounts[account].folders, &HashSet::new())
                .into_iter()
                .filter(|row| Some(&row.folder.id) != here.as_ref())
                .map(|row| (row.folder.id.clone(), row.folder.name.clone(), row.depth))
                .collect();
        let mail = cx.weak_entity();
        Button::new("move")
            .ghost()
            .tool_button()
            .small()
            .when(self.toolbar_style() != ToolbarStyle::Text, |button| {
                button.icon(Icon::default().path("icons/folder-input.svg"))
            })
            .when(roomy, |button| button.label(sm_core::t!("toolbar.move")))
            .tooltip(sm_core::t!("toolbar.move"))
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
    pub(crate) fn label_button(&self, roomy: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
        Button::new("label")
            .ghost()
            .tool_button()
            .small()
            .when(self.toolbar_style() != ToolbarStyle::Text, |button| {
                button.icon(Icon::default().path("icons/tag.svg"))
            })
            .when(roomy, |button| button.label(sm_core::t!("toolbar.label")))
            .tooltip(sm_core::t!("toolbar.label"))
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

    pub(crate) fn account_button(&self, index: usize, account: &Account, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let unread = folder_tree::inbox_unread(account);
        let mut tip = format!("{}\n{}", account.name, account.address);
        if unread > 0 {
            tip += &format!("\n{}", sm_core::t!("rail.account.unread", count = unread));
        }
        let tip = SharedString::from(tip);
        h_flex().relative().w_full().h(px(44.)).justify_center().child(self.rail_glide.slot(index)).child(
            div()
                .id(("account", index))
                .relative()
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                // A picture on a light tile: a red icon on a red one would vanish.
                .bg(if account_icon::picture(&account.icon).is_some() { white() } else { rgb(account.color).into() })
                .text_color(white())
                .cursor_pointer()
                .child(account_icon::draw(
                    &account.icon,
                    px(if account_icon::picture(&account.icon).is_some() { 26. } else { 16. }),
                ))
                .when(unread > 0, |button| {
                    button.child(
                        div()
                            .absolute()
                            .right(px(-6.))
                            .bottom(px(-4.))
                            .h(px(18.))
                            .min_w(px(18.))
                            .px_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_2()
                            .border_color(theme.title_bar)
                            .bg(theme.foreground)
                            .text_color(theme.background)
                            .text_size(px(10.))
                            .font_semibold()
                            .child(compact(unread)),
                    )
                })
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.switch(index, cx)))
                .context_menu({
                    let mail = cx.weak_entity();
                    move |menu, _, cx| match mail.upgrade() {
                        Some(this) => this.read(cx).account_menu(index, menu, mail.clone()),
                        None => menu,
                    }
                }),
        )
    }

    pub(crate) fn app_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rail = v_flex()
            .w(px(52.))
            .h_full()
            .py_1()
            .gap_1()
            .items_center()
            .bg(cx.theme().title_bar)
            .border_r_1()
            .border_color(cx.theme().border);
        let picked = (!self.unified && self.on_rail(self.selected.0)).then_some(self.selected.0);
        let ink = cx.theme().foreground;
        rail = rail.relative().child(self.rail_glide.mark(picked, cx, move |slot, window| {
            let top = slot.origin.y + px(8.);
            window.paint_quad(fill(
                Bounds::new(point(slot.origin.x, top), size(px(3.), slot.size.height - px(16.))),
                ink,
            ));
        }));
        if (0..self.accounts.len()).filter(|at| self.offers(*at, View::Mail)).count() > 1 {
            rail = rail.child(
                Button::new("all-inboxes")
                    .ghost()
                    .icon(IconName::Inbox)
                    .selected(self.unified)
                    .tooltip(sm_core::t!("rail.all_inboxes"))
                    .on_click(cx.listener(|this, _, _, cx| this.show_unified(cx))),
            );
        }
        for (index, account) in self.accounts.iter().enumerate().filter(|(index, _)| self.on_rail(*index)) {
            rail = rail.child(self.account_button(index, account, cx));
        }
        let focus = self.focus.clone();
        rail.child(div().flex_1())
            .child(
                Button::new("add-account")
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip(sm_core::t!("rail.add_account"))
                    .on_click(cx.listener(|this, _, window, cx| this.edit_account(None, window, cx))),
            )
            .child(Button::new("rail-settings").ghost().icon(IconName::Settings).dropdown_menu_with_anchor(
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
            ))
    }

    // Only the views the open account has, as the desktop's own view switcher looks.
    pub(crate) fn view_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use desktop_look::theme::ControlStyle;
        let views: Vec<_> = VIEWS
            .into_iter()
            .filter(|(view, ..)| self.offers(self.selected.0, *view))
            .map(|(view, icon, _)| (view, icon, SharedString::from(crate::view_title(view))))
            .collect();
        let theme = cx.theme();
        let (accent, shade, text) = (theme.primary, theme.title_bar, theme.foreground);
        let style = desktop_look::theme::control_style().filter(|_| gpui_look::mac_tabs(cx).is_none());
        let bar = h_flex().py_1p5().px_2().bg(shade).border_b_1().border_color(theme.border);
        let selected = views.iter().position(|(view, ..)| *view == self.view).unwrap_or_default();
        let shown: Vec<View> = views.iter().map(|(view, ..)| *view).collect();
        let kit_tabs = |bar: TabBar| {
            bar.selected_index(selected)
                .on_click(cx.listener(move |this, index: &usize, _, cx| this.show(shown[*index], cx)))
                .children(views.iter().map(|(_, icon, title)| {
                    Tab::new()
                        .aria_label(title.clone())
                        .child(h_flex().px_1().gap_1p5().child(Icon::new(*icon).small()).child(title.clone()))
                }))
        };
        if style.is_none() {
            // macOS and the rest: a compact segmented control.
            return bar.justify_center().child(kit_tabs(TabBar::new("views").segmented()));
        }
        // Breeze, Fluent and libadwaita switch views with a flat strip and an accent line under the open one.
        let muted = theme.muted_foreground;
        let (badge_fill, badge_text) = (theme.primary, theme.primary_foreground);
        let account = self.selected.0;
        let unread: u32 = self.accounts[account]
            .folders
            .iter()
            .filter(|folder| folder.role == Some(FolderRole::Inbox))
            .map(|folder| folder.unread)
            .sum();
        let now = chrono::Local::now();
        let midnight = (now.date_naive() + chrono::Days::new(1))
            .and_hms_opt(0, 0, 0)
            .and_then(|t| t.and_local_timezone(chrono::Local).earliest());
        let (now, midnight) = (now.timestamp(), midnight.map_or(i64::MAX, |t| t.timestamp()));
        let today = self
            .events
            .iter()
            .filter(|((at, ..), _)| *at == account)
            .flat_map(|(_, events)| events)
            .any(|event| !event.all_day && event.end > now && event.start < midnight);
        let items = views.into_iter().map(|(view, icon, title)| {
            let on = view == self.view;
            let badge = match view {
                View::Mail if unread > 0 => Some(
                    div()
                        .px(px(6.))
                        .rounded_full()
                        .bg(badge_fill)
                        .text_color(badge_text)
                        .text_xs()
                        .font_semibold()
                        .child(if unread > 999 { "999+".to_string() } else { unread.to_string() })
                        .into_any_element(),
                ),
                View::Calendar if today => Some(div().size(px(6.)).rounded_full().bg(badge_fill).into_any_element()),
                _ => None,
            };
            let label = h_flex().gap_2().child(Icon::new(icon).size(px(16.))).child(div().child(title)).children(badge);
            div()
                .id(("view", view as usize))
                .relative()
                .h(px(38.))
                .px_3()
                .flex()
                .items_center()
                .font_medium()
                .text_color(if on { text } else { muted })
                .cursor_pointer()
                .child(self.tab_glide.slot(view as usize))
                .when(!on, |item| item.hover(|item| item.text_color(text).bg(text.opacity(0.04))))
                .rounded_t(px(6.))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.show(view, cx)))
        });
        // The line slides from the last view's label to the new one's.
        let mark = self.tab_glide.mark(Some(self.view as usize), cx, move |tab, window| {
            let width = (tab.size.width - px(24.)).max(px(16.));
            let line = Bounds::new(point(tab.center().x - width / 2., tab.bottom() - px(3.)), size(width, px(3.)));
            window.paint_quad(fill(line, accent).corner_radii(px(1.5)));
        });
        let bar = bar.py_0();
        let bar = if style == Some(ControlStyle::Fluent) { bar.justify_start() } else { bar.justify_center() };
        bar.relative().gap_1().child(mark).children(items)
    }

    // Labels with the mail buttons when the window has room for them in this language.
    fn roomy(&self, style: ToolbarStyle, window: &Window, cx: &App) -> bool {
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

    // What Qt's tool buttons are drawn for.
    pub(crate) fn toolbar_layout(settings: &Settings) -> gpui_look::ToolbarLayout {
        let icon = settings.toolbar_icons.filter(|_| Self::kde());
        gpui_look::ToolbarLayout { icon, under: Self::style_of(settings) == ToolbarStyle::TextUnder }
    }

    fn toolbar_menu(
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

    pub(crate) fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = self.toolbar_style();
        let roomy = match style {
            ToolbarStyle::Icons => false,
            ToolbarStyle::IconsAndText | ToolbarStyle::TextUnder => self.roomy(style, window, cx),
            ToolbarStyle::Text => true,
        };
        let icons = style != ToolbarStyle::Text;
        let action = move |id: &'static str, icon: IconName, label: String| {
            let button = Button::new(id).ghost().tool_button().small().when(icons, |button| button.icon(icon));
            let button = button.tooltip(label.clone());
            if roomy { button.label(label) } else { button }
        };
        let (border, fill) = (cx.theme().border, cx.theme().title_bar);
        let divider = || div().w_px().h(px(20.)).mx_1().bg(border);
        let junk = self.targets().and_then(|(folder, _)| self.role_of(&folder)) == Some(FolderRole::Junk);
        let mail = cx.weak_entity();
        let bar =
            h_flex().id("toolbar").min_h(px(44.)).py(px(3.)).px_2().gap_1().bg(fill).border_b_1().border_color(border);
        let bar = bar.context_menu(move |menu, window, cx| Self::toolbar_menu(menu, mail.clone(), window, cx));
        let bar = bar.child(
            Button::new("folder-pane")
                .ghost()
                .tool_button()
                .small()
                .icon(IconName::Menu)
                .tooltip(sm_core::t!("toolbar.side_pane"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.folder_pane = !this.folder_pane;
                    cx.notify();
                })),
        );
        let week = self.week;
        let step = |id: &'static str, icon: IconName, tip: String, target: NaiveDate| {
            Button::new(id)
                .ghost()
                .tool_button()
                .small()
                .icon(icon)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.move_week(target, cx)))
        };
        let bar = match self.view {
            View::Calendar => bar
                .child(
                    Button::new("new-event")
                        .primary()
                        .tool_button()
                        .small()
                        .icon(IconName::CalendarPlus)
                        .label(sm_core::t!("toolbar.new_event"))
                        .on_click(cx.listener(|this, _, window, cx| this.new_event(window, cx))),
                )
                .child(divider())
                .child(
                    Button::new("today")
                        .small()
                        .label(sm_core::t!("toolbar.today"))
                        .on_click(cx.listener(|this, _, _, cx| this.move_week(chrono::Local::now().date_naive(), cx))),
                )
                .child(step(
                    "previous-week",
                    IconName::ChevronLeft,
                    sm_core::t!("toolbar.back"),
                    self.span.step(week, false),
                ))
                .child(step(
                    "next-week",
                    IconName::ChevronRight,
                    sm_core::t!("toolbar.forward"),
                    self.span.step(week, true),
                ))
                .child(div().ml_2().text_sm().font_semibold().child(self.week_label()))
                .child(div().flex_1())
                .children(sm_core::dates::Span::ALL.into_iter().map(|span| {
                    Button::new(span.name())
                        .ghost()
                        .tool_button()
                        .small()
                        .label(span.title())
                        .selected(self.span == span)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_span(span, cx)))
                }))
                .child(divider())
                .child(
                    Button::new("tasks")
                        .ghost()
                        .tool_button()
                        .small()
                        .icon(IconName::ListTodo)
                        .label(sm_core::t!("toolbar.tasks"))
                        .selected(self.tasks_shown)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_tasks(cx))),
                ),
            View::People => {
                let account = self.selected.0;
                bar.child(
                    Button::new("new-contact")
                        .primary()
                        .tool_button()
                        .small()
                        .icon(IconName::UserPlus)
                        .label(sm_core::t!("toolbar.new_contact"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let book = this.book.clone().unwrap_or_default();
                            this.edit_contact(account, None, Contact { book, ..Contact::default() }, window, cx)
                        })),
                )
                .when(self.writes_groups(account), |bar| {
                    bar.child(
                        Button::new("new-group")
                            .ghost()
                            .tool_button()
                            .small()
                            .icon(IconName::Users)
                            .label(sm_core::t!("toolbar.new_group"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let book = this.book.clone().unwrap_or_default();
                                this.new_group(account, book, window, cx)
                            })),
                    )
                })
                .child(divider())
                .child(
                    Button::new("import-contacts")
                        .ghost()
                        .tool_button()
                        .small()
                        .icon(IconName::FolderOpen)
                        .label(sm_core::t!("toolbar.import_contacts"))
                        .tooltip(sm_core::t!("toolbar.import_contacts.tip"))
                        .on_click(cx.listener(|this, _, window, cx| this.contacts_file(false, window, cx))),
                )
                .child(
                    Button::new("export-contacts")
                        .ghost()
                        .tool_button()
                        .small()
                        .icon(IconName::Download)
                        .label(sm_core::t!("toolbar.export_contacts"))
                        .tooltip(sm_core::t!("toolbar.export_contacts.tip"))
                        .on_click(cx.listener(|this, _, window, cx| this.contacts_file(true, window, cx))),
                )
            }
            View::Mail => bar
                .child(
                    Button::new("new-mail")
                        .primary()
                        .tool_button()
                        .small()
                        .icon(IconName::SquarePen)
                        .label(sm_core::t!("toolbar.new_mail"))
                        .tooltip_with_action(sm_core::t!("toolbar.new_mail"), &NewMail, None)
                        .on_click(cx.listener(|this, _, window, cx| this.compose(None, window, cx))),
                )
                .child(divider())
                .child(self.act_button(
                    action("delete", IconName::Trash, sm_core::t!("toolbar.delete")),
                    Act::Delete,
                    cx,
                ))
                .child(self.act_button(
                    action("archive", IconName::Archive, sm_core::t!("toolbar.archive")),
                    Act::Archive,
                    cx,
                ))
                .child(self.move_button(roomy, cx))
                .child(self.snooze_button(roomy, cx))
                .when(self.labels(), |bar| bar.child(self.label_button(roomy, cx)))
                .child(self.act_button(
                    match junk {
                        true => action("report", IconName::ShieldCheck, sm_core::t!("toolbar.not_junk")),
                        false => action("report", IconName::ShieldAlert, sm_core::t!("toolbar.report_junk")),
                    },
                    Act::Junk,
                    cx,
                ))
                .child(divider())
                .child(self.respond_button(
                    action("reply", IconName::Reply, sm_core::t!("toolbar.reply")),
                    Respond::Reply,
                    cx,
                ))
                .child(self.respond_button(
                    action("reply-all", IconName::ReplyAll, sm_core::t!("toolbar.reply_all")),
                    Respond::ReplyAll,
                    cx,
                ))
                .child(self.respond_button(
                    action("forward", IconName::Forward, sm_core::t!("toolbar.forward_mail")),
                    Respond::Forward,
                    cx,
                ))
                .child(divider())
                .child(
                    action("read", IconName::MailOpen, sm_core::t!("toolbar.read_unread"))
                        .disabled(self.shown().is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_read(cx))),
                )
                .child(
                    action("flag", IconName::Flag, sm_core::t!("toolbar.flag"))
                        .selected(self.all_flagged())
                        .disabled(self.targets().is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.flag(cx))),
                )
                .when(cx.theme().is_dark(), |bar| {
                    let light = self.settings.light_mail;
                    bar.child(divider()).child(
                        action("light-mail", IconName::Sun, sm_core::t!("toolbar.light_mail"))
                            .selected(light)
                            .tooltip(if light {
                                sm_core::t!("toolbar.light_mail.off")
                            } else {
                                sm_core::t!("toolbar.light_mail.on")
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.change_settings(window, cx, |settings| settings.light_mail = !light)
                            })),
                    )
                }),
        };
        let search = Input::new(&self.search[self.view as usize])
            .small()
            .prefix(Icon::new(IconName::Search).small())
            .when_some(Kbd::global_binding_for_action(&FocusSearch, window), Input::suffix);
        bar.child(div().flex_1()).child(div().w(px(280.)).min_w(px(140.)).child(search))
    }
}
