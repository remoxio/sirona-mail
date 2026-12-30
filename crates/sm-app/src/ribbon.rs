// The command bar: the toolbar, or a ribbon in its place, from one set of buttons per module.
use gpui_kit::component::tab::{Tab, TabBar};
use sm_core::commands::{self, Command, RIBBON};
use sm_engine::{CommandBar, Density, ReadingPane};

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
            Look::Large => {
                button.stacked(px(20.)).xsmall().icon(icon.into()).label(label).h(px(58.)).min_w(px(44.)).px_1p5()
            }
            Look::Simple => button.tool_button().small().icon(icon.into()).label(label),
        }
    }

    // A module's New button: the toolbar's stands out.
    pub fn main(self, button: Button, icon: impl Into<Icon>, label: String) -> Button {
        match self {
            Look::Bar { .. } => button.primary().tool_button().small().icon(icon.into()).label(label),
            _ => self.button(button, icon, label),
        }
    }
}

pub const PANES: [(ReadingPane, &str, &str); 4] = [
    (ReadingPane::Right, "ribbon.reading_pane.right", "icons/panel-right.svg"),
    (ReadingPane::Bottom, "ribbon.reading_pane.bottom", "icons/panel-bottom.svg"),
    (ReadingPane::Off, "ribbon.reading_pane.off", "icons/maximize.svg"),
    (ReadingPane::Popout, "ribbon.reading_pane.popout", "icons/app-window.svg"),
];

const DENSITIES: [(Density, &str); 3] = [
    (Density::Roomy, "ribbon.density.roomy"),
    (Density::Normal, "ribbon.density.cozy"),
    (Density::Compact, "ribbon.density.compact"),
];

pub const BARS: [(CommandBar, &str); 3] = [
    (CommandBar::Toolbar, "settings.command_bar.toolbar"),
    (CommandBar::Ribbon, "settings.command_bar.ribbon"),
    (CommandBar::Simplified, "settings.command_bar.simplified"),
];

pub const LOOKS: [Look; 3] = [Look::Large, Look::Simple, Look::Bar { icons: true, labels: false }];

pub struct Group {
    caption: String,
    items: Vec<AnyElement>,
    // Pushed to the toolbar's far end.
    apart: bool,
}

pub fn group(caption: String, items: impl IntoIterator<Item = AnyElement>) -> Group {
    Group { caption, items: items.into_iter().collect(), apart: false }
}

// The ribbon's groups on a card, as Outlook's, captioned under large buttons; `measure` learns the row's width.
// At the smallest look, what still does not fit goes on to another row.
pub fn card(groups: Vec<Group>, look: usize, measure: impl IntoElement, cx: &App) -> Div {
    let (large, wrap) = (look == 0, look == LOOKS.len() - 1);
    let (border, fill, muted) = (cx.theme().border, cx.theme().title_bar, cx.theme().muted_foreground);
    let mut row = h_flex().relative().gap_1().items_stretch().child(measure);
    row = match wrap {
        true => row.flex_wrap().min_w_0(),
        false => row.flex_none(),
    };
    for (at, group) in groups.into_iter().enumerate() {
        if at > 0 {
            row = row.child(div().w_px().my_1().mx_1().bg(border.opacity(0.6)));
        }
        row = match large {
            true => row.child(
                v_flex()
                    .items_center()
                    .justify_between()
                    .child(h_flex().gap_0p5().items_start().children(group.items))
                    .child(div().text_size(px(11.)).text_color(muted).child(group.caption)),
            ),
            false => row.child(h_flex().gap_0p5().children(group.items)),
        };
    }
    let card = h_flex()
        .px_2()
        .py_0p5()
        .gap_1()
        .items_stretch()
        .rounded(cx.theme().radius * 2.)
        .border_1()
        .border_color(border)
        .bg(hsla_of(Surfaces::get(cx).panel))
        .child(div().flex().flex_1().min_w_0().overflow_hidden().child(row));
    div().px_2().pt_0p5().pb_1p5().bg(fill).border_b_1().border_color(border).child(card)
}

impl MailWindow {
    pub(crate) fn command_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let search = Input::new(&self.search[self.view as usize])
            .prefix(Icon::new(IconName::Search).small())
            .when_some(Kbd::global_binding_for_action(&FocusSearch, window), Input::suffix);
        let search = div().w(px(400.)).min_w(px(160.)).child(search);
        let (border, fill) = (cx.theme().border, cx.theme().title_bar);
        let mail = cx.weak_entity();
        let panel = hsla_of(Surfaces::get(cx).panel);
        let bar = h_flex().px_2().gap_1().bg(panel).border_b_1().border_color(border);
        let divider = || div().w_px().h(px(20.)).mx_1().bg(border.opacity(0.6));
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
                let own_view = matches!(self.view, View::Mail | View::Calendar | View::People);
                let mail_view = |at: usize| own_view && RIBBON[at - 1].0 == "menu.view";
                let shown: Vec<usize> = std::iter::once(0)
                    .chain((1..=RIBBON.len()).filter(|at| {
                        mail_view(*at)
                            || RIBBON[at - 1].1.iter().flat_map(|(_, list)| list.iter()).any(|c| self.can(*c))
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
                let look = LOOKS[level];
                let groups = match open.checked_sub(1).and_then(|at| RIBBON.get(at)) {
                    Some(_) if mail_view(open) && self.view == View::Calendar => self.calendar_view_tab(look, cx),
                    Some(_) if mail_view(open) && self.view == View::People => self.people_view_tab(look, cx),
                    Some(_) if mail_view(open) => self.mail_view_tab(look, cx),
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
                    .children(names.zip(shown.iter().copied()).map(|(name, at)| {
                        // As Office's: a click shows or hides a collapsed ribbon over the window, a double click pins or collapses it.
                        Tab::new().label(name).on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() > 1 {
                                return this.run(Command::CollapseRibbon, window, cx);
                            }
                            let again = this.ribbon_peek && this.ribbon_tab == at;
                            this.ribbon_tab = at;
                            this.ribbon_peek = this.settings.ribbon_collapsed && !again;
                            cx.notify();
                        }))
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
                let row = card(groups, level, measure, cx);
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
                let spans = self.span_buttons(look, cx);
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
                    group(t("ribbon.actions"), self.contact_actions(look, cx)),
                    group(t("ribbon.share"), [import.into_any_element(), export.into_any_element()]),
                ]
            }
            View::Mail => self.mail_home(look, cx),
        }
    }

    // The toolbar keeps the everyday buttons, the rest in its ⋯ menu; a ribbon has room for them all.
    fn mail_home(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let full = self.settings.command_bar != CommandBar::Toolbar;
        let junk = self.targets().and_then(|(folder, _)| self.role_of(&folder)) == Some(FolderRole::Junk);
        let new = look
            .main(Button::new("new-mail"), IconName::SquarePen, t("toolbar.new_mail"))
            .tooltip_with_action(t("toolbar.new_mail"), &NewMail, None)
            .on_click(cx.listener(|this, _, window, cx| this.compose(None, window, cx)));
        let report = match junk {
            true => look.button(Button::new("report"), IconName::ShieldCheck, t("toolbar.not_junk")),
            false => look.button(Button::new("report"), IconName::ShieldAlert, t("toolbar.report_junk")),
        };
        let mut delete = vec![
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
        let block = look
            .button(Button::new("block"), IconName::Ban, t("toolbar.block"))
            .tooltip(t("mail.menu.block_sender"))
            .disabled(self.shown().is_none())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some((folder, message)) = this.shown() {
                    this.block_sender(&folder, &message, window, cx)
                }
            }))
            .into_any_element();
        let mut sort =
            vec![self.move_button(look, cx).into_any_element(), self.snooze_button(look, cx).into_any_element()];
        if full {
            delete.push(block);
            sort.push(self.command_button(Command::Rules, look, cx));
        }
        if self.labels() {
            sort.push(self.label_button(look, cx).into_any_element());
        }
        let mut respond = |id: &'static str, icon: IconName, key: &str, respond: Respond| {
            self.respond_button(look.button(Button::new(id), icon, t(key)), respond, cx).into_any_element()
        };
        let mut respond = vec![
            respond("reply", IconName::Reply, "toolbar.reply", Respond::Reply),
            respond("reply-all", IconName::ReplyAll, "toolbar.reply_all", Respond::ReplyAll),
            respond("forward", IconName::Forward, "toolbar.forward_mail", Respond::Forward),
        ];
        if full {
            respond.push(
                look.button(Button::new("meeting"), IconName::CalendarPlus, t("toolbar.meeting"))
                    .tooltip(t("toolbar.meeting.tip"))
                    .disabled(!self.shown_body())
                    .on_click(cx.listener(|this, _, window, cx| this.reply_with_meeting(window, cx)))
                    .into_any_element(),
            );
        }
        let mut tags = vec![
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
        if !self.labels() {
            tags.push(self.categorize_button(look, cx));
        }
        let print = look
            .button(Button::new("print"), IconName::Printer, t("toolbar.print"))
            .disabled(!self.shown_body())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some((folder, message)) = this.shown() {
                    this.print_message(&folder, &message, window, cx)
                }
            }));
        let mut groups = vec![
            group(t("ribbon.new"), [new.into_any_element()]),
            group(t("ribbon.delete"), delete),
            group(t("ribbon.move"), sort),
            group(t("ribbon.tags"), tags),
        ];
        // The toolbar leaves replying to the reader's own buttons.
        if full {
            groups.insert(3, group(t("ribbon.respond"), respond));
        }
        if !full {
            groups.push(group(t("common.more"), [self.more_button(look, cx)]));
            return groups;
        }
        groups.push(group(t("ribbon.print"), [print.into_any_element()]));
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

    // The toolbar's ⋯: what a ribbon shows beyond its everyday buttons, and the Folder and Tools tabs.
    fn more_button(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let t = |key: &str| sm_core::l10n::tr(key);
        let mail = cx.weak_entity();
        // An icon alone, unless the toolbar shows text alone.
        let look = if look == (Look::Bar { icons: false, labels: true }) {
            look
        } else {
            Look::Bar { icons: true, labels: false }
        };
        look.button(Button::new("more"), IconName::Ellipsis, t("common.more"))
            .dropdown_menu(move |menu, _, cx| {
                let Some(this) = mail.upgrade() else { return menu };
                let this = this.read(cx);
                let (shown, body, ai, dark) =
                    (this.shown().is_some(), this.shown_body(), this.settings.ai.ready(), cx.theme().is_dark());
                let light = this.settings.light_mail;
                let act = |run: fn(&mut MailWindow, &mut Window, &mut Context<MailWindow>)| {
                    let mail = mail.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let _ = mail.update(cx, |this, cx| run(this, window, cx));
                    }
                };
                let item =
                    |label: String, enabled: bool, run: fn(&mut MailWindow, &mut Window, &mut Context<MailWindow>)| {
                        PopupMenuItem::new(label).disabled(!enabled).on_click(act(run))
                    };
                let mut menu = menu
                    .item(item(t("mail.menu.block_sender"), shown, |this, window, cx| {
                        if let Some((folder, message)) = this.shown() {
                            this.block_sender(&folder, &message, window, cx)
                        }
                    }))
                    .item(item(t("toolbar.meeting.reply"), body, |this, window, cx| {
                        this.reply_with_meeting(window, cx)
                    }))
                    .item(item(t("toolbar.print"), body, |this, window, cx| {
                        if let Some((folder, message)) = this.shown() {
                            this.print_message(&folder, &message, window, cx)
                        }
                    }));
                if dark {
                    let label = if light { t("toolbar.light_mail.off") } else { t("toolbar.light_mail.on") };
                    menu = menu.item(PopupMenuItem::new(label).on_click(act(|this, window, cx| {
                        let light = this.settings.light_mail;
                        this.change_settings(window, cx, |settings| settings.light_mail = !light)
                    })));
                }
                let ai: &[Command] = if ai { &[Command::Summarize, Command::Translate] } else { &[] };
                let lists: [&[Command]; 3] = [
                    ai,
                    &[
                        Command::NewFolder,
                        Command::RenameFolder,
                        Command::DeleteFolder,
                        Command::MarkAllRead,
                        Command::EmptyFolder,
                        Command::ImportMail,
                    ],
                    &[Command::SendReceive],
                ];
                for list in lists.into_iter().filter(|list| !list.is_empty()) {
                    menu = menu.separator();
                    for &command in list {
                        let mail = mail.clone();
                        menu = menu.item(
                            PopupMenuItem::new(commands::label(command)).disabled(!this.can(command)).on_click(
                                move |_, window, cx| drop(mail.update(cx, |this, cx| this.run(command, window, cx))),
                            ),
                        );
                    }
                }
                menu
            })
            .into_any_element()
    }

    // Day (a menu of one to seven days), Work week, Week, Month, Year, Agenda.
    fn span_buttons(&self, look: Look, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use sm_core::dates::Span;
        let current = self.span;
        Span::ALL
            .into_iter()
            .map(|span| match span {
                Span::Day => {
                    let label = if matches!(current, Span::Days(_)) { current.title() } else { span.title() };
                    let mail = cx.weak_entity();
                    look.button(Button::new(span.name()), IconName::Calendar, label)
                        .selected(matches!(current, Span::Day | Span::Days(_)))
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            (1..=7u8).fold(menu, |menu, count| {
                                let chosen = if count == 1 { Span::Day } else { Span::Days(count) };
                                let mail = mail.clone();
                                let label = sm_core::t!("calendar.span.day_count", count = count);
                                menu.item(PopupMenuItem::new(label).checked(current == chosen).on_click(
                                    move |_, _, cx| {
                                        let _ = mail.update(cx, |this, cx| this.set_span(chosen, cx));
                                    },
                                ))
                            })
                        })
                        .into_any_element()
                }
                span => look
                    .button(Button::new(span.name()), IconName::Calendar, span.title())
                    .selected(current == span)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_span(span, cx)))
                    .into_any_element(),
            })
            .collect()
    }

    // Calendar's View tab: how much shows, the time scale, week numbers and the settings.
    fn calendar_view_tab(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let scale = self.time_scale();
        let mail = cx.weak_entity();
        let scales = look
            .button(Button::new("time-scale"), IconName::Clock, t("ribbon.time_scale"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                calendar_view::TIME_SCALES.iter().fold(menu, |menu, &minutes| {
                    let mail = mail.clone();
                    let label = sm_core::t!("ribbon.time_scale.minutes", minutes = minutes);
                    menu.item(PopupMenuItem::new(label).checked(minutes == scale).on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |this, cx| {
                            this.change_settings(window, cx, |settings| settings.time_scale = minutes as u32)
                        });
                    }))
                })
            });
        let numbers = self.settings.week_numbers;
        let numbers = look
            .button(
                Button::new("week-numbers"),
                Icon::default().path("icons/list-ordered.svg"),
                t("settings.week_numbers"),
            )
            .selected(numbers)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_settings(window, cx, |settings| settings.week_numbers = !numbers)
            }));
        let settings = look
            .button(Button::new("calendar-settings"), IconName::Settings, t("ribbon.calendar_settings"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings_page = 2;
                this.run(Command::Settings, window, cx)
            }));
        vec![
            group(t("ribbon.arrange"), self.span_buttons(look, cx)),
            group(t("ribbon.show"), [scales.into_any_element(), numbers.into_any_element()]),
            group(t("ribbon.settings"), [settings.into_any_element()]),
        ]
    }

    // Edit, Delete, Email, Share as vCard and Favourite for the contact shown.
    fn contact_actions(&self, look: Look, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let account = self.selected.0;
        let contact = self.shown_contact().cloned();
        let none = contact.is_none();
        let group = contact.as_ref().is_some_and(|contact| !contact.members.is_empty());
        let favourite = contact.as_ref().is_some_and(|c| self.settings.favourite_contacts.contains(&c.id));
        let with = |f: fn(&mut Self, Contact, &mut Window, &mut Context<Self>)| {
            let contact = contact.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                if let Some(contact) = contact.clone() {
                    f(this, contact, window, cx)
                }
            })
        };
        vec![
            look.button(Button::new("contact-edit"), IconName::Pencil, t("contacts.edit"))
                .disabled(none || (group && !self.writes_groups(account)))
                .on_click(with(|this, contact, window, cx| {
                    let account = this.selected.0;
                    this.edit_contact(account, Some(contact.clone()), contact, window, cx)
                }))
                .into_any_element(),
            look.button(Button::new("contact-delete"), IconName::Trash, t("contacts.delete"))
                .disabled(none)
                .on_click(with(|this, contact, window, cx| {
                    let account = this.selected.0;
                    this.ask_delete_contact(account, contact, window, cx)
                }))
                .into_any_element(),
            look.button(Button::new("contact-email"), IconName::Mail, t("toolbar.email_contact"))
                .disabled(contact.as_ref().is_none_or(|c| c.emails.is_empty() && c.members.is_empty()))
                .on_click(with(|this, contact, window, cx| {
                    let to = match contact.members.is_empty() {
                        true => contact
                            .emails
                            .iter()
                            .take(1)
                            .map(|address| sm_core::Mailbox { name: contact.name.clone(), address: address.clone() })
                            .collect(),
                        false => contact.members.clone(),
                    };
                    this.compose(Some(sm_core::respond::Draft { to, ..Default::default() }), window, cx)
                }))
                .into_any_element(),
            look.button(Button::new("contact-share"), IconName::Send, t("toolbar.share_vcard"))
                .disabled(none)
                .on_click(with(|this, contact, window, cx| this.share_contact(&contact, window, cx)))
                .into_any_element(),
            look.button(Button::new("contact-favourite"), IconName::Star, t("toolbar.favourite"))
                .selected(favourite)
                .disabled(none)
                .on_click(with(|this, contact, window, cx| this.toggle_favourite(contact.id, window, cx)))
                .into_any_element(),
        ]
    }

    // People's View tab: how names show, density, and checking for changes.
    fn people_view_tab(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let last = self.settings.last_name_first;
        let mail = cx.weak_entity();
        let names = look
            .button(Button::new("name-order"), IconName::User, t("ribbon.name_order"))
            .dropdown_caret(true)
            .dropdown_menu({
                let mail = mail.clone();
                move |menu, _, _| {
                    [(false, "ribbon.name_order.first"), (true, "ribbon.name_order.last")].into_iter().fold(
                        menu,
                        |menu, (wanted, label)| {
                            let mail = mail.clone();
                            menu.item(PopupMenuItem::new(t(label)).checked(wanted == last).on_click(
                                move |_, window, cx| {
                                    let _ = mail.update(cx, |this, cx| {
                                        this.change_settings(window, cx, |s| s.last_name_first = wanted)
                                    });
                                },
                            ))
                        },
                    )
                }
            });
        vec![
            group(t("ribbon.settings"), [names.into_any_element(), self.density_button(look, cx)]),
            group(t("ribbon.send_receive"), [self.command_button(Command::SendReceive, look, cx)]),
        ]
    }

    fn density_button(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let t = |key: &str| sm_core::l10n::tr(key);
        let (density, mail) = (self.settings.density, cx.weak_entity());
        look.button(Button::new("view-density"), Icon::default().path("icons/rows-3.svg"), t("ribbon.density"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                DENSITIES.iter().fold(menu, |menu, &(chosen, label)| {
                    let mail = mail.clone();
                    menu.item(PopupMenuItem::new(t(label)).checked(chosen == density).on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |this, cx| this.change_settings(window, cx, |s| s.density = chosen));
                    }))
                })
            })
            .into_any_element()
    }

    fn shown_body(&self) -> bool {
        self.shown().is_some_and(|(folder, message)| self.bodies.contains_key(&(self.selected.0, folder, message.id)))
    }

    // Categories to put on the picked mail or take off it.
    fn categorize_button(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let targets = self.targets();
        let names = self.known_categories();
        let on: Vec<String> = match &targets {
            Some((folder, ids)) => names
                .iter()
                .filter(|name| ids.iter().all(|id| self.known(folder, id).is_some_and(|m| m.categories.contains(name))))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let mail = cx.weak_entity();
        look.button(Button::new("categorize"), IconName::Tag, sm_core::t!("toolbar.categorize"))
            .disabled(targets.is_none())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                names.iter().fold(menu, |menu, name| {
                    let (mail, name, targets) = (mail.clone(), name.clone(), targets.clone());
                    let item = PopupMenuItem::new(name.clone()).checked(on.contains(&name));
                    menu.item(item.on_click(move |_, _, cx| {
                        let Some((folder, ids)) = targets.clone() else { return };
                        let _ = mail.update(cx, |this, cx| this.categorize(folder, ids, name.clone(), cx));
                    }))
                })
            })
            .into_any_element()
    }

    // Mail's View tab, as Outlook on the web's.
    fn mail_view_tab(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let svg = |path: &'static str| Icon::default().path(path);
        let settings = look
            .button(Button::new("view-settings"), IconName::Settings, t("ribbon.view_settings"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings_page = 1;
                this.run(Command::Settings, window, cx)
            }));
        let (threads, preview) = (self.settings.conversations, self.settings.preview);
        let conversations = look
            .button(Button::new("view-conversations"), svg("icons/messages-square.svg"), t("ribbon.conversations"))
            .selected(threads)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_settings(window, cx, |settings| settings.conversations = !threads)
            }));
        let preview = look
            .button(Button::new("view-preview"), svg("icons/text-quote.svg"), t("ribbon.message_preview"))
            .selected(preview)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_settings(window, cx, |settings| settings.preview = !preview)
            }));
        let zoom = [Command::ZoomIn, Command::ZoomOut, Command::ZoomReset].map(|c| self.command_button(c, look, cx));
        let mail = cx.weak_entity();
        let ribbon = look
            .button(Button::new("view-ribbon"), svg("icons/panel-top.svg"), t("ribbon.ribbon"))
            .dropdown_caret(true)
            .dropdown_menu({
                let mail = mail.clone();
                move |menu, window, cx| Self::layout_menu(menu, mail.clone(), window, cx)
            });
        let folders = look
            .button(Button::new("view-folders"), IconName::PanelLeft, t("ribbon.folder_pane"))
            .selected(self.folder_pane)
            .on_click(cx.listener(|this, _, _, cx| {
                this.folder_pane = !this.folder_pane;
                cx.notify();
            }));
        let current = self.settings.reading_pane;
        let pane_icon = PANES.iter().find(|(pane, ..)| *pane == current).map_or(PANES[0].2, |(.., icon)| *icon);
        let reading = look
            .button(Button::new("view-reading"), svg(pane_icon), t("ribbon.reading_pane"))
            .dropdown_caret(true)
            .dropdown_menu({
                let mail = mail.clone();
                move |menu, _, _| {
                    PANES.iter().fold(menu, |menu, &(pane, label, _)| {
                        let mail = mail.clone();
                        menu.item(PopupMenuItem::new(t(label)).checked(pane == current).on_click(
                            move |_, window, cx| {
                                let _ = mail.update(cx, |this, cx| {
                                    this.reading_open = false;
                                    this.change_settings(window, cx, |settings| settings.reading_pane = pane)
                                });
                            },
                        ))
                    })
                }
            });
        vec![
            group(t("ribbon.settings"), [settings.into_any_element()]),
            group(t("ribbon.messages"), [conversations.into_any_element(), preview.into_any_element()]),
            group(t("ribbon.zoom"), zoom),
            group(t("ribbon.send_receive"), [self.command_button(Command::SendReceive, look, cx)]),
            group(
                t("ribbon.layout"),
                [
                    ribbon.into_any_element(),
                    folders.into_any_element(),
                    reading.into_any_element(),
                    self.density_button(look, cx),
                ],
            ),
        ]
    }
}
