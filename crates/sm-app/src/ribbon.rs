// The command bar: the toolbar, or a ribbon in its place, from one set of buttons per module.
use gpui_kit::component::tab::{Tab, TabBar};
use sm_core::commands::{self, Command, RIBBON};
use sm_engine::CommandBar;

use crate::*;

// How a command bar's button is drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Bar { icons: bool, labels: bool },
    // The classic ribbon's: the icon over the label.
    Large,
    // The simplified ribbon's: icon and label in one row.
    Simple,
}

impl Look {
    pub fn button(self, button: Button, icon: impl Into<Icon>, label: String) -> Button {
        let button = button.ghost().tooltip(label.clone());
        match self {
            Look::Bar { icons, labels } => button
                .tool_button()
                .small()
                .when(icons, |button| button.icon(icon.into()))
                .when(labels, |button| button.label(label)),
            Look::Large => button.stacked(px(24.)).icon(icon.into()).label(label).h(px(56.)).min_w(px(48.)).px_1p5(),
            Look::Simple => button.tool_button().small().icon(icon.into()).label(label),
        }
    }

    // A module's New button: the toolbar's stands out.
    fn main(self, button: Button, icon: impl Into<Icon>, label: String) -> Button {
        match self {
            Look::Bar { .. } => button.primary().tool_button().small().icon(icon.into()).label(label),
            _ => self.button(button, icon, label),
        }
    }
}

pub const BARS: [(CommandBar, &str); 3] = [
    (CommandBar::Toolbar, "settings.command_bar.toolbar"),
    (CommandBar::Ribbon, "settings.command_bar.ribbon"),
    (CommandBar::Simplified, "settings.command_bar.simplified"),
];

const LOOKS: [Look; 3] = [Look::Large, Look::Simple, Look::Bar { icons: true, labels: false }];

pub struct Group {
    caption: String,
    items: Vec<AnyElement>,
    // Pushed to the toolbar's far end.
    apart: bool,
}

fn group(caption: String, items: impl IntoIterator<Item = AnyElement>) -> Group {
    Group { caption, items: items.into_iter().collect(), apart: false }
}

impl MailWindow {
    pub(crate) fn command_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let search = Input::new(&self.search[self.view as usize])
            .prefix(Icon::new(IconName::Search).small())
            .when_some(Kbd::global_binding_for_action(&FocusSearch, window), Input::suffix);
        let search = div().w(px(400.)).min_w(px(160.)).child(search);
        let (border, fill) = (cx.theme().border, cx.theme().title_bar);
        let mail = cx.weak_entity();
        let bar = h_flex().px_2().gap_1().bg(fill).border_b_1().border_color(border);
        let divider = || div().w_px().h(px(20.)).mx_1().bg(border);
        // The side pane's button, first in every command bar.
        let pane = Button::new("folder-pane")
            .ghost()
            .tool_button()
            .small()
            .icon(IconName::Menu)
            .tooltip(sm_core::t!("toolbar.side_pane"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.folder_pane = !this.folder_pane;
                cx.notify();
            }));
        match self.settings.command_bar {
            CommandBar::Toolbar => {
                let style = self.toolbar_style();
                let labels = match style {
                    ToolbarStyle::Icons => false,
                    ToolbarStyle::IconsAndText | ToolbarStyle::TextUnder => self.roomy(style, window, cx),
                    ToolbarStyle::Text => true,
                };
                let look = Look::Bar { icons: style != ToolbarStyle::Text, labels };
                let mut bar = bar
                    .id("toolbar")
                    .min_h(px(44.))
                    .py(px(3.))
                    .context_menu(move |menu, window, cx| {
                        let menu = Self::toolbar_menu(menu, mail.clone(), window, cx).separator();
                        Self::layout_menu(menu, mail.clone(), window, cx)
                    })
                    .child(pane);
                for group in self.home(look, cx) {
                    bar = match group.apart {
                        true => bar.child(div().flex_1()),
                        false => bar.child(divider()),
                    };
                    bar = bar.children(group.items);
                }
                bar.child(div().flex_1()).child(search).into_any_element()
            }
            CommandBar::Ribbon | CommandBar::Simplified => {
                // Home, then the tabs with something to run here: Folder only in Mail.
                let shown: Vec<usize> = std::iter::once(0)
                    .chain((1..=RIBBON.len()).filter(|at| {
                        RIBBON[at - 1].1.iter().flat_map(|(_, list)| list.iter()).any(|command| self.can(*command))
                    }))
                    .collect();
                let open = if shown.contains(&self.ribbon_tab) { self.ribbon_tab } else { 0 };
                // Narrowed as the window is, as Outlook's: large buttons, small ones, icons alone.
                let first = if self.settings.command_bar == CommandBar::Ribbon { 0 } else { 1 };
                let fits = |level: usize| {
                    let width = self.ribbon_widths.get(&(self.view as usize, open, level));
                    level == LOOKS.len() - 1 || self.ribbon_room.zip(width).is_none_or(|(room, width)| *width <= room)
                };
                let level = (first..LOOKS.len()).find(|level| fits(*level)).unwrap_or(first);
                let (look, large) = (LOOKS[level], level == 0);
                let groups = match open.checked_sub(1).and_then(|at| RIBBON.get(at)) {
                    Some((_, groups)) => groups
                        .iter()
                        .map(|(caption, list)| {
                            group(sm_core::l10n::tr(caption), list.iter().map(|c| self.command_button(*c, look, cx)))
                        })
                        .collect(),
                    None => self.home(look, cx),
                };
                let names = shown.iter().map(|at| match at {
                    0 => sm_core::t!("ribbon.home"),
                    at => sm_core::l10n::tr(RIBBON[at - 1].0),
                });
                let tabs = TabBar::new("ribbon-tabs")
                    .underline()
                    .small()
                    .selected_index(shown.iter().position(|at| *at == open).unwrap_or(0))
                    .children(names.map(|name| Tab::new().label(name)))
                    .on_click(cx.listener(move |this, at: &usize, _, cx| {
                        this.ribbon_tab = shown[*at];
                        this.ribbon_peek = this.settings.ribbon_collapsed;
                        cx.notify();
                    }));
                let collapsed = self.settings.ribbon_collapsed;
                let head = h_flex()
                    .px_2()
                    .pt_0p5()
                    .gap_2()
                    .bg(fill)
                    .child(pane)
                    .child(tabs)
                    .child(div().flex_1())
                    .child(search);
                let head = head.when(collapsed, |head| head.pb_1().border_b_1().border_color(border));
                let mail_of_row = mail.clone();
                let ribbon = v_flex()
                    .id("ribbon")
                    .when(self.ribbon_peek, |ribbon| {
                        ribbon.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.ribbon_peek = false;
                            cx.notify();
                        }))
                    })
                    .context_menu(move |menu, window, cx| Self::layout_menu(menu, mail.clone(), window, cx))
                    .child(head);
                if collapsed && !self.ribbon_peek {
                    return ribbon.into_any_element();
                }
                let muted = cx.theme().muted_foreground;
                let key = (self.view as usize, open, level);
                let measure = canvas(
                    move |bounds, window, cx| {
                        let room = window.viewport_size().width - bounds.left() - px(56.);
                        let changed = mail_of_row.update(cx, |this, _| {
                            let known = this.ribbon_widths.insert(key, bounds.size.width) == Some(bounds.size.width);
                            !known || this.ribbon_room.replace(room) != Some(room)
                        });
                        // A notify while drawing is dropped; the next frame draws the right look.
                        if changed.unwrap_or(false) {
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full();
                let mut row = h_flex().relative().flex_none().gap_1().items_stretch().child(measure);
                for (at, group) in groups.into_iter().enumerate() {
                    if at > 0 {
                        row = row.child(div().w_px().my_1().mx_1().bg(border));
                    }
                    row = match large {
                        true => row.child(
                            v_flex()
                                .items_center()
                                .child(h_flex().gap_0p5().items_start().children(group.items))
                                .child(div().text_xs().text_color(muted).child(group.caption)),
                        ),
                        false => row.child(h_flex().gap_0p5().children(group.items)),
                    };
                }
                // Collapses the ribbon, or keeps the peeked one shown.
                let (icon, tip) = match self.ribbon_peek {
                    true => (IconName::Pin, sm_core::t!("ribbon.pin")),
                    false => (IconName::ChevronUp, commands::label(Command::CollapseRibbon)),
                };
                let fold = Button::new("ribbon-fold")
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .tooltip_with_action(tip, &menus::Run(Command::CollapseRibbon), None)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Command::CollapseRibbon, window, cx)));
                // A card on the bar, as Outlook's.
                let card = h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .items_stretch()
                    .rounded(cx.theme().radius * 2.)
                    .border_1()
                    .border_color(border)
                    .bg(cx.theme().background)
                    .child(div().flex().flex_1().min_w_0().overflow_hidden().child(row))
                    .child(div().flex().items_end().child(fold));
                let row = div().px_2().pt_0p5().pb_1p5().bg(fill).border_b_1().border_color(border).child(card);
                match self.ribbon_peek {
                    // Over the window's content, as a menu.
                    true => {
                        let row = row.absolute().top_full().left_0().right_0().occlude().shadow_md();
                        ribbon.relative().child(deferred(row)).into_any_element()
                    }
                    false => ribbon.child(row).into_any_element(),
                }
            }
        }
    }

    // The ribbon's right-click menu, and the end of the toolbar's: which command bar, collapsed or not.
    pub(crate) fn layout_menu(
        menu: PopupMenu,
        mail: WeakEntity<Self>,
        _: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let settings = mail.upgrade().map(|this| this.read(cx).settings.clone()).unwrap_or_default();
        let mut menu = BARS.into_iter().fold(menu, |menu, (bar, label)| {
            let mail = mail.clone();
            let item = PopupMenuItem::new(sm_core::l10n::tr(label)).checked(settings.command_bar == bar).on_click(
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.change_settings(window, cx, |s| s.command_bar = bar));
                },
            );
            menu.item(item)
        });
        if settings.command_bar != CommandBar::Toolbar {
            let item = PopupMenuItem::new(commands::label(Command::CollapseRibbon))
                .checked(settings.ribbon_collapsed)
                .on_click(move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.run(Command::CollapseRibbon, window, cx));
                });
            menu = menu.separator().item(item);
        }
        menu
    }

    fn command_button(&self, command: Command, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new(("command", command as usize));
        // Menus mark a dialog with "…", buttons don't.
        let label = commands::label(command).trim_end_matches('…').to_string();
        look.button(button, menus::icon(command), label)
            .selected(self.checked(command))
            .disabled(!self.can(command))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx)))
            .into_any_element()
    }

    // The open module's own buttons.
    fn home(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        match self.view {
            View::Notes => vec![group(
                t("ribbon.new"),
                [look
                    .main(Button::new("new-note"), IconName::Plus, t("toolbar.new_note"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_note(window, cx)))
                    .into_any_element()],
            )],
            View::Tasks => {
                let input = self.new_task.clone();
                vec![group(
                    t("ribbon.new"),
                    [look
                        .main(Button::new("new-task"), IconName::Plus, t("toolbar.new_task"))
                        .on_click(move |_, window, cx| input.update(cx, |input, cx| input.focus(window, cx)))
                        .into_any_element()],
                )]
            }
            View::Calendar => {
                let week = self.week;
                let step = |id: &'static str, icon: IconName, tip: String, target: NaiveDate| {
                    look.button(Button::new(id), icon, tip)
                        .on_click(cx.listener(move |this, _, _, cx| this.move_week(target, cx)))
                        .into_any_element()
                };
                let today = chrono::Local::now().date_naive();
                let go = [
                    step("today", IconName::CalendarCheck, t("toolbar.today"), today),
                    step("previous-week", IconName::ChevronLeft, t("toolbar.back"), self.span.step(week, false)),
                    step("next-week", IconName::ChevronRight, t("toolbar.forward"), self.span.step(week, true)),
                    div().ml_2().text_sm().font_semibold().self_center().child(self.week_label()).into_any_element(),
                ];
                let spans = sm_core::dates::Span::ALL.into_iter().map(|span| {
                    look.button(Button::new(span.name()), IconName::Calendar, span.title())
                        .selected(self.span == span)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_span(span, cx)))
                        .into_any_element()
                });
                let tasks = look
                    .button(Button::new("tasks"), IconName::ListTodo, t("toolbar.tasks"))
                    .selected(self.tasks_shown)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_tasks(cx)))
                    .into_any_element();
                let new = look
                    .main(Button::new("new-event"), IconName::CalendarPlus, t("toolbar.new_event"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_event(window, cx)));
                vec![
                    group(t("ribbon.new"), [new.into_any_element()]),
                    group(t("ribbon.go_to"), go),
                    Group { apart: true, ..group(t("ribbon.arrange"), spans) },
                    group(t("ribbon.show"), [tasks]),
                ]
            }
            View::People => {
                let account = self.selected.0;
                let new = look.main(Button::new("new-contact"), IconName::UserPlus, t("toolbar.new_contact")).on_click(
                    cx.listener(move |this, _, window, cx| {
                        let book = this.book.clone().unwrap_or_default();
                        this.edit_contact(account, None, Contact { book, ..Contact::default() }, window, cx)
                    }),
                );
                let group_button = self.writes_groups(account).then(|| {
                    look.button(Button::new("new-group"), IconName::Users, t("toolbar.new_group"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let book = this.book.clone().unwrap_or_default();
                            this.new_group(account, book, window, cx)
                        }))
                        .into_any_element()
                });
                let import = look
                    .button(Button::new("import-contacts"), IconName::FolderOpen, t("toolbar.import_contacts"))
                    .tooltip(t("toolbar.import_contacts.tip"))
                    .on_click(cx.listener(|this, _, window, cx| this.contacts_file(false, window, cx)));
                let export = look
                    .button(Button::new("export-contacts"), IconName::Download, t("toolbar.export_contacts"))
                    .tooltip(t("toolbar.export_contacts.tip"))
                    .on_click(cx.listener(|this, _, window, cx| this.contacts_file(true, window, cx)));
                vec![
                    group(t("ribbon.new"), std::iter::once(new.into_any_element()).chain(group_button)),
                    group(t("ribbon.share"), [import.into_any_element(), export.into_any_element()]),
                ]
            }
            View::Mail => self.mail_home(look, cx),
        }
    }

    fn mail_home(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let junk = self.targets().and_then(|(folder, _)| self.role_of(&folder)) == Some(FolderRole::Junk);
        let new = look
            .main(Button::new("new-mail"), IconName::SquarePen, t("toolbar.new_mail"))
            .tooltip_with_action(t("toolbar.new_mail"), &NewMail, None)
            .on_click(cx.listener(|this, _, window, cx| this.compose(None, window, cx)));
        let report = match junk {
            true => look.button(Button::new("report"), IconName::ShieldCheck, t("toolbar.not_junk")),
            false => look.button(Button::new("report"), IconName::ShieldAlert, t("toolbar.report_junk")),
        };
        let delete = [
            self.act_button(look.button(Button::new("delete"), IconName::Trash, t("toolbar.delete")), Act::Delete, cx)
                .into_any_element(),
            self.act_button(
                look.button(Button::new("archive"), IconName::Archive, t("toolbar.archive")),
                Act::Archive,
                cx,
            )
            .into_any_element(),
            self.act_button(report, Act::Junk, cx).into_any_element(),
        ];
        let mut sort =
            vec![self.move_button(look, cx).into_any_element(), self.snooze_button(look, cx).into_any_element()];
        if self.labels() {
            sort.push(self.label_button(look, cx).into_any_element());
        }
        let mut respond = |id: &'static str, icon: IconName, key: &str, respond: Respond| {
            self.respond_button(look.button(Button::new(id), icon, t(key)), respond, cx).into_any_element()
        };
        let respond = [
            respond("reply", IconName::Reply, "toolbar.reply", Respond::Reply),
            respond("reply-all", IconName::ReplyAll, "toolbar.reply_all", Respond::ReplyAll),
            respond("forward", IconName::Forward, "toolbar.forward_mail", Respond::Forward),
        ];
        let tags = [
            look.button(Button::new("read"), IconName::MailOpen, t("toolbar.read_unread"))
                .disabled(self.shown().is_none())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_read(cx)))
                .into_any_element(),
            look.button(Button::new("flag"), IconName::Flag, t("toolbar.flag"))
                .selected(self.all_flagged())
                .disabled(self.targets().is_none())
                .on_click(cx.listener(|this, _, _, cx| this.flag(cx)))
                .into_any_element(),
        ];
        let mut groups = vec![
            group(t("ribbon.new"), [new.into_any_element()]),
            group(t("ribbon.delete"), delete),
            group(t("ribbon.move"), sort),
            group(t("ribbon.respond"), respond),
            group(t("ribbon.tags"), tags),
        ];
        if self.settings.ai.ready() {
            let ai = [Command::Summarize, Command::Translate].map(|command| self.command_button(command, look, cx));
            groups.push(group(t("ribbon.ai"), ai));
        }
        if cx.theme().is_dark() {
            let light = self.settings.light_mail;
            let tip = if light { t("toolbar.light_mail.off") } else { t("toolbar.light_mail.on") };
            let button = look
                .button(Button::new("light-mail"), IconName::Sun, t("toolbar.light_mail"))
                .selected(light)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_settings(window, cx, |settings| settings.light_mail = !light)
                }));
            groups.push(group(t("ribbon.reading"), [button.into_any_element()]));
        }
        groups
    }
}
