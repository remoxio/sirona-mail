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
    // What stands for each item in the toolbar's ⋯ once it no longer fits; None stays on the bar.
    spills: Vec<Option<Spill>>,
    // Pushed to the toolbar's far end.
    apart: bool,
}

pub fn group(caption: String, items: impl IntoIterator<Item = AnyElement>) -> Group {
    tools(caption, items.into_iter().map(|item| (item, None)))
}

pub fn tools(caption: String, tools: impl IntoIterator<Item = Tool>) -> Group {
    let (items, spills) = tools.into_iter().unzip();
    Group { caption, items, spills, apart: false }
}

pub type Tool = (AnyElement, Option<Spill>);
pub type Widths = Rc<RefCell<HashMap<(usize, usize, usize, usize), Pixels>>>;
pub type Fill = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;
type Run = Rc<dyn Fn(&mut MailWindow, &mut Window, &mut Context<MailWindow>)>;

#[derive(Clone)]
pub enum Does {
    Run(Run),
    Menu(Fill),
}

// A toolbar button's line in the overflow menu.
#[derive(Clone)]
pub struct Spill {
    label: String,
    icon: Icon,
    enabled: bool,
    checked: bool,
    does: Does,
}

impl Spill {
    pub fn run(
        label: String,
        icon: impl Into<Icon>,
        enabled: bool,
        run: impl Fn(&mut MailWindow, &mut Window, &mut Context<MailWindow>) + 'static,
    ) -> Spill {
        Spill { label, icon: icon.into(), enabled, checked: false, does: Does::Run(Rc::new(run)) }
    }

    pub fn checked(self, checked: bool) -> Spill {
        Spill { checked, ..self }
    }
}

// A dropdown button and its menu, which the overflow menu shows as a submenu.
pub fn dropdown(
    look: Look,
    id: &'static str,
    icon: impl Into<Icon> + Clone,
    label: String,
    enabled: bool,
    fill: Fill,
) -> Tool {
    let menu = fill.clone();
    let button = look.button(Button::new(id), icon.clone(), label.clone()).disabled(!enabled);
    let spill = Spill { label, icon: icon.into(), enabled, checked: false, does: Does::Menu(fill) };
    (button.dropdown_menu(move |m, window, cx| menu(m, window, cx)).into_any_element(), Some(spill))
}

// The ribbon's groups on a card, as Outlook's, captioned under large buttons; `measure` learns the row's width.
// At the smallest look, what still does not fit goes on to another row.
pub fn card(groups: Vec<Group>, look: usize, measure: impl IntoElement, cx: &App) -> Div {
    let wrap = look == LOOKS.len() - 1;
    let row = row(groups, look == 0, measure, cx);
    let row = match wrap {
        true => row.flex_wrap().min_w_0(),
        false => row.flex_none(),
    };
    frame(div().flex().flex_1().min_w_0().overflow_hidden().child(row), cx)
}

pub fn row(groups: Vec<Group>, large: bool, measure: impl IntoElement, cx: &App) -> Div {
    let (border, muted) = (cx.theme().border, cx.theme().muted_foreground);
    let mut row = h_flex().relative().gap_1().items_stretch().child(measure);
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
    row
}

// The ribbon's card under its tabs.
pub fn frame(content: impl IntoElement, cx: &App) -> Div {
    let (border, fill) = (cx.theme().border, cx.theme().title_bar);
    let card = h_flex()
        .px_2()
        .py_0p5()
        .gap_1()
        .items_stretch()
        .rounded(cx.theme().radius * 2.)
        .border_1()
        .border_color(border)
        .bg(hsla_of(Surfaces::get(cx).panel))
        .child(content);
    div().px_2().pt_0p5().pb_1p5().bg(fill).border_b_1().border_color(border).child(card)
}

// Learns a width while drawing; the next frame lays out with it.
fn probe(cell: impl Fn(Pixels) -> bool + 'static) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if cell(bounds.size.width) {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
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
                // Labels while every button has room for one, as KDE's toolbars.
                let looks: &[Look] = match self.toolbar_style() {
                    ToolbarStyle::Icons => &[Look::Bar { icons: true, labels: false }],
                    ToolbarStyle::Text => &[Look::Bar { icons: false, labels: true }],
                    _ => &[Look::Bar { icons: true, labels: true }, Look::Bar { icons: true, labels: false }],
                };
                let bar = bar
                    .id("toolbar")
                    .min_h(px(44.))
                    .py(px(3.))
                    .context_menu(move |menu, window, cx| {
                        let menu = Self::toolbar_menu(menu, mail.clone(), window, cx).separator();
                        Self::layout_menu(menu, mail.clone(), window, cx)
                    })
                    .child(pane);
                let area = self.overflowing(looks, 0, true, false, |this, look, cx| this.home(look, cx), cx);
                bar.child(area).child(search).into_any_element()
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
                let build = move |this: &Self, look: Look, cx: &mut Context<Self>| match open
                    .checked_sub(1)
                    .and_then(|at| RIBBON.get(at))
                {
                    Some(_) if mail_view(open) && this.view == View::Calendar => this.calendar_view_tab(look, cx),
                    Some(_) if mail_view(open) && this.view == View::People => this.people_view_tab(look, cx),
                    Some(_) if mail_view(open) => this.mail_view_tab(look, cx),
                    Some((_, groups)) => groups
                        .iter()
                        .map(|(caption, list)| {
                            tools(sm_core::l10n::tr(caption), list.iter().map(|c| this.command_tool(*c, look, cx)))
                        })
                        .collect(),
                    None => this.home(look, cx),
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
                            this.ribbon_scroll = px(0.);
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
                let row = match self.settings.command_bar {
                    // As OWA's: small buttons with labels while they fit, then icons, and the rest in ⋯ under captions.
                    CommandBar::Simplified => {
                        let looks = [Look::Simple, Look::Bar { icons: true, labels: false }];
                        frame(self.overflowing(&looks, open, false, true, build, cx), cx)
                    }
                    // As OWA's: large buttons always, and scroll buttons at the ends of what does not fit.
                    _ => self.scrolled(build(self, Look::Large, cx), open, cx),
                };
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

    // The toolbar leaves replying and rules to the mail and the menu bar; a ribbon has them all.
    fn mail_home(&self, look: Look, cx: &mut Context<Self>) -> Vec<Group> {
        let t = |key: &str| sm_core::l10n::tr(key);
        let full = self.settings.command_bar != CommandBar::Toolbar;
        let junk = self.targets().and_then(|(folder, _)| self.role_of(&folder)) == Some(FolderRole::Junk);
        let (shown, body, picked) = (self.shown().is_some(), self.shown_body(), self.targets().is_some());
        let new = look
            .main(Button::new("new-mail"), IconName::SquarePen, t("toolbar.new_mail"))
            .tooltip_with_action(t("toolbar.new_mail"), &NewMail, None)
            .on_click(cx.listener(|this, _, window, cx| this.compose(None, window, cx)));
        let mut act = |id: &'static str, icon: Icon, label: String, act: Act| -> Tool {
            let button = self.act_button(look.button(Button::new(id), icon.clone(), label.clone()), act.clone(), cx);
            (
                button.into_any_element(),
                Some(Spill::run(label, icon, picked, move |this, window, cx| this.act(act.clone(), window, cx))),
            )
        };
        let report = match junk {
            true => (IconName::ShieldCheck, t("toolbar.not_junk")),
            false => (IconName::ShieldAlert, t("toolbar.report_junk")),
        };
        let mut delete = vec![
            act("delete", IconName::Trash.into(), t("toolbar.delete"), Act::Delete),
            act("archive", IconName::Archive.into(), t("toolbar.archive"), Act::Archive),
            act("report", report.0.into(), report.1, Act::Junk),
        ];
        let tool = |id: &'static str,
                    icon: IconName,
                    label: String,
                    enabled: bool,
                    run: fn(&mut MailWindow, &mut Window, &mut Context<MailWindow>)|
         -> Tool {
            let button = look
                .button(Button::new(id), icon, label.clone())
                .disabled(!enabled)
                .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)));
            (button.into_any_element(), Some(Spill::run(label, icon, enabled, run)))
        };
        delete.push(tool("block", IconName::Ban, t("toolbar.block"), shown, |this, window, cx| {
            if let Some((folder, message)) = this.shown() {
                this.block_sender(&folder, &message, window, cx)
            }
        }));
        let print = tool("print", IconName::Printer, t("toolbar.print"), body, |this, window, cx| {
            if let Some((folder, message)) = this.shown() {
                this.print_message(&folder, &message, window, cx)
            }
        });
        let meeting = tool("meeting", IconName::CalendarPlus, t("toolbar.meeting"), body, |this, window, cx| {
            this.reply_with_meeting(window, cx)
        });
        let mut read =
            tool("read", IconName::MailOpen, t("toolbar.read_unread"), shown, |this, _, cx| this.toggle_read(cx));
        read.1 = read.1.map(|spill| spill.checked(false));
        let flagged = self.all_flagged();
        let flag = look
            .button(Button::new("flag"), IconName::Flag, t("toolbar.flag"))
            .selected(flagged)
            .disabled(!picked)
            .on_click(cx.listener(|this, _, _, cx| this.flag(cx)));
        let flag = (
            flag.into_any_element(),
            Some(Spill::run(t("toolbar.flag"), IconName::Flag, picked, |this, _, cx| this.flag(cx)).checked(flagged)),
        );
        let mut sort = vec![self.move_tool(look, cx), self.snooze_tool(look, cx)];
        if full {
            sort.push(self.command_tool(Command::Rules, look, cx));
        }
        if self.labels() {
            sort.push(self.label_tool(look, cx));
        }
        let mut tags = vec![read, flag];
        if !self.labels() {
            tags.push(self.categorize_tool(look, cx));
        }
        let mut groups = vec![
            group(t("ribbon.new"), [new.into_any_element()]),
            tools(t("ribbon.delete"), delete),
            tools(t("ribbon.move"), sort),
        ];
        if full {
            let respond = [
                ("reply", IconName::Reply, "toolbar.reply", Respond::Reply),
                ("reply-all", IconName::ReplyAll, "toolbar.reply_all", Respond::ReplyAll),
                ("forward", IconName::Forward, "toolbar.forward_mail", Respond::Forward),
            ]
            .map(|(id, icon, key, respond)| {
                let button = self.respond_button(look.button(Button::new(id), icon, t(key)), respond, cx);
                let spill = Spill::run(t(key), icon, body, move |this, window, cx| this.respond(respond, window, cx));
                (button.into_any_element(), Some(spill))
            });
            groups.push(tools(t("ribbon.respond"), respond.into_iter().chain([meeting])));
        }
        groups.push(tools(t("ribbon.tags"), tags));
        groups.push(tools(t("ribbon.print"), [print]));
        if self.settings.ai.ready() {
            let ai = [Command::Summarize, Command::Translate].map(|command| self.command_tool(command, look, cx));
            groups.push(tools(t("ribbon.ai"), ai));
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
            let spill = Spill::run(t("toolbar.light_mail"), IconName::Sun, true, move |this, window, cx| {
                this.change_settings(window, cx, |settings| settings.light_mail = !light)
            });
            groups.push(tools(t("ribbon.reading"), [(button.into_any_element(), Some(spill.checked(light)))]));
        }
        groups
    }

    // As OWA's: labels go one by one from the right, then buttons from the right into a ⋯ menu at the end.
    // `looks` is the labelled look and the plain one, or one look alone.
    pub(crate) fn overflowing(
        &self,
        looks: &[Look],
        tab: usize,
        lead: bool,
        captions: bool,
        build: impl Fn(&Self, Look, &mut Context<Self>) -> Vec<Group>,
        cx: &mut Context<Self>,
    ) -> Div {
        const GAP: Pixels = px(4.);
        const DIVIDER: Pixels = px(13.);
        let (widths, room) = (self.bar_widths.clone(), self.bar_room.get());
        let (view, plain) = (self.view as usize, looks.len() - 1);
        let groups = build(self, looks[plain], cx);
        let labelled = (plain > 0).then(|| build(self, looks[0], cx));
        let count: usize = groups.iter().map(|group| group.items.len()).sum();
        // A button as last drawn; a plain one not drawn yet is about an icon's width.
        let width_of = |level: usize, at: usize| {
            let known = widths.borrow().get(&(view, tab, level, at)).copied();
            known.or((level == plain && plain > 0).then_some(px(28.)))
        };
        let level_of = |at: usize, labels: usize| if at < labels { 0 } else { plain };
        // The row with the first `labels` buttons labelled; None while one of them was never drawn.
        let total = |labels: usize| -> Option<Pixels> {
            let (mut sum, mut at) = (px(0.), 0);
            for (index, group) in groups.iter().enumerate() {
                sum += if index > 0 || lead { DIVIDER + GAP } else { px(0.) };
                for _ in &group.items {
                    sum += width_of(level_of(at, labels), at)? + GAP;
                    at += 1;
                }
            }
            Some(sum)
        };
        let fits = |labels: usize| room.zip(total(labels)).is_none_or(|(room, total)| total <= room);
        let most = if plain > 0 { count } else { 0 };
        let labels = (0..=most).rev().find(|labels| fits(*labels));
        let more = widths.borrow().get(&(view, tab, usize::MAX, 0)).copied().unwrap_or(px(28.)) + DIVIDER + GAP * 2.;
        let hidden_from = room.filter(|_| labels.is_none()).and_then(|room| {
            let (mut sum, mut at) = (px(0.), 0);
            for (index, group) in groups.iter().enumerate() {
                sum += if index > 0 || lead { DIVIDER + GAP } else { px(0.) };
                for spill in &group.spills {
                    sum += width_of(plain, at).unwrap_or_default() + GAP;
                    if spill.is_some() && sum + more > room {
                        return Some(at);
                    }
                    at += 1;
                }
            }
            None
        });
        let labels = labels.unwrap_or(0);
        let mut labelled = labelled.into_iter().flatten().flat_map(|group| group.items);
        let measure = move |key| {
            let widths = widths.clone();
            probe(move |width| widths.borrow_mut().insert(key, width) != Some(width))
        };
        let border = cx.theme().border;
        let divider = || div().w_px().h(px(20.)).mx_1p5().bg(border.opacity(0.6));
        let cell = self.bar_room.clone();
        let mut area = h_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_1()
            .relative()
            .child(probe(move |width| cell.replace(Some(width)) != Some(width)));
        let (mut spilled, mut at, mut first) = (Vec::new(), 0, true);
        for (index, group) in groups.into_iter().enumerate() {
            let mut items = Vec::new();
            for (item, spill) in group.items.into_iter().zip(group.spills) {
                let with_label = labelled.next().filter(|_| at < labels);
                let level = level_of(at, labels);
                match spill.filter(|_| hidden_from.is_some_and(|from| at >= from)) {
                    Some(spill) => spilled.push((index, group.caption.clone(), spill)),
                    None => {
                        let item = with_label.unwrap_or(item);
                        items.push(div().relative().child(item).child(measure((view, tab, level, at))))
                    }
                }
                at += 1;
            }
            if items.is_empty() {
                continue;
            }
            area = match (group.apart, first && !lead) {
                (true, _) => area.child(div().flex_1()),
                (false, true) => area,
                (false, false) => area.child(divider()),
            };
            first = false;
            area = area.children(items);
        }
        if spilled.is_empty() {
            return area;
        }
        let look = match looks[plain] {
            look @ Look::Bar { icons: false, .. } => look,
            _ => Look::Bar { icons: true, labels: false },
        };
        let more = self.overflow_button(look, spilled, captions, cx);
        area.child(divider()).child(div().relative().child(more).child(measure((view, tab, usize::MAX, 0))))
    }

    fn overflow_button(
        &self,
        look: Look,
        spilled: Vec<(usize, String, Spill)>,
        captions: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mail = cx.weak_entity();
        look.button(Button::new("more"), IconName::Ellipsis, sm_core::t!("common.more")).dropdown_menu(
            move |mut menu, window, cx| {
                let mut last = None;
                for (index, caption, spill) in &spilled {
                    if last != Some(*index) {
                        if last.is_some() {
                            menu = menu.separator();
                        }
                        if captions {
                            menu = menu.label(caption.clone());
                        }
                        last = Some(*index);
                    }
                    menu = match (&spill.does, spill.enabled) {
                        (Does::Menu(fill), true) => {
                            let fill = fill.clone();
                            menu.submenu_with_icon(
                                Some(spill.icon.clone()),
                                spill.label.clone(),
                                window,
                                cx,
                                move |m, window, cx| fill(m, window, cx),
                            )
                        }
                        (does, enabled) => {
                            let (mail, does) = (mail.clone(), does.clone());
                            let item = PopupMenuItem::new(spill.label.clone())
                                .icon(spill.icon.clone())
                                .checked(spill.checked)
                                .disabled(!enabled);
                            menu.item(item.on_click(move |_, window, cx| {
                                if let Does::Run(run) = &does {
                                    let _ = mail.update(cx, |this, cx| run(this, window, cx));
                                }
                            }))
                        }
                    };
                }
                menu
            },
        )
    }

    // The classic ribbon past its room: large buttons still, scrolled by buttons at its ends, as OWA's.
    fn scrolled(&self, groups: Vec<Group>, tab: usize, cx: &mut Context<Self>) -> Div {
        let (widths, cell) = (self.bar_widths.clone(), self.bar_room.clone());
        let key = (self.view as usize, tab, usize::MAX - 1, 0);
        let width = widths.borrow().get(&key).copied();
        let room = self.bar_room.get();
        // Past the end by an arrow's width, so the last button clears the left one's room.
        let over = room.zip(width).map_or(px(0.), |(room, width)| match width > room {
            true => width - room + px(28.),
            false => px(0.),
        });
        let scroll = self.ribbon_scroll.min(over);
        let row = row(groups, true, probe(move |width| widths.borrow_mut().insert(key, width) != Some(width)), cx)
            .flex_none()
            .ml(-scroll);
        let step = room.unwrap_or(px(400.)) * 0.6;
        let panel = hsla_of(Surfaces::get(cx).panel);
        let end = |id: &'static str, icon: IconName| {
            Button::new(id).ghost().xsmall().icon(icon).h_full().bg(panel).absolute().top_0().bottom_0()
        };
        let area = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(probe(move |width| cell.replace(Some(width)) != Some(width)))
            .child(row)
            .when(scroll > px(0.), |area| {
                area.child(end("ribbon-left", IconName::ChevronLeft).left_0().on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.ribbon_scroll = (scroll - step).max(px(0.));
                        cx.notify();
                    },
                )))
            })
            .when(scroll < over, |area| {
                area.child(end("ribbon-right", IconName::ChevronRight).right_0().on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.ribbon_scroll = (scroll + step).min(over);
                        cx.notify();
                    },
                )))
            });
        frame(area, cx)
    }

    fn command_tool(&self, command: Command, look: Look, cx: &mut Context<Self>) -> Tool {
        let spill =
            Spill::run(commands::label(command), menus::icon(command), self.can(command), move |this, window, cx| {
                this.run(command, window, cx)
            });
        (self.command_button(command, look, cx), Some(spill.checked(self.checked(command))))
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
    fn categorize_tool(&self, look: Look, cx: &mut Context<Self>) -> Tool {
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
        let enabled = targets.is_some();
        let fill: Fill = Rc::new(move |menu, _, _| {
            names.iter().fold(menu, |menu, name| {
                let (mail, name, targets) = (mail.clone(), name.clone(), targets.clone());
                let item = PopupMenuItem::new(name.clone()).checked(on.contains(&name));
                menu.item(item.on_click(move |_, _, cx| {
                    let Some((folder, ids)) = targets.clone() else { return };
                    let _ = mail.update(cx, |this, cx| this.categorize(folder, ids, name.clone(), cx));
                }))
            })
        });
        dropdown(look, "categorize", IconName::Tag, sm_core::t!("toolbar.categorize"), enabled, fill)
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
