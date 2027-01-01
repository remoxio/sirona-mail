// The menu bar from sm-core's commands: GPUI Kit's bar in the window, macOS's own at the top of the screen.

use std::rc::Rc;

use gpui_kit::component::menu::{AppMenuBar, MenuBuilder, PopupMenu};
use gpui_kit::*;
use session::View;
use sm_core::commands::{self, Command, MENUS};

use crate::html_view::HtmlHost;
use crate::*;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = sironamail, no_json)]
pub struct Run(pub Command);

actions!(sironamail, [HideApp, HideOtherApps, ShowAllApps, MinimizeWindow, ZoomWindow]);

pub fn init(cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        cx.on_action(|_: &HideApp, cx| cx.hide());
        cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
        cx.on_action(|_: &MinimizeWindow, cx| on_active_window(cx, Window::minimize_window));
        cx.on_action(|_: &ZoomWindow, cx| on_active_window(cx, Window::zoom_window));
        cx.bind_keys([
            KeyBinding::new("cmd-h", HideApp, None),
            KeyBinding::new("alt-cmd-h", HideOtherApps, None),
            KeyBinding::new("cmd-m", MinimizeWindow, None),
        ]);
    }
    let _ = cx;
}

#[cfg(target_os = "macos")]
fn on_active_window(cx: &mut App, act: fn(&Window)) {
    if let Some(handle) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| act(window));
        });
    }
}

// An existing action where there is one, so the menu shows its keys.
pub fn action(command: Command) -> Box<dyn Action> {
    match command {
        Command::NewMail => Box::new(NewMail),
        Command::CloseTab => Box::new(CloseTab),
        Command::Settings => Box::new(OpenSettings),
        Command::Find => Box::new(FocusSearch),
        Command::SelectAll => Box::new(SelectAllMail),
        Command::ShowMail => Box::new(ShowMail),
        Command::ShowCalendar => Box::new(ShowCalendar),
        Command::ShowContacts => Box::new(ShowContacts),
        Command::Reply => Box::new(ReplyMail),
        Command::ReplyAll => Box::new(ReplyAllMail),
        Command::Forward => Box::new(ForwardMail),
        Command::Delete => Box::new(DeleteMail),
        Command::Archive => Box::new(ArchiveMail),
        Command::NextMail => Box::new(NextMail),
        Command::PreviousMail => Box::new(PreviousMail),
        Command::NextTab => Box::new(NextTab),
        Command::PreviousTab => Box::new(PreviousTab),
        Command::Today => Box::new(CalendarToday),
        Command::Back => Box::new(CalendarBack),
        Command::Ahead => Box::new(CalendarForward),
        Command::Accounts => Box::new(ManageAccounts),
        Command::AddAccount => Box::new(AddAccount),
        Command::AccountSettings => Box::new(OpenAccountSettings),
        Command::Rules => Box::new(EditRules),
        Command::Shortcuts => Box::new(ShowShortcuts),
        Command::About => Box::new(AboutApp),
        command => Box::new(Run(command)),
    }
}

pub fn icon(command: Command) -> IconName {
    match command {
        Command::NewMail => IconName::SquarePen,
        Command::NewEvent => IconName::CalendarPlus,
        Command::NewContact => IconName::UserPlus,
        Command::NewTask => IconName::ListTodo,
        Command::NewNote => IconName::StickyNote,
        Command::CloseTab => IconName::X,
        Command::Settings => IconName::Settings,
        Command::Quit => IconName::LogOut,
        Command::Find => IconName::Search,
        Command::SelectAll => IconName::ListChecks,
        Command::ShowMail => IconName::Mail,
        Command::ShowCalendar => IconName::Calendar,
        Command::ShowContacts => IconName::Users,
        Command::ShowTasks => IconName::ListTodo,
        Command::ShowNotes => IconName::StickyNote,
        Command::FolderPane => IconName::PanelLeft,
        Command::CollapseRibbon => IconName::ChevronUp,
        Command::ZoomIn => IconName::ZoomIn,
        Command::ZoomOut => IconName::ZoomOut,
        Command::ZoomReset => IconName::Search,
        Command::Reply => IconName::Reply,
        Command::ReplyAll => IconName::ReplyAll,
        Command::Forward => IconName::Forward,
        Command::Delete => IconName::Trash,
        Command::Archive => IconName::Archive,
        Command::Junk => IconName::ShieldAlert,
        Command::ReadUnread => IconName::MailOpen,
        Command::Flag => IconName::Flag,
        Command::Summarize => IconName::Sparkles,
        Command::Translate => IconName::Languages,
        Command::NewFolder => IconName::FolderPlus,
        Command::RenameFolder => IconName::FolderPen,
        Command::DeleteFolder => IconName::FolderX,
        Command::MarkAllRead => IconName::CheckCheck,
        Command::EmptyFolder => IconName::BrushCleaning,
        Command::ImportMail => IconName::FolderInput,
        Command::SendReceive => IconName::RefreshCw,
        Command::NextMail => IconName::ChevronDown,
        Command::PreviousMail => IconName::ChevronUp,
        Command::NextTab => IconName::ChevronRight,
        Command::PreviousTab => IconName::ChevronLeft,
        Command::Today => IconName::CalendarCheck,
        Command::Back => IconName::ChevronLeft,
        Command::Ahead => IconName::ChevronRight,
        Command::Accounts => IconName::CircleUser,
        Command::AddAccount => IconName::UserPlus,
        Command::AccountSettings => IconName::UserCog,
        Command::Rules => IconName::Funnel,
        Command::Shortcuts => IconName::Keyboard,
        Command::About => IconName::Info,
    }
}

// What a window's menus are built into: GPUI Kit's popups or macOS's menu items.
pub trait Entries: Sized {
    fn entry(self, label: String, action: Box<dyn Action>, disabled: bool, checked: bool) -> Self;
    fn separator(self) -> Self;
}

impl Entries for PopupMenu {
    fn entry(self, label: String, action: Box<dyn Action>, disabled: bool, checked: bool) -> Self {
        self.menu_with_check_and_disabled(label, checked, action, disabled)
    }

    fn separator(self) -> Self {
        PopupMenu::separator(self)
    }
}

impl Entries for Vec<MenuItem> {
    fn entry(mut self, label: String, action: Box<dyn Action>, disabled: bool, checked: bool) -> Self {
        // macOS writes "…" and greys out what it can't run.
        self.push(MenuItem::Action { name: label.into(), action, os_action: None, checked, disabled });
        self
    }

    fn separator(mut self) -> Self {
        self.push(MenuItem::separator());
        self
    }
}

impl MailWindow {
    pub(crate) fn can(&self, command: Command) -> bool {
        let account = self.selected.0;
        let offered = |view| self.offers(account, view);
        let mail = self.view == View::Mail;
        let calendar = self.view == View::Calendar;
        match command {
            Command::NewEvent | Command::ShowCalendar => offered(View::Calendar),
            Command::NewContact | Command::ShowContacts => offered(View::People),
            Command::NewTask | Command::ShowTasks => offered(View::Tasks),
            Command::NewNote | Command::ShowNotes => offered(View::Notes),
            Command::NewMail | Command::ShowMail => offered(View::Mail),
            Command::Reply | Command::ReplyAll | Command::Forward | Command::ReadUnread => {
                mail && self.shown().is_some()
            }
            Command::Delete | Command::Archive | Command::Junk | Command::Flag => mail && self.targets().is_some(),
            Command::Summarize | Command::Translate => mail && self.settings.ai.ready() && self.shown().is_some(),
            Command::SelectAll | Command::NextMail | Command::PreviousMail | Command::CloseTab => mail,
            Command::NextTab | Command::PreviousTab => mail && !self.tabs.is_empty(),
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => mail,
            Command::Today | Command::Back | Command::Ahead => calendar,
            Command::Rules => offered(View::Mail),
            Command::NewFolder | Command::ImportMail => mail && self.current().is_some(),
            Command::RenameFolder | Command::DeleteFolder => {
                mail && self.current().is_some_and(folder_actions::own_folder)
            }
            Command::EmptyFolder => {
                mail && self.current().is_some_and(|f| matches!(f.role, Some(FolderRole::Trash | FolderRole::Junk)))
            }
            Command::MarkAllRead => mail && self.current().is_some_and(|folder| folder.unread > 0),
            Command::CollapseRibbon => self.settings.command_bar != sm_engine::CommandBar::Toolbar,
            _ => true,
        }
    }

    // Shown as on: the open module, the side pane, the collapsed ribbon.
    pub(crate) fn checked(&self, command: Command) -> bool {
        match command {
            Command::ShowMail => self.view == View::Mail,
            Command::ShowCalendar => self.view == View::Calendar,
            Command::ShowContacts => self.view == View::People,
            Command::ShowTasks => self.view == View::Tasks,
            Command::ShowNotes => self.view == View::Notes,
            Command::FolderPane => self.folder_pane,
            Command::CollapseRibbon => self.settings.ribbon_collapsed,
            Command::Translate => self.translated_now(),
            Command::Summarize => self.summarized_now(),
            _ => false,
        }
    }

    pub(crate) fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can(command) {
            return;
        }
        let zoom = self.settings.mail_zoom;
        match command {
            Command::NewEvent => {
                self.show(View::Calendar, cx);
                self.new_event(window, cx)
            }
            Command::NewContact => {
                self.show(View::People, cx);
                let book = self.book.clone().unwrap_or_default();
                self.edit_contact(self.selected.0, None, Contact { book, ..Contact::default() }, window, cx)
            }
            Command::NewTask => {
                self.show(View::Tasks, cx);
                self.new_task.update(cx, |input, cx| input.focus(window, cx));
            }
            Command::NewNote => {
                self.show(View::Notes, cx);
                self.new_note(window, cx)
            }
            Command::ShowTasks => self.show(View::Tasks, cx),
            Command::ShowNotes => self.show(View::Notes, cx),
            Command::FolderPane => {
                self.folder_pane = !self.folder_pane;
                cx.notify();
            }
            Command::NewFolder
            | Command::RenameFolder
            | Command::DeleteFolder
            | Command::MarkAllRead
            | Command::EmptyFolder
            | Command::ImportMail => self.on_open_folder(command, window, cx),
            Command::SendReceive => self.send_receive(cx),
            Command::CollapseRibbon => {
                self.ribbon_peek = false;
                let collapsed = !self.settings.ribbon_collapsed;
                self.change_settings(window, cx, |settings| settings.ribbon_collapsed = collapsed)
            }
            Command::ZoomIn => self.set_zoom(sm_core::zoom::step(zoom, 1), cx),
            Command::ZoomOut => self.set_zoom(sm_core::zoom::step(zoom, -1), cx),
            Command::ZoomReset => self.set_zoom(100, cx),
            Command::Junk => self.act(Act::Junk, window, cx),
            Command::ReadUnread => self.toggle_read(cx),
            Command::Flag => self.flag(cx),
            Command::Summarize => self.toggle_summary(window, cx),
            Command::Translate => self.toggle_translation(window, cx),
            Command::Quit => {
                if self.may_quit(window, cx) {
                    cx.quit();
                }
            }
            command => window.dispatch_action(action(command), cx),
        }
    }

    // One menu of the bar, as it opens: what can't run now is greyed out.
    pub(crate) fn fill<E: Entries>(&self, items: commands::Items, mut entries: E) -> E {
        let mut gap = false;
        for item in items {
            match item {
                None => gap = true,
                #[cfg(target_os = "macos")]
                Some(command) if commands::APP_MENU.contains(command) => {}
                Some(command) => {
                    if std::mem::take(&mut gap) {
                        entries = entries.separator();
                    }
                    let (disabled, checked) = (!self.can(*command), self.checked(*command));
                    entries = entries.entry(commands::label(*command), action(*command), disabled, checked);
                }
            }
        }
        entries
    }
}

pub fn menu_bar(mail: WeakEntity<MailWindow>, focus: FocusHandle, cx: &mut App) -> Entity<AppMenuBar> {
    let menus = MENUS
        .iter()
        .filter(|(_, items)| {
            !cfg!(target_os = "macos") || items.iter().flatten().any(|c| !commands::APP_MENU.contains(c))
        })
        .map(|(name, items)| {
            let (mail, focus) = (mail.clone(), focus.clone());
            let build: MenuBuilder = Rc::new(move |menu, _, cx| match mail.upgrade() {
                Some(mail) => mail.read(cx).fill(items, menu.action_context(focus.clone())),
                None => menu,
            });
            (SharedString::from(sm_core::l10n::tr(name)), build)
        });
    AppMenuBar::built(menus.collect(), cx)
}

// macOS: the menus at the top of the screen, set again only when they change.
#[cfg(target_os = "macos")]
pub fn show(mail: &MailWindow, cx: &mut App) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    struct Installed(u64);
    impl Global for Installed {}
    let mut menus: Vec<Menu> = MENUS
        .iter()
        .map(|(name, items)| Menu::new(sm_core::l10n::tr(name)).items(mail.fill(items, Vec::new())))
        .filter(|menu| !menu.items.is_empty())
        .collect();
    let mut state = DefaultHasher::new();
    for menu in &menus {
        menu.name.hash(&mut state);
        for item in &menu.items {
            if let MenuItem::Action { name, disabled, checked, .. } = item {
                (name, disabled, checked).hash(&mut state);
            }
        }
    }
    let hash = state.finish();
    if cx.try_global::<Installed>().is_some_and(|installed| installed.0 == hash) {
        return;
    }
    cx.set_global(Installed(hash));
    let label = |command| SharedString::from(commands::label(command));
    let app = Menu::new("Sirona Mail").items([
        MenuItem::action(label(Command::About), AboutApp),
        MenuItem::separator(),
        MenuItem::action(label(Command::Settings), OpenSettings),
        MenuItem::action(label(Command::Shortcuts), ShowShortcuts),
        MenuItem::separator(),
        MenuItem::os_submenu(sm_core::t!("menu.services"), SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(sm_core::t!("menu.hide_app"), HideApp),
        MenuItem::action(sm_core::t!("menu.hide_others"), HideOtherApps),
        MenuItem::action(sm_core::t!("menu.show_all"), ShowAllApps),
        MenuItem::separator(),
        MenuItem::action(label(Command::Quit), Run(Command::Quit)),
    ]);
    // GPUI finds macOS's window list menu by its English name.
    let windows = Menu::new("Window").items([
        MenuItem::action(sm_core::t!("menu.minimize"), MinimizeWindow),
        MenuItem::action(sm_core::t!("menu.zoom"), ZoomWindow),
    ]);
    let help = menus.pop();
    cx.set_menus(std::iter::once(app).chain(menus).chain([windows]).chain(help));
}
