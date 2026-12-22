// GPUI takes `secondary-` only parsed for an OS: Cmd on macOS, Ctrl elsewhere.
macro_rules! secondary {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

mod about_dialog;
mod cleanup;
use sm_core::{conversations, dates, folder_tree, list_filter, respond, wide_search};
mod account_dialog;
mod account_icon;
mod account_manager;
mod attachments_view;
mod auto_reply_dialog;
mod badge;
mod calendar_dialog;
mod calendar_view;
mod composer;
mod contact_dialog;
mod event_dialog;
mod folder_actions;
mod html_view;
mod invitation;
mod list_changes;
mod mail_actions;
mod mailto;
mod message_tabs;
mod mock;
mod new_mail;
mod outbox;
mod people_view;
mod profile_view;
mod receipts;
mod reminders;
mod rules;
mod session;
mod settings_dialog;
mod share_dialog;
mod snooze;
mod spelling;
mod time_dialog;
mod unsubscribe;
mod window_place;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use chrono::{Days, NaiveDate};
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt, Theme, TitleBar, VirtualListScrollHandle,
    WindowExt, h_flex, h_resizable, resizable_panel, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::Main;
use sm_core::{
    Account, AutoReply, Calendar, CalendarEvent, Contact, Folder, FolderRole, Identity, Mailbox, MessageBody,
    MessageSummary, Respond,
};
use sm_engine::{
    AccountConfig, Appearance, Command, Engine, Event, Events, Opened, Profile, Settings, Sort, SystemKeys, Vault,
};

use folder_tree::FolderKey;
use list_changes::Motion;
use mail_actions::Act;
use session::{Place, View};

// A conversation's head knows its members and whether it is open.
#[derive(Clone, Copy)]
enum Row<'a> {
    Plain,
    // Its members, how many more are in Sent, and whether it is open.
    Head(&'a [&'a MessageSummary], usize, bool),
    Member,
    // From another folder or account: one's own reply in a conversation, or a search result.
    Elsewhere { account: usize, folder: &'a str, member: bool },
}

enum Status {
    Connecting,
    SignIn(Option<String>),
    Browser,
    Failed(String),
    Ready,
}

struct MailWindow {
    engine: Engine,
    places: HashMap<usize, Place>,
    // Saved place, applied once folders arrive.
    resume: Option<Place>,
    resume_list: Option<f32>,
    list_scroll: ScrollHandle,
    accounts: Vec<Account>,
    // As in accounts.toml and in its order; none for the samples.
    configs: Vec<AccountConfig>,
    restarting: Option<Task<()>>,
    // The dialog waiting for a link to be checked.
    subscribing: Option<WeakEntity<calendar_dialog::CalendarDialog>>,
    // Invitations by UID: the answer given, and whether the server has it.
    answers: HashMap<String, (Option<sm_core::Reply>, bool)>,
    // Reminders shown, so each comes once.
    reminded: HashSet<String>,
    // Snoozed reminders: when they come back, for which account and event.
    reminder_snoozes: Vec<(i64, (usize, sm_core::CalendarEvent))>,
    snoozes: sm_engine::Snoozes,
    snoozing: Option<snooze::Waiting>,
    // Lists left this run, by List-Unsubscribe.
    unsubscribed: HashSet<String>,
    seen: cleanup::Bins,
    answered: receipts::Answered,
    filter: list_filter::Filter,
    _reminders: Task<()>,
    status: Vec<Status>,
    collapsed: HashSet<FolderKey>,
    selected: FolderKey,
    messages: HashMap<(usize, String), Vec<MessageSummary>>,
    changes: Option<list_changes::Changes>,
    // Last drawn row heights.
    heights: Rc<RefCell<HashMap<String, Pixels>>>,
    // The row to scroll into view once drawn.
    scroll_to: Cell<Option<String>>,
    // The open message's conversation, folded by a click on it.
    folded: Option<String>,
    bodies: HashMap<(usize, String, String), MessageBody>,
    wanted: HashMap<attachments_view::AttachmentKey, attachments_view::Want>,
    html: html_view::HtmlState,
    reading: FocusHandle,
    focus: FocusHandle,
    message: Option<String>,
    // The list's picked messages, and where Shift+click ranges from.
    selection: Vec<String>,
    anchor: Option<String>,
    list_focus: FocusHandle,
    pending: Vec<mail_actions::Pending>,
    pended: u64,
    quitting: bool,
    // Open account's message tabs; tab 0 is the list's message.
    tabs: Vec<session::Tab>,
    tab: usize,
    // Tab 0's scroll while another tab is shown.
    preview_reading: f32,
    // A message drag is active.
    dragging: Rc<std::cell::Cell<bool>>,
    tab_scroll: ScrollHandle,
    // Scroll restored tab into view after layout.
    reveal_tab: std::cell::Cell<bool>,
    // The tab bar as last drawn, and when it last came or went.
    bar_shown: std::cell::Cell<bool>,
    bar_moved: std::cell::Cell<Option<std::time::Instant>>,
    view: View,
    week: NaiveDate,
    hidden: Vec<String>,
    grid: ScrollHandle,
    // Where an event dragged on the week grid would go.
    dragged: Option<(i64, i64)>,
    // The event card open: opened on click, so a press can start a drag instead.
    card: Option<SharedString>,
    calendars: HashMap<usize, Vec<Calendar>>,
    events: HashMap<(usize, i64, i64), Vec<CalendarEvent>>,
    contacts: HashMap<usize, Vec<Contact>>,
    contact: Option<String>,
    contact_scroll: VirtualListScrollHandle,
    folder_pane: bool,
    banner: Option<SharedString>,
    search: [Entity<InputState>; VIEWS.len()],
    query: [String; VIEWS.len()],
    found: Option<((usize, String, String), Vec<MessageSummary>)>,
    scope: wide_search::Scope,
    // A wider search's query and scope, and each account's folders and results as they come.
    found_wide: Option<((String, wide_search::Scope), wide_search::Results)>,
    // All inboxes in one list.
    unified: bool,
    typing: Option<Task<()>>,
    settings: Settings,
    marking: Option<Task<()>>,
    settings_page: usize,
    entering: (usize, f32, f32),
    placed: usize,
    password: Entity<InputState>,
    // The form is shared by all accounts: the account the password was typed for.
    typed_for: usize,
    // Composers by number, as engine answers carry it.
    composers: HashMap<u64, (AnyWindowHandle, WeakEntity<composer::Composer>)>,
    composed: u64,
    // Mail waiting for Undo or its time, and what is on its way by send number.
    outbox: sm_core::outbox::Outbox,
    going: HashMap<u64, i64>,
    profile: Arc<Profile>,
    vault: Arc<Vault>,
    // Receives answers of dialogs opened over other windows.
    home: Main,
    // Gmail send-as identities per account.
    identities: HashMap<usize, Vec<Identity>>,
    // Last auto-reply answer, numbered so dialogs spot new ones.
    auto_replies: HashMap<usize, (u64, Result<AutoReply, String>)>,
    rules: HashMap<usize, rules::Asked>,
    _subscriptions: Vec<Subscription>,
    _events: Task<()>,
}

struct Start {
    engine: Engine,
    accounts: Vec<Account>,
    configs: Vec<AccountConfig>,
    events: Events,
    banner: Option<String>,
    settings: Result<Settings, String>,
    profile: Arc<Profile>,
    vault: Arc<Vault>,
    opened: Opened,
}

fn role_icon(role: Option<FolderRole>) -> IconName {
    match role {
        Some(FolderRole::Inbox) => IconName::Inbox,
        Some(FolderRole::Drafts) => IconName::FilePenLine,
        Some(FolderRole::Sent) => IconName::Send,
        Some(FolderRole::Archive) => IconName::Archive,
        Some(FolderRole::Junk) => IconName::Ban,
        Some(FolderRole::Trash) => IconName::Trash,
        Some(FolderRole::All) => IconName::Mails,
        Some(FolderRole::Flagged) => IconName::Star,
        Some(FolderRole::Important) => IconName::Tag,
        None => IconName::Folder,
    }
}

fn key_id(prefix: &str, key: &FolderKey) -> SharedString {
    format!("{prefix}-{}-{:?}", key.0, key.1).into()
}

const VIEWS: [(View, IconName, &str); 3] = [
    (View::Mail, IconName::Mail, "Mail"),
    (View::Calendar, IconName::Calendar, "Calendar"),
    (View::People, IconName::Users, "Contacts"),
];

// The tabs that are on and offered; samples have them all.
fn services(configs: &[AccountConfig], address: &str) -> [bool; VIEWS.len()] {
    let Some(config) = configs.iter().find(|config| config.address == address) else { return [true; VIEWS.len()] };
    let on = account_dialog::switches(config);
    VIEWS.map(|(view, ..)| on[view as usize] && account_dialog::lacks(config, view).is_none())
}

fn matches(query: &str, texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
    query.to_lowercase().split_whitespace().all(|word| texts.iter().any(|text| text.contains(word)))
}

actions!(
    sironamail,
    [
        FocusSearch,
        NewMail,
        CloseTab,
        NextTab,
        PreviousTab,
        DeleteMail,
        ArchiveMail,
        SelectAllMail,
        NextMail,
        PreviousMail,
        GrowDown,
        GrowUp,
        FirstMail,
        LastMail,
        OpenSettings,
        ManageAccounts,
        AddAccount,
        EditRules,
        AboutApp
    ]
);

fn compact(count: u32) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..10_000 if !(count / 100).is_multiple_of(10) => format!("{}.{}k", count / 1000, count / 100 % 10),
        1000..1_000_000 => format!("{}k", count / 1000),
        _ => format!("{}M", count / 1_000_000),
    }
}

fn restyle(appearance: Appearance, window: &mut Window, cx: &mut App) {
    let system = || matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    let chosen = match appearance {
        Appearance::System => None,
        Appearance::Light => Some(false),
        Appearance::Dark => Some(true),
    };
    let dark = chosen.or_else(desktop_look::theme::desktop_dark).unwrap_or_else(system);
    let palette = desktop_look::theme::system(dark);
    gpui_look::apply(&palette, None, "en", cx);
    let list = palette.list();
    let sidebar = match desktop_look::theme::control_style() {
        Some(desktop_look::theme::ControlStyle::Adwaita) => palette.bar,
        _ => gpui_look::gtk_sidebar(dark).unwrap_or(palette.window),
    };
    Theme::update(cx, |kit| {
        let color = |value: u32| Hsla::from(rgb(value));
        let kit = &mut kit.colors;
        kit.sidebar = color(sidebar);
        kit.sidebar_foreground = color(palette.text);
        kit.sidebar_border = color(palette.border);
        kit.sidebar_accent = color(list.selected_row);
        kit.list_active = color(list.selected_row);
        kit.list_hover = color(list.alternate_row);
        kit.tab_bar_segmented = color(list.header);
        kit.title_bar = color(palette.bar);
    });
    cx.refresh_windows();
}

fn placeholder(icon: IconName, text: impl Into<SharedString>, color: Hsla) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(color)
        .child(Icon::new(icon).large())
        .child(div().px_4().text_sm().text_center().child(text.into()))
}

impl MailWindow {
    fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Start { engine, accounts, configs, mut events, banner, settings, profile, vault, opened } = start;
        let settings = settings.unwrap_or_else(|problem| {
            window.defer(cx, move |window, cx| window.push_notification(Notification::error(problem), cx));
            Settings::default()
        });
        match opened {
            Opened::Locked => {
                let vault = vault.clone();
                window.defer(cx, move |window, cx| profile_view::ask(profile_view::Ask::Unlock, vault, window, cx, |_, _| {}))
            }
            Opened::Reset => window.defer(cx, |window, cx| {
                let note = Notification::warning("Saved sign-ins could not be opened on this computer. Sign in to your accounts again. Set a master password in Settings › Profile to avoid this next time.").autohide(false);
                window.push_notification(note, cx)
            }),
            Opened::Open => {}
        }
        restyle(settings.appearance, window, cx);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        gpui_look::draw_toolkit_controls(window, cx);
        let password = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Password"));
        let search = VIEWS.map(|(_, _, title)| {
            let text = format!("Search {}", title.to_lowercase());
            cx.new(|cx| InputState::new(window, cx).placeholder(text))
        });
        let mut subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| restyle(this.settings.appearance, window, cx)),
            cx.observe_window_bounds(window, |this, window, cx| this.keep_place(window, cx)),
            cx.subscribe_in(&password, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.sign_in(window, cx),
                InputEvent::Change => this.typed_for = this.selected.0,
                _ => {}
            }),
        ];
        for (index, input) in search.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, input, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => this.typed(index, input.read(cx).value().trim().to_string(), cx),
                    InputEvent::PressEnter { .. } if index == 0 => this.search_mail(cx),
                    _ => {}
                },
            ));
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let grid = ScrollHandle::new();
        grid.set_offset(point(px(0.), px(-7.5 * calendar_view::HOUR)));
        let saved = session::load(&profile);
        let index_of = |address: &str| accounts.iter().position(|account| account.address == address);
        let offered =
            |at: usize| accounts.get(at).map_or([true; VIEWS.len()], |account| services(&configs, &account.address));
        let shown = |at: &usize| offered(*at).contains(&true);
        let account = saved.account.as_deref().and_then(index_of).filter(shown);
        let account = account.or_else(|| (0..accounts.len()).find(shown)).unwrap_or(0);
        let view = match offered(account)[saved.view as usize] {
            true => saved.view,
            false => {
                VIEWS.iter().map(|(view, ..)| *view).find(|view| offered(account)[*view as usize]).unwrap_or(saved.view)
            }
        };
        let places: HashMap<usize, Place> =
            saved.places.into_iter().filter_map(|(address, place)| Some((index_of(&address)?, place))).collect();
        let resume = places.get(&account).cloned();
        let mail = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            mail.update(cx, |this, cx| this.may_quit(window, cx)).unwrap_or(true)
        });
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some((account, event)) = events.recv().await {
                if this.update_in(cx, |this, window, cx| this.apply(account, event, window, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            engine,
            week: resume
                .as_ref()
                .and_then(|place| place.week)
                .unwrap_or_else(|| dates::week_start(chrono::Local::now().date_naive())),
            contact: resume.as_ref().and_then(|place| place.contact.clone()),
            hidden: resume.as_ref().map(|place| place.hidden.clone()).unwrap_or_default(),
            places,
            resume,
            resume_list: None,
            list_scroll: ScrollHandle::new(),
            status: accounts.iter().map(|_| Status::Connecting).collect(),
            accounts,
            configs,
            restarting: None,
            subscribing: None,
            reminded: HashSet::new(),
            reminder_snoozes: Vec::new(),
            snoozes: sm_engine::load_state(&profile, snooze::SNOOZED),
            snoozing: None,
            unsubscribed: HashSet::new(),
            seen: sm_engine::load_state(&profile, cleanup::SEEN),
            answered: sm_engine::load_state(&profile, receipts::ANSWERED),
            filter: list_filter::Filter::All,
            answers: HashMap::new(),
            _reminders: Self::start_reminders(window, cx),
            collapsed: HashSet::new(),
            selected: (account, Vec::new()),
            messages: HashMap::new(),
            changes: None,
            heights: Rc::default(),
            scroll_to: Cell::default(),
            folded: None,
            bodies: HashMap::new(),
            wanted: HashMap::new(),
            html: html_view::HtmlState::default(),
            reading: cx.focus_handle(),
            focus,
            message: None,
            selection: Vec::new(),
            anchor: None,
            list_focus: cx.focus_handle(),
            pending: Vec::new(),
            pended: 0,
            quitting: false,
            tabs: Vec::new(),
            tab: 0,
            preview_reading: 0.,
            dragging: Rc::default(),
            tab_scroll: ScrollHandle::new(),
            reveal_tab: Default::default(),
            bar_shown: Default::default(),
            bar_moved: Default::default(),
            view,
            grid,
            dragged: None,
            card: None,
            calendars: HashMap::new(),
            events: HashMap::new(),
            contacts: HashMap::new(),
            contact_scroll: VirtualListScrollHandle::new(),
            folder_pane: true,
            banner: banner.map(Into::into),
            search,
            query: Default::default(),
            found: None,
            scope: wide_search::Scope::Folder,
            found_wide: None,
            unified: false,
            typing: None,
            settings,
            marking: None,
            settings_page: 0,
            entering: (0, 0., 0.),
            placed: 0,
            password,
            typed_for: 0,
            composers: HashMap::new(),
            composed: 0,
            outbox: sm_engine::load_state(&profile, outbox::OUTBOX),
            going: HashMap::new(),
            profile,
            vault,
            home: Main::of(window),
            identities: HashMap::new(),
            auto_replies: HashMap::new(),
            rules: HashMap::new(),
            _subscriptions: subscriptions,
            _events: events,
        }
    }

    // Accounts changed: restart from the profile in this window.
    fn reload(&mut self, forget: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.save_session();
        let (engine, events, accounts, configs, banner) = start_accounts(&self.profile, self.vault.clone());
        let (profile, vault) = (self.profile.clone(), self.vault.clone());
        let settings = Ok(self.settings.clone());
        let start = Start { engine, accounts, configs, events, banner, settings, profile, vault, opened: Opened::Open };
        let old = std::mem::replace(self, MailWindow::new(start, window, cx));
        (self.composers, self.composed, self.settings_page) = (old.composers, old.composed, old.settings_page);
        (self.reminded, self.reminder_snoozes) = (old.reminded, old.reminder_snoozes);
        (self.outbox, self.going) = (old.outbox, old.going);
        self.answers = old.answers;
        self.pended = old.pended;
        // Moves still waiting for Undo go now, to the new engine by address.
        for pending in old.pending.iter().filter(|pending| !pending.sent) {
            let address = &old.accounts[pending.account].address;
            if let Some(account) = self.account_of(address) {
                self.engine.send(account, pending.command());
            }
        }
        let (engine, vault) = (old.engine, self.vault.clone());
        // Dropping the runtime blocks; do it off the UI thread.
        std::thread::spawn(move || {
            let store = engine.store();
            drop(engine);
            if let Some(address) = forget {
                vault.forget(&address);
                if let Some(Err(error)) = store.map(|store| store.forget(&address)) {
                    eprintln!("{address}'s mail could not be removed from this computer: {error}");
                }
            }
        });
        cx.notify();
    }

    // Sample accounts show until a real one exists.
    pub fn samples(&self) -> bool {
        self.banner.is_some()
    }

    pub fn account_of(&self, address: &str) -> Option<usize> {
        self.accounts.iter().position(|account| account.address == address)
    }

    // Open dialogs keep the address, as the accounts can be reordered or removed meanwhile.
    pub fn send_to(&self, address: &str, command: Command) {
        if let Some(account) = self.account_of(address) {
            self.engine.send(account, command);
        }
    }

    pub fn address(&self, account: usize) -> String {
        self.accounts.get(account).map(|account| account.address.clone()).unwrap_or_default()
    }

    pub fn offers(&self, account: usize, view: View) -> bool {
        self.accounts.get(account).is_some_and(|account| services(&self.configs, &account.address)[view as usize])
    }

    // Nothing on: off the rail.
    fn on_rail(&self, account: usize) -> bool {
        VIEWS.iter().any(|(view, ..)| self.offers(account, *view))
    }

    // Away from an account or view just turned off.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if !self.on_rail(self.selected.0)
            && let Some(account) = (0..self.accounts.len()).find(|account| self.on_rail(*account))
        {
            self.switch(account, cx);
        }
        let account = self.selected.0;
        if !self.offers(account, self.view)
            && let Some((view, ..)) = VIEWS.into_iter().find(|(view, ..)| self.offers(account, *view))
        {
            self.show(view, cx);
        }
    }

    pub fn set_service(&mut self, address: &str, view: View, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.configs.iter().position(|config| config.address == address) else { return };
        let mut config = self.configs[at].clone();
        let mut switches = account_dialog::switches(&config);
        switches[view as usize] = on;
        account_dialog::set_switches(&mut config, switches);
        let saved = sm_engine::put_account(&self.profile, &config).map(|()| self.configs[at] = config);
        self.changed(saved, window, cx);
    }

    pub fn move_account(&mut self, address: &str, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.configs.iter().position(|config| config.address == address) else { return };
        let Some(other) =
            (if down { at.checked_add(1) } else { at.checked_sub(1) }).filter(|at| *at < self.configs.len())
        else {
            return;
        };
        let moved = sm_engine::move_account(&self.profile, address, down).map(|()| self.configs.swap(at, other));
        self.changed(moved, window, cx);
    }

    fn changed(&mut self, saved: Result<(), String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(problem) = saved {
            return window.push_notification(Notification::error(problem), cx);
        }
        self.settle(cx);
        self.restart_soon(window, cx);
        cx.notify();
    }

    // Changes come in runs: start the accounts again once they stop, and never during a send.
    fn restart_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restarting = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let _ = this.update_in(cx, |this, window, cx| match this.sending(cx) {
                true => this.restart_soon(window, cx),
                false => this.reload(None, window, cx),
            });
        }));
    }

    fn current(&self) -> Option<&Folder> {
        folder_tree::folder(&self.accounts, &self.selected)
    }

    fn apply(&mut self, account: usize, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if event == Event::SignedIn {
            return self.retry(account, cx);
        }
        let Some(status) = self.status.get_mut(account) else { return };
        match event {
            Event::Folders(folders) => {
                *status = Status::Ready;
                let selected = self.current().map(|folder| folder.id.clone());
                self.accounts[account].folders = folders;
                cx.global::<badge::Badge>().show(badge::unread(&self.accounts));
                self.snooze_waiting(account, window, cx);
                if self.selected.0 == account {
                    match selected.and_then(|id| folder_tree::path(&self.accounts[account].folders, &id)) {
                        Some(path) => self.selected.1 = path,
                        None => match self.resume.take() {
                            Some(place) => {
                                self.resume_list = Some(place.list);
                                self.enter(account, place, cx);
                            }
                            None => self.select((account, vec![folder_tree::inbox(&self.accounts[account])]), cx),
                        },
                    }
                }
            }
            Event::Messages(folder, messages) => {
                let messages = self.without_pending(account, &folder, messages);
                self.announce(account, &folder, &messages, window, cx);
                self.run_rules(account, &folder, &messages, false);
                self.clean_up(account, &folder, &messages);
                let open = account == self.selected.0 && self.current().is_some_and(|open| open.id == folder);
                // Restore list scroll once there's a list.
                if open && let Some(y) = self.resume_list.take() {
                    self.list_scroll.set_offset(point(px(0.), px(y)));
                }
                let key = (account, folder);
                if open
                    && self.query[0].is_empty()
                    && !cx.reduce_motion()
                    && let Some(old) = self.messages.get(&key)
                    && let Some(changes) =
                        list_changes::Changes::between(key.clone(), old, &messages, &self.heights.borrow())
                {
                    self.changes = Some(changes);
                }
                self.close_gone_tabs(account, &key.1, &messages, cx);
                self.messages.insert(key, messages);
            }
            Event::Body(folder, id, body) => {
                // The local store answers again quickly; past a few dozen keep only what is open.
                if self.bodies.len() >= 48 {
                    let (selected, open, tabs) = (self.selected.0, self.message.as_deref(), &self.tabs);
                    self.bodies.retain(|(at, folder, id), _| {
                        *at == selected
                            && (open == Some(id.as_str())
                                || tabs.iter().any(|tab| tab.folder == *folder && tab.id == *id))
                    });
                }
                self.bodies.insert((account, folder, id), *body);
            }
            Event::Calendar(start, end, calendars, events) => {
                // Calendars and contacts work apart from mail: they may not clear a mail failure.
                if matches!(status, Status::Connecting) {
                    *status = Status::Ready;
                }
                self.calendars.insert(account, calendars);
                self.events.insert((account, start, end), events);
            }
            Event::EventChanged(result) => {
                if let Err(reason) = result {
                    window
                        .push_notification(Notification::error(format!("The calendar was not changed: {reason}")), cx);
                }
                // Other weeks are fetched again when shown.
                self.events.retain(|(at, ..), _| *at != account);
                if account == self.selected.0 {
                    self.load(true);
                }
            }
            Event::FeedChecked(link, result) => self.feed_checked(link, result, cx),
            Event::Answered(text, answer, result) => self.answered(account, text, answer, result, window, cx),
            Event::DraftSaved(number, result) => self.draft_saved(account, number, result, window, cx),
            Event::FolderChanged(change, result) => self.folder_changed(account, change, result, window, cx),
            Event::Imported(folder, result) => self.imported(account, folder, result, window, cx),
            Event::Found(folder, query, messages) => self.found = Some(((account, folder, query), messages)),
            Event::FoundIn(query, found) => {
                if let Some((_, by)) = self.found_wide.as_mut().filter(|((wanted, _), _)| *wanted == query) {
                    by.insert(account, found);
                }
            }
            Event::Read(..) | Event::Flagged(..) => {}
            Event::Moved(folder, ids, result) => self.moved(account, folder, ids, result, window, cx),
            Event::Attachment(folder, id, part, file) => {
                self.attachment_ready((account, folder, id, part), file, window, cx)
            }
            Event::Sent(number, result) => self.sent(account, number, result, window, cx),
            Event::ContactChanged(result) => {
                if let Err(reason) = result {
                    window.push_notification(Notification::error(format!("The contact was not changed: {reason}")), cx);
                }
                self.engine.send(account, Command::Contacts);
            }
            Event::Contacts(contacts) => {
                if matches!(status, Status::Connecting) {
                    *status = Status::Ready;
                }
                self.contacts.insert(account, contacts);
            }
            Event::SecretNeeded(reason) => *status = Status::SignIn(reason),
            Event::Browse(url) => {
                *status = Status::Browser;
                cx.open_url(&url);
            }
            Event::SignedIn => {}
            Event::Labelled(_, _, Err(reason)) => {
                window.push_notification(Notification::error(format!("Labels not changed: {reason}")), cx);
            }
            Event::Changed | Event::Labelled(_, _, Ok(())) => {
                self.engine.send(account, Command::Refresh);
                let inbox = self.accounts[account].folders.iter().find(|folder| folder.role == Some(FolderRole::Inbox));
                if let Some(inbox) = inbox.map(|inbox| inbox.id.clone()) {
                    self.engine.send(account, Command::Messages(inbox));
                }
            }
            Event::Failed(reason) => *status = Status::Failed(reason),
            Event::Identities(found) => {
                self.identities.insert(account, found);
            }
            Event::AutoReply(result) => {
                let number = self.auto_replies.get(&account).map_or(1, |(number, _)| number + 1);
                self.auto_replies.insert(account, (number, result));
            }
            Event::Rules(result) => {
                let number = self.rules.get(&account).map_or(1, |(number, _)| number + 1);
                self.rules.insert(account, (number, result));
            }
            Event::RuleChanged(result) => {
                if let Err(reason) = result {
                    window.push_notification(Notification::error(format!("The rule was not saved: {reason}")), cx);
                }
                self.engine.send(account, Command::Rules);
            }
        }
        cx.notify();
    }

    // Sent, whose own replies join the open folder's conversations.
    fn sent_beside(&self, account: usize, open: &str) -> Option<String> {
        let sent = folder_tree::with_role(&self.accounts.get(account)?.folders, FolderRole::Sent)?;
        (self.threaded() && sent.id != open).then(|| sent.id.clone())
    }

    fn select(&mut self, key: FolderKey, cx: &mut Context<Self>) {
        self.unified = false;
        if let Some(folder) = folder_tree::folder(&self.accounts, &key) {
            self.engine.send(key.0, Command::Messages(folder.id.clone()));
            if let Some(sent) = self.sent_beside(key.0, &folder.id)
                && !self.messages.contains_key(&(key.0, sent.clone()))
            {
                self.engine.send(key.0, Command::Messages(sent));
            }
        }
        if key != self.selected {
            self.list_scroll.set_offset(Point::default());
        }
        self.message = None;
        self.marking = None;
        (self.selection, self.anchor) = (Vec::new(), None);
        self.selected = key;
        self.search_mail(cx);
    }

    pub fn change_settings(&mut self, window: &mut Window, cx: &mut Context<Self>, edit: impl FnOnce(&mut Settings)) {
        let appearance = self.settings.appearance;
        edit(&mut self.settings);
        if self.settings.appearance != appearance {
            restyle(self.settings.appearance, window, cx);
        }
        if let Err(problem) = sm_engine::save_settings(&self.profile, &self.settings) {
            window.push_notification(Notification::error(problem), cx);
        }
        self.schedule_read(cx);
        cx.notify();
    }

    fn summary(&self, id: &str) -> Option<&MessageSummary> {
        self.unfiltered()?.iter().find(|message| message.id == id)
    }

    fn schedule_read(&mut self, cx: &mut Context<Self>) {
        self.marking = None;
        let Some((folder, message)) = self.shown().filter(|(_, message)| message.unread) else { return };
        if !self.settings.mark_read || !self.mail_shown() {
            return;
        }
        let (account, id) = (self.selected.0, message.id);
        let delay = std::time::Duration::from_secs(self.settings.read_after.into());
        self.marking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let still = this.shown().is_some_and(|(shown, message)| shown == folder && message.id == id);
                if this.selected.0 == account && still {
                    this.set_read(&folder, &id, true, cx);
                }
            });
        }));
    }

    fn toggle_read(&mut self, cx: &mut Context<Self>) {
        let Some((folder, message)) = self.shown() else { return };
        self.marking = None;
        self.set_read(&folder, &message.id, message.unread, cx);
    }

    fn set_read(&mut self, folder: &str, id: &str, read: bool, cx: &mut Context<Self>) {
        let account = self.selected.0;
        let found = self.found.as_mut().filter(|((searched, open, _), _)| *searched == account && open == folder);
        let lists =
            self.messages.get_mut(&(account, folder.to_string())).into_iter().chain(found.map(|(_, list)| list));
        let mut changed = false;
        for message in lists.flat_map(|list| list.iter_mut()).filter(|message| message.id == id) {
            changed |= message.unread == read;
            message.unread = !read;
        }
        for tab in self.tabs.iter_mut().filter(|tab| tab.folder == folder && tab.id == id) {
            changed |= tab.unread == read;
            tab.unread = !read;
        }
        if !changed {
            return;
        }
        let path = folder_tree::path(&self.accounts[account].folders, folder);
        if let Some(open) = path.and_then(|path| folder_tree::folder_mut(&mut self.accounts, &(account, path))) {
            open.unread = if read { open.unread.saturating_sub(1) } else { open.unread + 1 };
        }
        self.engine.send(account, Command::SetRead(folder.to_string(), id.to_string(), read));
        cx.notify();
    }

    fn typed(&mut self, index: usize, query: String, cx: &mut Context<Self>) {
        self.query[index] = query;
        if index == 0 {
            self.typing = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                let _ = this.update(cx, |this, cx| this.search_mail(cx));
            }));
        }
        self.load(false);
        cx.notify();
    }

    // The list shows a search beyond the open folder.
    pub fn wide(&self) -> bool {
        !self.query[0].is_empty() && self.scope != wide_search::Scope::Folder
    }

    fn search_mail(&mut self, cx: &mut Context<Self>) {
        let (account, query) = (self.selected.0, self.query[0].clone());
        if self.scope != wide_search::Scope::Folder {
            let key = (query.clone(), self.scope);
            if !query.is_empty() && self.found_wide.as_ref().is_none_or(|(searched, _)| *searched != key) {
                self.found_wide = Some((key, HashMap::new()));
                let accounts = match self.scope {
                    wide_search::Scope::All => {
                        (0..self.accounts.len()).filter(|at| self.offers(*at, View::Mail)).collect()
                    }
                    _ => vec![account],
                };
                for at in accounts {
                    let folders = wide_search::folders(&self.accounts[at].folders);
                    self.engine.send(at, Command::SearchFolders(folders, query.clone()));
                }
            }
            cx.notify();
            return;
        }
        if let Some(folder) = self.current().map(|folder| folder.id.clone())
            && !query.is_empty()
            && self.found.as_ref().is_none_or(|(key, _)| *key != (account, folder.clone(), query.clone()))
        {
            self.engine.send(account, Command::Search(folder, query));
        }
        cx.notify();
    }

    // The folder's list or the search's, before the filter.
    fn unfiltered(&self) -> Option<&Vec<MessageSummary>> {
        let key = (self.selected.0, self.current()?.id.clone());
        if self.query[0].is_empty() {
            return self.messages.get(&key);
        }
        let searched = (key.0, key.1, self.query[0].clone());
        self.found.as_ref().filter(|(found, _)| *found == searched).map(|(_, messages)| messages)
    }

    // Conversations only in the newest-first list, as in Outlook.
    fn threaded(&self) -> bool {
        self.settings.conversations && self.settings.sort == Sort::Date && !self.settings.sort_reversed
    }

    fn listed(&self) -> Option<Cow<'_, [MessageSummary]>> {
        let list = self.filtered()?;
        if self.threaded() {
            return Some(Cow::Owned(conversations::grouped(&list)));
        }
        Some(Cow::Owned(list_filter::sorted(list.into_owned(), self.settings.sort, self.settings.sort_reversed)))
    }

    fn filtered(&self) -> Option<Cow<'_, [MessageSummary]>> {
        let all = self.unfiltered()?;
        let account = self.selected.0;
        if self.filter == list_filter::Filter::All {
            return Some(Cow::Borrowed(all));
        }
        let own: Vec<String> = match self.filter {
            list_filter::Filter::ToMe => {
                let senders = self.senders(account).into_iter().filter(|(of, _)| *of == account);
                senders.map(|(_, identity)| identity.address.to_lowercase()).collect()
            }
            _ => Vec::new(),
        };
        // The open message stays while it is read, as Outlook keeps it.
        let keeps = |message: &&MessageSummary| {
            self.message.as_ref() == Some(&message.id) || list_filter::keeps(self.filter, message, &own)
        };
        Some(Cow::Owned(all.iter().filter(keeps).cloned().collect()))
    }

    fn switch(&mut self, account: usize, cx: &mut Context<Self>) {
        if account == self.selected.0 || account >= self.accounts.len() {
            return;
        }
        self.slide_from(0., if account > self.selected.0 { -32. } else { 32. });
        self.resume = None;
        self.places.insert(self.selected.0, self.place_here());
        let place = self.places.get(&account).cloned().unwrap_or_default();
        self.enter(account, place, cx);
    }

    fn place_here(&self) -> Place {
        let (y, mut tabs) = (f32::from(self.html.scroll.offset().y), self.tabs.clone());
        let reading = match self.tab.checked_sub(1).and_then(|at| tabs.get_mut(at)) {
            Some(tab) => {
                tab.reading = y;
                self.preview_reading
            }
            None => y,
        };
        Place {
            folder: self.current().map(|folder| folder.id.clone()),
            message: self.message.clone(),
            list: f32::from(self.list_scroll.offset().y),
            reading,
            tabs,
            tab: self.tab,
            week: Some(self.week),
            grid: Some(f32::from(self.grid.offset().y)),
            hidden: self.hidden.clone(),
            contact: self.contact.clone(),
            contacts: f32::from(self.contact_scroll.offset().y),
        }
    }

    // Folder gone: start over on the Inbox.
    fn enter(&mut self, account: usize, place: Place, cx: &mut Context<Self>) {
        let path = place.folder.as_deref().and_then(|id| folder_tree::path(&self.accounts[account].folders, id));
        let (path, place) = match path {
            Some(path) => (path, place),
            None => (vec![folder_tree::inbox(&self.accounts[account])], Place::default()),
        };
        (self.tabs, self.tab) = (Vec::new(), 0);
        self.select((account, path), cx);
        self.week = place.week.unwrap_or_else(|| dates::week_start(chrono::Local::now().date_naive()));
        (self.contact, self.hidden) = (place.contact, place.hidden);
        self.list_scroll.set_offset(point(px(0.), px(place.list)));
        self.grid.set_offset(point(px(0.), px(place.grid.unwrap_or(-7.5 * calendar_view::HOUR))));
        self.contact_scroll.set_offset(point(px(0.), px(place.contacts)));
        if let Some(id) = place.message {
            self.open(id, cx);
            self.html.restore.set(Some(place.reading));
        }
        (self.tabs, self.preview_reading) = (place.tabs, place.reading);
        if let Some(tab) = place.tab.checked_sub(1).and_then(|at| self.tabs.get(at)) {
            let (folder, id, y) = (tab.folder.clone(), tab.id.clone(), tab.reading);
            self.tab = place.tab;
            self.want_body(&folder, &id);
            self.html.restore.set(Some(y));
            self.reveal_tab.set(true);
        }
        self.load(false);
    }

    fn save_session(&self) {
        let mut places = self.places.clone();
        // Folders never arrived: keep the place it opened with.
        places.insert(self.selected.0, self.resume.clone().unwrap_or_else(|| self.place_here()));
        let session = session::Session {
            account: self.accounts.get(self.selected.0).map(|account| account.address.clone()),
            view: self.view,
            places: places
                .into_iter()
                .filter_map(|(index, place)| Some((self.accounts.get(index)?.address.clone(), place)))
                .collect(),
        };
        if let Err(error) = session::save(&self.profile, &session) {
            eprintln!("the session could not be kept: {error}");
        }
    }

    fn load(&mut self, again: bool) {
        let account = self.selected.0;
        let (start, end) = if self.query[1].is_empty() { self.week_bounds() } else { calendar_view::search_window() };
        match self.view {
            View::Calendar if again || !self.events.contains_key(&(account, start, end)) => {
                self.engine.send(account, Command::Calendar(start, end));
            }
            View::People if again || !self.contacts.contains_key(&account) => {
                self.engine.send(account, Command::Contacts)
            }
            _ => {}
        }
    }

    fn show(&mut self, view: View, cx: &mut Context<Self>) {
        if view != self.view {
            self.slide_from(if view as usize > self.view as usize { 48. } else { -48. }, 0.);
        }
        self.view = view;
        self.load(false);
        cx.notify();
    }

    // Debounced: save once the window stops moving.
    fn keep_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.placed += 1;
        let placed = self.placed;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.placed == placed {
                    let _ = window_place::save(&this.profile, window, cx);
                }
            });
        })
        .detach();
    }

    fn slide_from(&mut self, x: f32, y: f32) {
        self.entering = (self.entering.0 + 1, x, y);
    }

    fn animated<E: Styled + IntoElement + 'static>(
        &self,
        name: &'static str,
        element: E,
        cx: &App,
        step: impl Fn(E, f32) -> E + 'static,
    ) -> AnyElement {
        if self.entering.0 == 0 || cx.reduce_motion() {
            return element.into_any_element();
        }
        let motion = Animation::new(std::time::Duration::from_millis(240)).with_easing(|t: f32| 1. - (1. - t).powi(3));
        element.with_animation((name, self.entering.0), motion, step).into_any_element()
    }

    fn move_week(&mut self, week: NaiveDate, cx: &mut Context<Self>) {
        self.week = dates::week_start(week);
        self.load(false);
        cx.notify();
    }

    fn act_button(&self, button: Button, act: Act, cx: &mut Context<Self>) -> Button {
        let disabled = self.targets().is_none();
        button.disabled(disabled).on_click(cx.listener(move |this, _, window, cx| this.act(act.clone(), window, cx)))
    }

    fn move_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            .small()
            .icon(Icon::default().path("icons/folder-input.svg"))
            .label("Move")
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
    fn label_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            .small()
            .icon(Icon::default().path("icons/tag.svg"))
            .label("Label")
            .disabled(here.is_none())
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.scrollable(true).max_h(px(420.));
                if let Some(name) = &labelled {
                    let mail = mail.clone();
                    let remove =
                        PopupMenuItem::new(format!("Remove “{name}”")).icon(Icon::default().path("icons/tag-x.svg"));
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
    fn respond_button(&self, button: Button, respond: Respond, cx: &mut Context<Self>) -> Button {
        let account = self.selected.0;
        let ready =
            self.shown().is_some_and(|(folder, message)| self.bodies.contains_key(&(account, folder, message.id)));
        button.disabled(!ready).on_click(cx.listener(move |this, _, window, cx| this.respond(respond, window, cx)))
    }

    fn respond(&mut self, respond: Respond, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.selected.0;
        let Some((folder, message)) = self.shown() else { return };
        let Some(body) = self.bodies.get(&(account, folder.clone(), message.id.clone())) else { return };
        let own: Vec<String> = self
            .senders(account)
            .into_iter()
            .filter(|(of, _)| *of == account)
            .map(|(_, identity)| identity.address)
            .collect();
        let draft = respond::draft(respond, &folder, &message, body, &own);
        self.compose(Some(draft), window, cx);
    }

    // Shows in tab 0.
    fn open(&mut self, id: String, cx: &mut Context<Self>) {
        (self.selection, self.anchor) = (vec![id.clone()], Some(id.clone()));
        self.folded = None;
        let folder = self.current().map(|folder| folder.id.clone());
        if let Some(at) = self.tabs.iter().position(|tab| Some(&tab.folder) == folder.as_ref() && tab.id == id) {
            return self.pick_tab(at + 1, cx);
        }
        let (back, same) = (self.tab != 0, self.message.as_ref() == Some(&id));
        if back {
            self.keep_reading();
            self.tab = 0;
        }
        if let Some(folder) = self.current().map(|folder| folder.id.clone()) {
            self.want_body(&folder, &id);
        }
        self.message = Some(id);
        match (same, back) {
            (false, _) => self.scroll_to_top(),
            (true, true) => self.reveal(self.preview_reading),
            (true, false) => {}
        }
        self.schedule_read(cx);
        cx.notify();
    }

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secret = self.password.read(cx).value().to_string();
        if secret.is_empty() {
            return;
        }
        self.password.update(cx, |state, cx| state.set_value("", window, cx));
        let account = self.selected.0;
        if account != self.typed_for {
            return;
        }
        self.engine.sign_in(account, secret);
        self.retry(account, cx);
    }

    fn retry(&mut self, account: usize, cx: &mut Context<Self>) {
        let Some(status) = self.status.get_mut(account) else { return };
        *status = Status::Connecting;
        self.engine.send(account, Command::Refresh);
        if account == self.selected.0 {
            if let Some(folder) = self.current().map(|folder| folder.id.clone()) {
                self.engine.send(account, Command::Messages(folder));
            }
            self.load(true);
        }
        cx.notify();
    }

    fn toggle(&mut self, key: FolderKey, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    fn account_button(&self, index: usize, account: &Account, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let selected = index == self.selected.0 && !self.unified;
        let unread = folder_tree::inbox_unread(account);
        let mut tip = format!("{}\n{}", account.name, account.address);
        if unread > 0 {
            tip += &format!("\n{unread} unread");
        }
        let tip = SharedString::from(tip);
        h_flex()
            .relative()
            .w_full()
            .h(px(44.))
            .justify_center()
            .when(selected, |slot| {
                let mark = div().absolute().left_0().top(px(8.)).bottom(px(8.)).w(px(3.)).bg(theme.foreground);
                if self.entering.2 == 0. {
                    return slot.child(mark);
                }
                slot.child(self.animated("rail-mark", mark, cx, |mark, delta| {
                    mark.top(px(22. - 14. * delta)).bottom(px(22. - 14. * delta))
                }))
            })
            .child(
                div()
                    .id(("account", index))
                    .relative()
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    // A picture on a light tile: a red icon on a red one would vanish.
                    .bg(if account_icon::picture(&account.icon).is_some() {
                        white()
                    } else {
                        rgb(account.color).into()
                    })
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
                    .on_click(cx.listener(move |this, _, _, cx| this.switch(index, cx))),
            )
    }

    fn app_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rail = v_flex()
            .w(px(52.))
            .h_full()
            .py_1()
            .gap_1()
            .items_center()
            .bg(cx.theme().title_bar)
            .border_r_1()
            .border_color(cx.theme().border);
        if (0..self.accounts.len()).filter(|at| self.offers(*at, View::Mail)).count() > 1 {
            rail = rail.child(
                Button::new("all-inboxes")
                    .ghost()
                    .icon(IconName::Inbox)
                    .selected(self.unified)
                    .tooltip("All inboxes")
                    .on_click(cx.listener(|this, _, _, cx| this.show_unified(cx))),
            );
        }
        for (index, account) in self.accounts.iter().enumerate().filter(|(index, _)| self.on_rail(*index)) {
            rail = rail.child(self.account_button(index, account, cx));
        }
        let focus = self.focus.clone();
        rail.child(
            Button::new("add-account")
                .ghost()
                .icon(IconName::Plus)
                .tooltip("Add account")
                .on_click(cx.listener(|this, _, window, cx| this.edit_account(None, window, cx))),
        )
        .child(div().flex_1())
        .child(Button::new("rail-settings").ghost().icon(IconName::Settings).dropdown_menu_with_anchor(
            Anchor::BottomLeft,
            move |menu, _, _| {
                menu.action_context(focus.clone())
                    .menu("Accounts…", Box::new(ManageAccounts))
                    .menu("Add account…", Box::new(AddAccount))
                    .separator()
                    .menu("Rules…", Box::new(EditRules))
                    .menu("Settings…", Box::new(OpenSettings))
                    .separator()
                    .menu("About Sirona Mail", Box::new(AboutApp))
            },
        ))
    }

    // Only the views the open account has, as the desktop's own view switcher looks.
    fn view_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use desktop_look::theme::ControlStyle;
        let views: Vec<_> = VIEWS.into_iter().filter(|(view, ..)| self.offers(self.selected.0, *view)).collect();
        let theme = cx.theme();
        let (accent, fill, text) = (theme.primary, theme.title_bar, theme.foreground);
        let style = desktop_look::theme::control_style().filter(|_| gpui_look::mac_tabs(cx).is_none());
        let bar = h_flex().py_1p5().px_2().bg(fill).border_b_1().border_color(theme.border);
        let selected = views.iter().position(|(view, ..)| *view == self.view).unwrap_or_default();
        let shown: Vec<View> = views.iter().map(|(view, ..)| *view).collect();
        let kit_tabs = |bar: TabBar| {
            bar.selected_index(selected)
                .on_click(cx.listener(move |this, index: &usize, _, cx| this.show(shown[*index], cx)))
                .children(views.iter().map(|(_, icon, title)| {
                    Tab::new()
                        .aria_label(*title)
                        .child(h_flex().px_1().gap_1p5().child(Icon::new(*icon).small()).child(*title))
                }))
        };
        // KDE: the kit's tabs, which the user's Qt style draws (gpui-helper's desktop-look-qt).
        if style == Some(ControlStyle::Breeze) {
            return bar.py_0().pt_1().justify_center().child(kit_tabs(TabBar::new("views").large()));
        }
        let Some(style) = style else {
            // macOS and the rest: a compact segmented control.
            return bar.justify_center().child(kit_tabs(TabBar::new("views").segmented()));
        };
        let items = views.into_iter().map(|(view, icon, title)| {
            let on = view == self.view;
            let label = h_flex().gap_1p5().child(Icon::new(icon).small()).child(title);
            let item = div()
                .id(("view", view as usize))
                .relative()
                .h(px(34.))
                .px_3()
                .flex()
                .items_center()
                .text_color(text)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.show(view, cx)));
            match style {
                // Windows 11: a recessed fill and a short accent bar under the label.
                ControlStyle::Fluent => item
                    .rounded(px(4.))
                    .when(on, |item| {
                        item.bg(text.opacity(0.06)).font_semibold().child(
                            div()
                                .absolute()
                                .bottom(px(2.))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(div().w(px(16.)).h(px(3.)).rounded(px(1.5)).bg(accent)),
                        )
                    })
                    .when(!on, |item| item.hover(|item| item.bg(text.opacity(0.04))))
                    .child(label),
                // libadwaita's view switcher: rounded, the open one shaded.
                _ => item
                    .rounded(px(8.))
                    .when(on, |item| item.bg(text.opacity(0.1)).font_semibold())
                    .when(!on, |item| item.hover(|item| item.bg(text.opacity(0.05))))
                    .child(label),
            }
        });
        let bar = if style == ControlStyle::Fluent { bar.justify_start() } else { bar.justify_center() };
        bar.gap_1().children(items)
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let action = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id).ghost().small().icon(icon).label(label)
        };
        let (border, fill) = (cx.theme().border, cx.theme().title_bar);
        let divider = || div().w_px().h(px(20.)).mx_1().bg(border);
        let junk = self.targets().and_then(|(folder, _)| self.role_of(&folder)) == Some(FolderRole::Junk);
        let bar = h_flex().h(px(44.)).px_2().gap_1().bg(fill).border_b_1().border_color(border).child(
            Button::new("folder-pane")
                .ghost()
                .small()
                .icon(IconName::Menu)
                .tooltip("Show or hide the side pane")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.folder_pane = !this.folder_pane;
                    cx.notify();
                })),
        );
        let week = self.week;
        let step = |id: &'static str, icon: IconName, tip: &'static str, target: NaiveDate| {
            Button::new(id)
                .ghost()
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
                        .small()
                        .icon(IconName::CalendarPlus)
                        .label("New event")
                        .on_click(cx.listener(|this, _, window, cx| this.new_event(window, cx))),
                )
                .child(divider())
                .child(
                    Button::new("today")
                        .small()
                        .label("Today")
                        .on_click(cx.listener(|this, _, _, cx| this.move_week(chrono::Local::now().date_naive(), cx))),
                )
                .child(step("previous-week", IconName::ChevronLeft, "Previous week", week - Days::new(7)))
                .child(step("next-week", IconName::ChevronRight, "Next week", week + Days::new(7)))
                .child(div().ml_2().text_sm().font_semibold().child(self.week_label())),
            View::People => {
                let account = self.selected.0;
                bar.child(
                    Button::new("new-contact")
                        .primary()
                        .small()
                        .icon(IconName::UserPlus)
                        .label("New contact")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_contact(account, None, Contact::default(), window, cx)
                        })),
                )
            }
            View::Mail => bar
                .child(
                    Button::new("new-mail")
                        .primary()
                        .small()
                        .icon(IconName::SquarePen)
                        .label("New mail")
                        .tooltip_with_action("New mail", &NewMail, None)
                        .on_click(cx.listener(|this, _, window, cx| this.compose(None, window, cx))),
                )
                .child(divider())
                .child(self.act_button(action("delete", IconName::Trash, "Delete"), Act::Delete, cx))
                .child(self.act_button(action("archive", IconName::Archive, "Archive"), Act::Archive, cx))
                .child(self.move_button(cx))
                .child(self.snooze_button(cx))
                .when(self.labels(), |bar| bar.child(self.label_button(cx)))
                .child(self.act_button(
                    match junk {
                        true => action("report", IconName::ShieldCheck, "Not junk"),
                        false => action("report", IconName::ShieldAlert, "Report"),
                    },
                    Act::Junk,
                    cx,
                ))
                .child(divider())
                .child(self.respond_button(action("reply", IconName::Reply, "Reply"), Respond::Reply, cx))
                .child(self.respond_button(action("reply-all", IconName::ReplyAll, "Reply all"), Respond::ReplyAll, cx))
                .child(self.respond_button(action("forward", IconName::Forward, "Forward"), Respond::Forward, cx))
                .child(divider())
                .child(
                    action("read", IconName::MailOpen, "Read / Unread")
                        .disabled(self.shown().is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_read(cx))),
                )
                .child(
                    action("flag", IconName::Flag, "Flag")
                        .selected(self.all_flagged())
                        .disabled(self.targets().is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.flag(cx))),
                )
                .when(cx.theme().is_dark(), |bar| {
                    let light = self.settings.light_mail;
                    bar.child(divider()).child(
                        action("light-mail", IconName::Sun, "Light mail")
                            .selected(light)
                            .tooltip(if light { "Show mail in dark mode" } else { "Show mail in light mode" })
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

    fn chevron(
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

    fn folder_row(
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

    fn sign_in_form(&self, index: usize, reason: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = matches!(self.status[index], Status::Browser);
        let provider = self.engine.signs_in_with(index);
        let hint = match provider {
            Some(provider) if waiting => format!("Finish signing in on the {provider} page in your browser."),
            Some(provider) => format!(
                "Sirona Mail opens {provider} in your browser. Sign in there and allow access to mail, calendar and contacts."
            ),
            None => "Enter the account's password. Some providers, like iCloud, need an app-specific password from the account's security settings.".into(),
        };
        let button = match provider {
            Some(provider) => Button::new("sign-in")
                .primary()
                .small()
                .label(if waiting { format!("Open {provider} again") } else { format!("Sign in with {provider}") })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.engine.authorize(index);
                    cx.notify();
                })),
            None => Button::new("sign-in")
                .primary()
                .small()
                .label("Sign in")
                .on_click(cx.listener(|this, _, window, cx| this.sign_in(window, cx))),
        };
        v_flex()
            .p_3()
            .gap_2()
            .child(div().font_semibold().child(format!("Sign in to {}", self.accounts[index].address)))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint))
            .children(reason.map(|reason| div().text_xs().text_color(cx.theme().danger).child(reason.to_string())))
            .when(provider.is_none(), |form| form.child(Input::new(&self.password).small()))
            .child(button)
    }

    fn account_pane(&self, content: Option<AnyElement>, icon: IconName, cx: &mut Context<Self>) -> Div {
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
            .child(div().text_color(rgb(account.color)).child(account_icon::draw(&account.icon, px(16.))))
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
                            .label("Retry")
                            .on_click(cx.listener(move |this, _, _, cx| this.retry(index, cx))),
                    ),
            ),
            Status::Connecting if content.is_some() => {
                Some(v_flex().p_3().text_xs().text_color(muted).child("Connecting…"))
            }
            _ => None,
        };
        let Some(content) = content else {
            let text = match self.status[index] {
                Status::Failed(_) => "",
                Status::Ready => "Loading…",
                _ => "Connecting…",
            };
            return pane.child(placeholder(icon, text, muted)).children(footer);
        };
        pane.child(content).children(footer)
    }

    fn folder_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .child("FOLDERS")
                        .child(
                            Button::new("new-folder")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Plus)
                                .tooltip("New folder")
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

    fn message_list(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self.current();
        let name = folder.map(|folder| folder.name.clone()).unwrap_or_default();
        let messages = self.listed();
        let query = &self.query[0];
        let title = match self.scope {
            _ if self.unified => "All inboxes".to_string(),
            _ if query.is_empty() => name.clone(),
            wide_search::Scope::Folder => format!("“{query}” in {name}"),
            wide_search::Scope::Account => format!("“{query}” in all folders"),
            wide_search::Scope::All => format!("“{query}” in all accounts"),
        };
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .gap_1()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().min_w_0().text_base().font_semibold().truncate().child(title))
            .when(!query.is_empty() && !self.unified, |header| {
                let (mail, scope) = (cx.weak_entity(), self.scope);
                let name = wide_search::SCOPES.iter().find(|(of, _)| *of == scope).map_or("", |(_, name)| *name);
                header.child(Button::new("scope").ghost().small().label(name).dropdown_menu(move |menu, _, _| {
                    wide_search::SCOPES.iter().fold(menu, |menu, &(of, name)| {
                        let mail = mail.clone();
                        menu.item(PopupMenuItem::new(name).checked(of == scope).on_click(move |_, _, cx| {
                            let _ = mail.update(cx, |mail, cx| {
                                mail.scope = of;
                                mail.search_mail(cx);
                            });
                        }))
                    })
                }))
            })
            .when(!self.unified, |header| {
                header.child({
                    let (mail, sort, reversed) = (cx.weak_entity(), self.settings.sort, self.settings.sort_reversed);
                    let sorts = [(Sort::Date, "Date"), (Sort::From, "From"), (Sort::Subject, "Subject")];
                    let button = Button::new("sort").ghost().small().icon(IconName::ChevronsUpDown).tooltip("Sort");
                    let button = match (sort, reversed) {
                        (Sort::Date, false) => button,
                        _ => button.label(sorts.iter().find(|(of, _)| *of == sort).map_or("", |(_, name)| *name)),
                    };
                    button.dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, checked: bool, change: Box<dyn Fn(&mut Settings)>| {
                            let mail = mail.clone();
                            PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| {
                                let _ = mail.update(cx, |mail, cx| {
                                    mail.change_settings(window, cx, |settings| change(settings))
                                });
                            })
                        };
                        let menu = sorts.iter().fold(menu, |menu, &(of, name)| {
                            menu.item(item(
                                name,
                                of == sort,
                                Box::new(move |settings| (settings.sort, settings.sort_reversed) = (of, false)),
                            ))
                        });
                        let (top, bottom) = match sort {
                            Sort::Date => ("Newest on top", "Oldest on top"),
                            _ => ("A on top", "Z on top"),
                        };
                        menu.separator()
                            .item(item(top, !reversed, Box::new(|settings| settings.sort_reversed = false)))
                            .item(item(bottom, reversed, Box::new(|settings| settings.sort_reversed = true)))
                    })
                })
            })
            .child({
                let (mail, chosen, threads) = (cx.weak_entity(), self.filter, self.settings.conversations);
                let button = Button::new("filter").ghost().small().icon(IconName::Funnel).tooltip("Filter");
                let button = match chosen {
                    list_filter::Filter::All => button,
                    _ => button.label(list_filter::name(chosen)).selected(true),
                };
                button.dropdown_menu(move |menu, _, _| {
                    let menu = list_filter::FILTERS.iter().fold(menu, |menu, &(filter, name)| {
                        let mail = mail.clone();
                        menu.item(PopupMenuItem::new(name).checked(filter == chosen).on_click(move |_, _, cx| {
                            let _ = mail.update(cx, |mail, cx| {
                                mail.filter = filter;
                                cx.notify();
                            });
                        }))
                    });
                    let mail = mail.clone();
                    let item = PopupMenuItem::new("Show as conversations").checked(threads);
                    menu.separator().item(item.on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |mail, cx| {
                            mail.change_settings(window, cx, |settings| settings.conversations = !threads)
                        });
                    }))
                })
            });
        let pane = v_flex().size_full().track_focus(&self.list_focus).key_context("MessageList").child(header);
        if self.unified {
            let rows = self.unified_rows();
            if rows.is_empty() {
                return pane.child(placeholder(IconName::Inbox, "Nothing in the inboxes", muted));
            }
            return pane.child(self.elsewhere_list(&rows, cx));
        }
        if self.wide() {
            return pane.child(self.wide_results(cx));
        }
        let Some(messages) = messages else {
            let text = match (folder, query.is_empty()) {
                (None, _) => "",
                (_, true) => "Loading…",
                (_, false) => "Searching…",
            };
            return pane.child(placeholder(IconName::Inbox, text, muted));
        };
        if messages.is_empty() {
            let text = match (query.is_empty(), self.filter) {
                (true, list_filter::Filter::All) => format!("Nothing in {name}"),
                (true, filter) => format!("Nothing in {name} is {}", list_filter::name(filter).to_lowercase()),
                (false, _) => format!("No results in {name}"),
            };
            return pane.child(placeholder(IconName::Inbox, text, muted));
        }
        let now = chrono::Local::now();
        let moving = self
            .changes
            .as_ref()
            .filter(|changes| {
                query.is_empty() && folder.is_some_and(|open| changes.folder == (self.selected.0, open.id.clone()))
            })
            .and_then(|changes| Some((changes, changes.progress(window)?)));
        let rows = match moving {
            Some((changes, _)) => changes.rows(&messages),
            None => messages.iter().map(|message| (message, Motion::Stays)).collect(),
        };
        let place = |key: String, motion: Motion, element: AnyElement| match moving {
            Some((changes, progress)) => changes.show(key, motion, progress, element),
            None => element,
        };
        let members = match self.threaded() {
            true => conversations::members(&messages),
            false => HashMap::new(),
        };
        let sent = folder.and_then(|open| self.sent_beside(self.selected.0, &open.id));
        let sent_list = sent.as_ref().and_then(|sent| self.messages.get(&(self.selected.0, sent.clone())));
        let mut elsewhere: HashMap<&str, Vec<&MessageSummary>> = HashMap::new();
        for message in
            sent_list.into_iter().flatten().filter(|message| members.contains_key(conversations::key(message)))
        {
            elsewhere.entry(conversations::key(message)).or_default().push(message);
        }
        let thread = |message: &MessageSummary| {
            let key = conversations::key(message);
            let more = elsewhere.get(key).map_or(0, Vec::len);
            members.get(key).filter(|members| members.len() + more > 1)
        };
        // A conversation stays under the heading of its newest message.
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(message, motion)| {
                let newest = thread(message).map_or(message.date, |members| members[0].date);
                let group = match self.settings.sort {
                    Sort::Date => SharedString::from(dates::group_and_time(newest, now).0),
                    Sort::From => message.from.clone().into(),
                    Sort::Subject => sm_core::topic(&message.subject).to_string().into(),
                };
                ((group, dates::group_and_time(message.date, now).1), message, motion)
            })
            .collect();
        let (mut list, mut keys) = (v_flex(), Vec::new());
        for group in rows.chunk_by(|a, b| a.0.0 == b.0.0) {
            let name = group[0].0.0.clone();
            // A heading animates with its rows when all do.
            let motion = [Motion::Arrives, Motion::Leaves]
                .into_iter()
                .find(|motion| group.iter().all(|row| row.2 == *motion))
                .unwrap_or(Motion::Stays);
            // Groups, not rows, are ruled off.
            let heading = div()
                .px_4()
                .pt_3()
                .pb_1()
                .when(!keys.is_empty(), |heading| heading.border_t_1().border_color(border))
                .text_xs()
                .text_color(muted)
                .child(name.clone());
            keys.push(format!("group-{name}"));
            list = list.child(place(format!("group-{name}"), motion, heading.into_any_element()));
            for ((_, time), message, motion) in group {
                let gone = *motion == Motion::Leaves;
                let mut after: Vec<&MessageSummary> = Vec::new();
                let kind = match thread(message) {
                    Some(members) => {
                        let open = self.folded.as_deref() != Some(conversations::key(message))
                            && members.iter().any(|member| {
                                self.message.as_ref() == Some(&member.id) || self.selection.contains(&member.id)
                            });
                        let key = conversations::key(message);
                        let others = elsewhere.get(key).map_or(&[][..], Vec::as_slice);
                        if members[0].id == message.id {
                            let head = Row::Head(members, others.len(), open);
                            let row = self.message_row(message, time.clone(), gone, head, cx);
                            let key = format!("thread-{}", conversations::key(message));
                            keys.push(key.clone());
                            list = list.child(place(key, *motion, row));
                        }
                        if !open {
                            continue;
                        }
                        // Sent replies go between the folder's own by date.
                        if let Some(at) = members.iter().position(|member| member.id == message.id) {
                            let newer = at.checked_sub(1).map_or(i64::MAX, |at| members[at].date);
                            let last = at + 1 == members.len();
                            for other in others.iter().copied() {
                                if other.date > message.date && other.date <= newer {
                                    let row = self.message_row(
                                        other,
                                        dates::group_and_time(other.date, now).1,
                                        false,
                                        Row::Elsewhere {
                                            account: self.selected.0,
                                            folder: sent.as_deref().unwrap_or_default(),
                                            member: true,
                                        },
                                        cx,
                                    );
                                    keys.push(format!("sent-{}", other.id));
                                    list = list.child(row);
                                } else if last && other.date <= message.date {
                                    after.push(other);
                                }
                            }
                        }
                        Row::Member
                    }
                    None => Row::Plain,
                };
                let row = self.message_row(message, time.clone(), gone, kind, cx);
                keys.push(format!("row-{}", message.id));
                list = list.child(place(format!("row-{}", message.id), *motion, row));
                for other in after {
                    let row = self.message_row(
                        other,
                        dates::group_and_time(other.date, now).1,
                        false,
                        Row::Elsewhere {
                            account: self.selected.0,
                            folder: sent.as_deref().unwrap_or_default(),
                            member: true,
                        },
                        cx,
                    );
                    keys.push(format!("sent-{}", other.id));
                    list = list.child(row);
                }
            }
        }
        if let Some(at) = self.scroll_to.take().and_then(|key| keys.iter().position(|shown| *shown == key)) {
            self.list_scroll.scroll_to_item(at);
        }
        let heights = self.heights.clone();
        // Rows are the scroller's own children, so the keys can scroll one into view.
        let scrolled = list
            .on_children_prepainted(move |bounds, _, _| {
                *heights.borrow_mut() =
                    keys.iter().cloned().zip(bounds).map(|(key, bounds)| (key, bounds.size.height)).collect();
            })
            .id("messages")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll);
        pane.child(div().relative().flex_1().min_h_0().child(scrolled).vertical_scrollbar(&self.list_scroll))
    }

    // Every account's results, newest first, each opening in a tab.
    fn wide_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let wanted = (self.query[0].clone(), self.scope);
        let by = self.found_wide.as_ref().filter(|(searched, by)| *searched == wanted && !by.is_empty());
        let Some((_, by)) = by else {
            return placeholder(IconName::Search, "Searching…", muted).into_any_element();
        };
        let mut rows: Vec<(usize, &str, &MessageSummary)> = by
            .iter()
            .flat_map(|(account, list)| list.iter().map(move |(folder, message)| (*account, folder.as_str(), message)))
            .collect();
        if rows.is_empty() {
            return placeholder(IconName::Search, "No results", muted).into_any_element();
        }
        rows.sort_by_key(|(_, _, message)| std::cmp::Reverse(message.date));
        self.elsewhere_list(&rows, cx)
    }

    fn show_unified(&mut self, cx: &mut Context<Self>) {
        for (at, account) in self.accounts.iter().enumerate().filter(|(at, _)| self.offers(*at, View::Mail)) {
            if let Some(inbox) = folder_tree::with_role(&account.folders, FolderRole::Inbox)
                && !self.messages.contains_key(&(at, inbox.id.clone()))
            {
                self.engine.send(at, Command::Messages(inbox.id.clone()));
            }
        }
        (self.unified, self.view) = (true, View::Mail);
        cx.notify();
    }

    // Every mail account's Inbox, narrowed by the search box and the filter.
    fn unified_rows(&self) -> Vec<(usize, &str, &MessageSummary)> {
        let own: Vec<String> = self.accounts.iter().map(|account| account.address.to_lowercase()).collect();
        let query = sm_core::search::parse(&self.query[0]);
        let mut rows = Vec::new();
        for (at, account) in self.accounts.iter().enumerate().filter(|(at, _)| self.offers(*at, View::Mail)) {
            let Some(inbox) = folder_tree::with_role(&account.folders, FolderRole::Inbox) else { continue };
            for message in self.messages.get(&(at, inbox.id.clone())).into_iter().flatten() {
                if query.matches(message) && list_filter::keeps(self.filter, message, &own) {
                    rows.push((at, inbox.id.as_str(), message));
                }
            }
        }
        rows.sort_by_key(|(_, _, message)| std::cmp::Reverse(message.date));
        rows
    }

    // Rows of other folders or accounts under date headings, each opening in a tab.
    fn elsewhere_list(&self, rows: &[(usize, &str, &MessageSummary)], cx: &mut Context<Self>) -> AnyElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let now = chrono::Local::now();
        let group = |message: &MessageSummary| dates::group_and_time(message.date, now).0;
        let mut list = v_flex();
        for (at, rows) in rows.chunk_by(|a, b| group(a.2) == group(b.2)).enumerate() {
            let heading = div().px_4().pt_3().pb_1().text_xs().text_color(muted).child(group(rows[0].2));
            list = list.child(heading.when(at > 0, |heading| heading.border_t_1().border_color(border)));
            for &(account, folder, message) in rows {
                let time = dates::group_and_time(message.date, now).1;
                let kind = Row::Elsewhere { account, folder, member: false };
                list = list.child(self.message_row(message, time, false, kind, cx));
            }
        }
        div().flex_1().min_h_0().child(list.id("elsewhere").size_full().overflow_y_scroll()).into_any_element()
    }

    // Gone rows are inert.
    fn message_row(
        &self,
        message: &MessageSummary,
        time: String,
        gone: bool,
        kind: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, unread, active, hover) =
            (theme.muted_foreground, theme.primary, theme.list_active, theme.list_hover);
        let (folder, elsewhere) = match kind {
            Row::Elsewhere { account, folder, .. } => (folder.to_string(), Some(account)),
            _ => (self.current().map(|folder| folder.id.clone()).unwrap_or_default(), None),
        };
        let outside = elsewhere.is_some();
        let picked = !outside && self.selection.contains(&message.id);
        let selected = match self.tab.checked_sub(1).and_then(|at| self.tabs.get(at)) {
            _ if matches!(kind, Row::Head(..)) => false,
            _ if elsewhere.is_some_and(|account| account != self.selected.0) => false,
            Some(tab) => tab.folder == folder && tab.id == message.id,
            None => picked || (!outside && self.selection.is_empty() && self.message.as_ref() == Some(&message.id)),
        };
        let id = message.id.clone();
        let (from, unread_row, flagged_row) = match kind {
            Row::Head(members, _, _) => (
                conversations::senders(members),
                members.iter().any(|member| member.unread),
                members.iter().any(|member| member.flagged),
            ),
            _ => (message.from.clone(), message.unread, message.flagged),
        };
        let indent = if matches!(kind, Row::Member | Row::Elsewhere { member: true, .. }) { 16. } else { 0. };
        // Two lines, Outlook's: an unread one a dot and a stronger subject.
        let text = theme.foreground;
        let dot = div().absolute().left(px(7. + indent)).top(px(14.)).size(px(6.)).rounded_full().bg(unread);
        let row_id = match kind {
            Row::Head(..) => format!("thread-{id}"),
            Row::Elsewhere { account, folder, .. } => format!("elsewhere-{account}-{folder}-{id}"),
            _ => format!("message-{id}"),
        };
        let subject = h_flex()
            .gap_1()
            .min_w_0()
            .when_some(
                match kind {
                    Row::Head(members, more, open) => Some((members.len() + more, open)),
                    _ => None,
                },
                |line, (count, open)| {
                    let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
                    line.child(Icon::new(chevron).xsmall().text_color(muted))
                        .child(div().flex_none().text_xs().text_color(muted).child(count.to_string()))
                },
            )
            .when_some(elsewhere, |line, account| {
                let path = folder_tree::path(&self.accounts[account].folders, &folder);
                let name = path.and_then(|path| folder_tree::folder(&self.accounts, &(account, path)));
                let name = name.map(|found| found.name.clone()).unwrap_or_else(|| folder.clone());
                let name = match account == self.selected.0 {
                    true => name,
                    false => format!("{} · {name}", self.accounts[account].name),
                };
                line.child(div().flex_none().text_xs().italic().text_color(muted).child(name))
            })
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .truncate()
                    .text_color(if unread_row || selected { text } else { muted })
                    .child(message.subject.clone()),
            )
            .when_some(sm_core::checks::one_time_code(&message.subject, &message.preview), |line, code| {
                line.child(
                    Button::new(SharedString::from(format!("code-{id}")))
                        .xsmall()
                        .outline()
                        .icon(IconName::Copy)
                        .label(code.clone())
                        .tooltip("Copy the code")
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                            window.push_notification(Notification::info(format!("Copied {code}.")), cx);
                        }),
                )
            });
        let row = v_flex()
            .id(SharedString::from(row_id))
            .relative()
            .pl(px(indent + if unread_row { 28. } else { 16. }))
            .pr_4()
            .py(px(9.))
            .gap(px(3.))
            .cursor_pointer()
            .map(|item| if selected { item.bg(active) } else { item.hover(|style| style.bg(hover)) })
            .when(unread_row, |item| item.child(dot))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().text_base().truncate().when(unread_row, |from| from.font_semibold()).child(from))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .when(flagged_row, |row| {
                                row.child(Icon::new(IconName::Flag).xsmall().text_color(theme.danger))
                            })
                            .child(div().text_xs().text_color(muted).child(time)),
                    ),
            )
            .child(subject);
        if gone {
            return row.into_any_element();
        }
        if let Some(account) = elsewhere {
            let message = message.clone();
            let open = cx.listener(move |this, _: &ClickEvent, _, cx| {
                let unified = this.unified;
                this.switch(account, cx);
                this.unified = unified;
                this.open_tab(folder.clone(), &message, true, cx)
            });
            return row.on_click(open).into_any_element();
        }
        // A picked row brings the other picked ones along.
        let ids = match kind {
            Row::Head(members, _, _) => members.iter().map(|member| member.id.clone()).collect(),
            _ if picked && self.tab == 0 && self.selection.len() > 1 => self.selection.clone(),
            _ => vec![id.clone()],
        };
        let flagged = ids.iter().all(|id| self.unfiltered().into_iter().flatten().any(|m| m.id == *id && m.flagged));
        let dragged = message_tabs::DraggedMessage { folder, message: message.clone(), ids };
        let (clicked, middle, menu) = (dragged.clone(), dragged.clone(), dragged.clone());
        let (mail, dragging) = (cx.weak_entity(), self.dragging.clone());
        let folding = match kind {
            Row::Head(_, _, true) => Some(conversations::key(message).to_string()),
            _ => None,
        };
        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let plain = !event.modifiers().secondary(cx) && !event.modifiers().shift;
            match event.click_count() {
                1 if plain && folding.is_some() => {
                    this.folded = folding.clone();
                    cx.notify();
                }
                2 if plain => this.open_tab(clicked.folder.clone(), &clicked.message, true, cx),
                _ => this.click_row(id.clone(), event.modifiers(), window, cx),
            }
        }))
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(move |this, _, _, cx| this.open_tab(middle.folder.clone(), &middle.message, false, cx)),
        )
        .on_drag(dragged, move |dragged, _, _, cx| {
            dragging.set(true);
            cx.new(|_| dragged.clone())
        })
        .context_menu(move |popup, _, _| {
            let (mail, menu) = (mail.clone(), menu.clone());
            let item = |label: &'static str, icon: IconName, act: Option<Act>| {
                let (mail, menu) = (mail.clone(), menu.clone());
                PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                    let (folder, ids) = (menu.folder.clone(), menu.ids.clone());
                    let _ = mail.update(cx, |this, cx| match act.clone() {
                        Some(act) => this.act_on(act, folder, ids, window, cx),
                        None => this.flag_on(folder, ids, cx),
                    });
                })
            };
            let single = menu.ids.len() == 1;
            let open = PopupMenuItem::new("Open in new tab").icon(IconName::SquareArrowOutUpRight).on_click({
                let (mail, menu) = (mail.clone(), menu.clone());
                move |_, _, cx| {
                    let _ = mail.update(cx, |this, cx| this.open_tab(menu.folder.clone(), &menu.message, true, cx));
                }
            });
            let rule = PopupMenuItem::new("Create rule…").icon(IconName::ListFilter).on_click({
                let (mail, message) = (mail.clone(), menu.message.clone());
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.rule_from(this.selected.0, &message, window, cx));
                }
            });
            let source = PopupMenuItem::new("View source").icon(IconName::FileCode).on_click({
                let (mail, menu) = (mail.clone(), menu.clone());
                move |_, window, cx| {
                    let (folder, id) = (menu.folder.clone(), menu.message.id.clone());
                    let _ = mail.update(cx, |this, cx| this.view_source(folder, id, window, cx));
                }
            });
            let block = PopupMenuItem::new("Block sender").icon(IconName::Ban).on_click({
                let (mail, message, folder) = (mail.clone(), menu.message.clone(), menu.folder.clone());
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.block_sender(&folder, &message, window, cx));
                }
            });
            popup
                .when(single, |popup| popup.item(open).separator())
                .item(item(if flagged { "Unflag" } else { "Flag" }, IconName::Flag, None))
                .item(item("Archive", IconName::Archive, Some(Act::Archive)))
                .item(item("Delete", IconName::Trash, Some(Act::Delete)))
                .when(single, |popup| popup.separator().item(rule).item(block).item(source))
        })
        .into_any_element()
    }

    // The sender, when the account keeps contacts and they aren't one.
    fn unknown_sender(&self, account: usize, body: Option<&MessageBody>) -> Option<Mailbox> {
        let sender = body?.headers.from.first()?.clone();
        let known = self.contacts.get(&account).is_some_and(|contacts| {
            contacts
                .iter()
                .any(|contact| contact.emails.iter().any(|email| email.eq_ignore_ascii_case(&sender.address)))
        });
        (self.offers(account, View::People) && !known && !sender.address.is_empty()).then_some(sender)
    }

    fn reading_pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.message_view(cx);
        self.tabbed(content, window, cx)
    }

    fn message_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let account = self.selected.0;
        if self.tab == 0 && self.selection.len() > 1 {
            let picked = format!("{} messages selected", self.selection.len());
            return placeholder(IconName::Mails, picked, muted).into_any_element();
        }
        let Some((folder, message)) = self.shown() else {
            return placeholder(IconName::Mail, "Select an item to read", muted).into_any_element();
        };
        let key = (account, folder, message.id.clone());
        let body = self.bodies.get(&key);
        let to = format!("To: {}", self.accounts[account].address);
        let date = chrono::DateTime::from_timestamp(message.date, 0)
            .map(|date| date.with_timezone(&chrono::Local).format("%a %Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        v_flex()
            .size_full()
            .p_4()
            .gap_4()
            .child(div().text_xl().font_semibold().child(message.subject.clone()))
            .child(
                h_flex()
                    .gap_3()
                    .child(Avatar::new().name(message.from.clone()))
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
                            ("pane-reply", IconName::Reply, "Reply", Respond::Reply),
                            ("pane-reply-all", IconName::ReplyAll, "Reply all", Respond::ReplyAll),
                            ("pane-forward", IconName::Forward, "Forward", Respond::Forward),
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
                            .tooltip("Add to contacts")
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
                pane.child(div().child(
                    Button::new("edit-draft").small().outline().icon(IconName::Pencil).label("Edit draft").on_click(
                        cx.listener(move |this, _, window, cx| this.edit_draft(&folder, &message, window, cx)),
                    ),
                ))
            })
            .children(body.and_then(|body| self.unsubscribe_bar(&key.1, body, cx)))
            .children(body.and_then(|body| self.receipt_bar(&key.1, &message, body, cx)))
            .when_some(body.filter(|body| !body.attachments.is_empty()), |pane, body| {
                pane.child(self.attachment_chips(key.clone(), &body.attachments, cx))
            })
            .child(div().h_px().flex_none().bg(cx.theme().border))
            .child(match body {
                Some(_) => self.html_body(key.clone(), cx).into_any_element(),
                None => div().text_sm().text_color(muted).child("Loading…").into_any_element(),
            })
            .into_any_element()
    }
}

impl MailWindow {
    fn panes(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = |pane: AnyElement| {
            resizable_panel().visible(self.folder_pane).size(px(260.)).size_range(px(180.)..px(420.)).child(pane)
        };
        let list = |pane: AnyElement| resizable_panel().size(px(380.)).size_range(px(280.)..px(640.)).child(pane);
        match self.view {
            View::Mail => h_resizable("mail-panes")
                .child(side(self.folder_pane(cx).into_any_element()))
                .child(list(self.message_list(window, cx).into_any_element()))
                .child(resizable_panel().child(self.reading_pane(window, cx))),
            View::Calendar => h_resizable("calendar-panes")
                .child(side(self.calendar_pane(cx).into_any_element()))
                .child(resizable_panel().child(self.week_view(cx))),
            View::People => h_resizable("people-panes")
                .child(side(self.people_pane(cx).into_any_element()))
                .child(list(self.contact_list(window, cx).into_any_element()))
                .child(resizable_panel().child(self.contact_card(cx))),
        }
    }
}

impl Render for MailWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_html(window, cx);
        self.step_scroll(window);
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search[this.view as usize].update(cx, |input, cx| input.focus(window, cx))
            }))
            .on_action(cx.listener(|this, _: &NewMail, window, cx| this.compose(None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &ManageAccounts, window, cx| this.manage_accounts(window, cx)))
            .on_action(cx.listener(|this, _: &AddAccount, window, cx| this.edit_account(None, window, cx)))
            .on_action(cx.listener(|this, _: &EditRules, window, cx| this.edit_rules(this.selected.0, window, cx)))
            .on_action(cx.listener(|_, _: &AboutApp, window, cx| about_dialog::open(window, cx)))
            .when(self.view == View::Mail, |this| {
                this.on_action(cx.listener(|this, _: &DeleteMail, window, cx| this.act(Act::Delete, window, cx)))
                    .on_action(cx.listener(|this, _: &ArchiveMail, window, cx| this.act(Act::Archive, window, cx)))
                    .on_action(cx.listener(|this, _: &SelectAllMail, _, cx| this.pick_all(cx)))
                    .on_action(cx.listener(|this, _: &NextMail, _, cx| this.step(1, false, cx)))
                    .on_action(cx.listener(|this, _: &PreviousMail, _, cx| this.step(-1, false, cx)))
                    .on_action(cx.listener(|this, _: &GrowDown, _, cx| this.step(1, true, cx)))
                    .on_action(cx.listener(|this, _: &GrowUp, _, cx| this.step(-1, true, cx)))
                    .on_action(cx.listener(|this, _: &FirstMail, _, cx| this.step(isize::MIN, false, cx)))
                    .on_action(cx.listener(|this, _: &LastMail, _, cx| this.step(isize::MAX, false, cx)))
                    .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_tab(this.tab, cx)))
                    .on_action(cx.listener(|this, _: &NextTab, _, cx| this.step_tab(true, cx)))
                    .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.step_tab(false, cx)))
            })
            .when(matches!(window.window_decorations(), Decorations::Client { .. }), |this| this.child(TitleBar::new()))
            .child(
                // A line under the title bar, wall to wall.
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.app_rail(cx))
                    .child(match self.on_rail(self.selected.0) {
                        false => {
                            let text = "No account has a tab turned on. Turn them on in Accounts, on the cog's menu.";
                            placeholder(IconName::CircleUser, text, cx.theme().muted_foreground).into_any_element()
                        }
                        true => v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.view_tabs(cx))
                            .child(self.toolbar(window, cx))
                            .children(self.banner.clone().map(|text| {
                                div()
                                    .px_3()
                                    .py_1p5()
                                    .text_xs()
                                    .bg(cx.theme().muted)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(text)
                            }))
                            .child({
                                let (_, x, y) = self.entering;
                                let panes = div().relative().size_full().child(self.panes(window, cx));
                                div().flex_1().min_h_0().overflow_hidden().child(self.animated(
                                    "entering",
                                    panes,
                                    cx,
                                    move |panes, delta| {
                                        let rest = 1. - delta;
                                        panes.opacity(0.3 + 0.7 * delta).left(px(x * rest)).top(px(y * rest))
                                    },
                                ))
                            })
                            .into_any_element(),
                    }),
            )
    }
}

struct Notice(SharedString);

impl Render for Notice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_5()
            .gap_4()
            .justify_between()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().text_sm().child(self.0.clone()))
            .child(
                h_flex()
                    .justify_end()
                    .child(Button::new("quit").primary().label("Quit").on_click(|_, _, cx| cx.quit())),
            )
    }
}

// Provider logos over GPUI Kit's icons.
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match account_dialog::LOGOS.iter().find(|(name, _)| *name == path) {
            Some((_, bytes)) => Ok(Some(std::borrow::Cow::Borrowed(bytes))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}

fn notice(problem: String) {
    eprintln!("{problem}");
    gpui_kit::application().with_assets(AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("Sirona Mail".into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(460.), px(150.)), cx))),
            app_id: Some("sironamail".into()),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            restyle(Appearance::System, window, cx);
            cx.new(|_| Notice(problem.into()))
        })
        .expect("the notice window opens");
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

// Samples when the profile has no accounts.
fn start_accounts(
    profile: &Profile,
    vault: Arc<Vault>,
) -> (Engine, Events, Vec<Account>, Vec<AccountConfig>, Option<String>) {
    let configs = sm_engine::load_accounts(profile);
    let store = match &configs {
        Ok(configs) if !configs.is_empty() => {
            sm_engine::open_store(profile).map_err(|error| eprintln!("local store unavailable: {error}")).ok()
        }
        _ => None,
    };
    let (mut engine, events) = Engine::new(store, vault).expect("the engine starts");
    engine.keep_attachments_in(profile.file("attachments"));
    let (accounts, configs, banner) = match configs {
        Ok(configs) if !configs.is_empty() => {
            let accounts = configs
                .iter()
                .map(|config| {
                    engine.add_account(config);
                    Account {
                        name: config.name.clone(),
                        address: config.address.clone(),
                        color: config.color,
                        icon: config.icon.clone(),
                        folders: Vec::new(),
                    }
                })
                .collect();
            (accounts, configs, None)
        }
        Ok(_) => {
            let banner = "Sample accounts. Add your own with + in the side bar.".into();
            (mock::start(&mut engine), Vec::new(), Some(banner))
        }
        Err(error) => (mock::start(&mut engine), Vec::new(), Some(format!("Sample accounts: {error}"))),
    };
    (engine, events, accounts, configs, banner)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let profile = match Profile::open(&args) {
        Ok(profile) => Arc::new(profile),
        Err(_) if sm_engine::knock(&args) => return,
        Err(problem) => return notice(problem),
    };
    let (door, link) = (profile.listen(), args.iter().find(|arg| respond::mailto(arg).is_some()).cloned());
    let (vault, opened) = Vault::open(profile.file("secrets.toml"), profile.id(), Box::new(SystemKeys));
    let vault = Arc::new(vault);
    let settings = sm_engine::load_settings(&profile);
    sm_html::keep_pictures_in(profile.file("pictures"));
    account_icon::keep_pictures_in(profile.file("icons"));
    let words = profile.file("words.txt");
    let (engine, events, accounts, configs, banner) = start_accounts(&profile, vault.clone());
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_global(spelling::Speller::start(words));
        cx.set_global(badge::Badge::start());
        let icon = include_bytes!("../../../assets/icons/sirona-mail-64.png");
        cx.set_global(gpui_kit::component::AlertIcon(ImageSource::Image(Arc::new(Image::from_bytes(
            ImageFormat::Png,
            icon.to_vec(),
        )))));
        let window_icon = image::load_from_memory_with_format(icon, image::ImageFormat::Png)
            .ok()
            .map(|icon| Arc::new(icon.into_rgba8()));
        cx.set_global(gpui_look::frame::AppWindow { app_id: "sironamail".into(), icon: window_icon.clone() });
        gpui_look::dialogs::window::bind_keys(cx);
        if desktop_look::theme::button_order() != desktop_look::theme::ButtonOrder::MainLast {
            cx.set_global(gpui_kit::component::dialog::MainButtonFirst);
        }
        cx.bind_keys([
            KeyBinding::new(secondary!("c"), html_view::Copy, Some("Message")),
            KeyBinding::new(secondary!("a"), html_view::SelectAll, Some("Message")),
            KeyBinding::new(secondary!("k"), FocusSearch, None),
            KeyBinding::new(secondary!("n"), NewMail, None),
            KeyBinding::new(secondary!(","), OpenSettings, None),
            KeyBinding::new(secondary!("w"), CloseTab, None),
            KeyBinding::new("delete", DeleteMail, Some("MessageList")),
            KeyBinding::new("backspace", DeleteMail, Some("MessageList")),
            KeyBinding::new("e", ArchiveMail, Some("MessageList")),
            KeyBinding::new(secondary!("a"), SelectAllMail, Some("MessageList")),
            KeyBinding::new("down", NextMail, Some("MessageList")),
            KeyBinding::new("up", PreviousMail, Some("MessageList")),
            KeyBinding::new("shift-down", GrowDown, Some("MessageList")),
            KeyBinding::new("shift-up", GrowUp, Some("MessageList")),
            KeyBinding::new("home", FirstMail, Some("MessageList")),
            KeyBinding::new("end", LastMail, Some("MessageList")),
            KeyBinding::new("delete", DeleteMail, Some("Message")),
            KeyBinding::new("e", ArchiveMail, Some("Message")),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
            KeyBinding::new(secondary!("enter"), composer::SendMail, Some("Composer")),
            // After the input's own Ctrl+Enter, so this one wins.
            KeyBinding::new(secondary!("enter"), composer::SendMail, Some("Composer > Input")),
        ]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let (bounds, display_id) = window_place::load(&profile, cx)
            .unwrap_or_else(|| (WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx)), None));
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("Sirona Mail".into()), ..Default::default() }),
            window_bounds: Some(bounds),
            display_id,
            window_min_size: Some(size(px(800.), px(500.))),
            app_id: Some("sironamail".into()),
            icon: window_icon,
            ..Default::default()
        };
        let (window, main) = gpui_kit::open_window(options, cx, |window, cx| {
            let start = Start { engine, accounts, configs, events, banner, settings, profile, vault, opened };
            cx.new(|cx| MailWindow::new(start, window, cx))
        })
        .expect("the main window opens");
        if let Some(link) = link {
            let _ = window.update(cx, |_, window, cx| main.update(cx, |mail, cx| mail.open_link(&link, window, cx)));
        }
        if let Some(door) = door {
            mailto::listen(door, window, main.downgrade(), cx);
        }
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn matches_every_word_in_any_field_ignoring_case() {
        assert!(super::matches("lisbon TRIP", &["Trip to Lisbon", ""]));
        assert!(super::matches("árvíz", &["ÁRVÍZTŰRŐ tükörfúrógép"]));
        assert!(super::matches("ada example", &["Ada Weber", "ada@example.com"]));
        assert!(!super::matches("ada lisbon", &["Ada Weber", "ada@example.com"]));
        assert!(super::matches("", &["anything"]));
    }

    #[test]
    fn shortens_large_counts() {
        let shown = [7, 999, 1000, 1099, 8831, 9999, 12_345, 999_999, 2_500_000].map(super::compact);
        assert_eq!(shown, ["7", "999", "1k", "1k", "8.8k", "9.9k", "12k", "999k", "2M"]);
    }
}
