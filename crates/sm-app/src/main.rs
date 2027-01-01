// Ctrl+digits pick accounts, so modules take Alt+digits (Ctrl on macOS, whose Cmd is the main key).
macro_rules! module {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("ctrl-", $key) } else { concat!("alt-", $key) }
    };
}

// GPUI takes `secondary-` only parsed for an OS: Cmd on macOS, Ctrl elsewhere.
macro_rules! secondary {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

mod about_dialog;
mod add_events_dialog;
mod ai;
mod ai_log;
mod categories_page;
mod chrome;
mod cleanup;
mod events;
mod folder_pane;
mod glide;
mod list;
mod reading;
use crate::html_view::HtmlHost;
use account_pages::AccountPage;
use sm_core::{conversations, dates, folder_tree, list_filter, respond, t, wide_search};
mod account_dialog;
mod account_icon;
mod account_manager;
mod account_pages;
mod attachments_view;
mod auto_reply_page;
mod badge;
mod calendar_dialog;
mod calendar_view;
mod composer;
mod contact_dialog;
mod directory;
mod event_dialog;
mod folder_actions;
mod html_view;
mod invitation;
mod list_changes;
mod mail_actions;
mod mailto;
mod menus;
mod ribbon;
mod rich_field;
use ribbon::Look;
mod message_tabs;
mod message_window;
mod mock;
mod new_mail;
mod notes_view;
mod outbox;
mod people_view;
mod preview_dialog;
mod printing;
mod profile_view;
mod receipts;
mod reminders;
mod rules;
mod search_row;
mod session;
mod settings_dialog;
mod share_dialog;
mod shared_dialog;
mod shortcuts_dialog;
mod signatures_page;
mod snooze;
mod spelling;
mod task_dialog;
mod tasks_view;
mod time_dialog;
mod tray;
mod unsubscribe;
mod updates;
mod viewer;
mod web;
mod window_place;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use chrono::NaiveDate;
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt, Theme, TitleBar, VirtualListScrollHandle,
    WindowExt, h_flex, h_resizable, resizable_panel, v_flex, v_resizable,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::Main;
use sm_core::{
    Account, AutoReply, Calendar, CalendarEvent, Contact, Folder, FolderRole, Identity, Mailbox, MessageBody,
    MessageSummary, Respond,
};
use sm_engine::{
    AccountConfig, Appearance, Command, Engine, Event, Events, Opened, Profile, ReadingPane, Settings, Sort,
    SystemKeys, ToolbarStyle, Vault,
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
    // Invitations by address and UID: the answer given, and whether the server has it.
    answers: HashMap<(String, String), (Option<sm_core::Reply>, bool)>,
    // The same, as the calendar tells them, and the mail last asked about.
    standings: HashMap<(String, String), sm_core::Standing>,
    standing_of: Option<html_view::BodyKey>,
    // Guests' replies already handed to the calendar.
    replies_taken: HashSet<String>,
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
    // Group headings folded away in the list.
    folded_groups: HashSet<SharedString>,
    bodies: HashMap<(usize, String, String), MessageBody>,
    ai_note: Option<ai::AiNote>,
    translations: std::collections::HashMap<html_view::BodyKey, ai::Translation>,
    wanted: HashMap<attachments_view::AttachmentKey, attachments_view::Want>,
    // Attachments on disk, ready to be dragged out.
    fetched: HashMap<attachments_view::AttachmentKey, std::path::PathBuf>,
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
    // An attachment shown over its mail's body.
    attachment_pane: Option<attachments_view::Pane>,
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
    span: dates::Span,
    // The side pane's month when moved away from the shown one.
    mini: Option<NaiveDate>,
    hidden: Vec<String>,
    grid: ScrollHandle,
    // Where an event dragged on the week grid would go; true in the all-day row.
    dragged: Option<(i64, i64, bool)>,
    // The event card open: opened on click, so a press can start a drag instead.
    card: Option<SharedString>,
    calendars: HashMap<usize, Vec<Calendar>>,
    events: HashMap<(usize, i64, i64), Vec<CalendarEvent>>,
    contacts: HashMap<usize, Vec<Contact>>,
    // The address book shown; all when none.
    book: Option<String>,
    tasks_shown: bool,
    directory: directory::Directory,
    // The event dialog waiting for free/busy times.
    free_busy_for: Option<WeakEntity<event_dialog::EventDialog>>,
    tasks: HashMap<usize, Result<sm_core::Tasks, String>>,
    // The task list shown; the first when none.
    task_list: Option<String>,
    new_task: Entity<InputState>,
    menu_bar: Entity<gpui_kit::component::menu::AppMenuBar>,
    // The ribbon's open tab, Home first.
    ribbon_tab: usize,
    // The collapsed ribbon shown for a while.
    ribbon_peek: bool,
    // The ribbon's row by (module, tab, look), and the room it has; measured as drawn.
    // The toolbar's and ribbon's buttons as last drawn, by view, tab, look and place, and the room they have.
    bar_widths: ribbon::Widths,
    bar_room: Rc<Cell<Option<Pixels>>>,
    ribbon_scroll: Pixels,
    notes: HashMap<usize, Result<Vec<sm_core::Note>, String>>,
    // The note open: its id, empty for a new one.
    note: Option<String>,
    note_editor: Entity<gpui_kit::component::input::TextareaState>,
    note_typing: Option<Task<()>>,
    // A new note sent, its id not yet back.
    note_sending: bool,
    // Contact pictures by card id and by address, lowercase.
    photos: HashMap<String, Arc<Image>>,
    contact: Option<String>,
    contact_scroll: VirtualListScrollHandle,
    folder_pane: bool,
    // With the reading pane off: the opened mail over the list.
    reading_open: bool,
    banner: Option<SharedString>,
    search: [Entity<InputState>; VIEWS.len()],
    query: [String; VIEWS.len()],
    found: Option<wide_search::Search>,
    scope: wide_search::Scope,
    // The search row, by module.
    search_open: [bool; VIEWS.len()],
    // All inboxes in one list.
    typing: Option<Task<()>>,
    settings: Settings,
    marking: Option<Task<()>>,
    settings_page: usize,
    account_page: AccountPage,
    // Content coming in: count, from how far left, for how long.
    entering: (usize, f32, std::time::Duration),
    // The last mail drawn whole, kept up while the next one lays out.
    last_read: RefCell<Option<(String, MessageSummary)>>,
    holding: Cell<Option<std::time::Instant>>,
    // Writing tabs of the accounts not shown, by address; drafts to open again; accounts entered since the start.
    parked: HashMap<String, Vec<session::Tab>>,
    reopen: Vec<sm_core::respond::Draft>,
    reopen_tab: Option<usize>,
    reopened: HashSet<String>,
    header_wide: Rc<Cell<bool>>,
    rail_glide: Rc<glide::Glide>,
    // The account list's highlighted row while open, its focus, and when a click outside shut it.
    switcher: Option<usize>,
    switcher_focus: FocusHandle,
    switcher_shut: Cell<Option<std::time::Instant>>,
    placed: usize,
    password: Entity<InputState>,
    // The form is shared by all accounts: the account the password was typed for.
    typed_for: usize,
    // Composers by number, as engine answers carry it.
    // Each in its window, or in a tab when none.
    composers: HashMap<u64, (Option<AnyWindowHandle>, WeakEntity<composer::Composer>)>,
    composed: u64,
    // Mail waiting for Undo or its time, and what is on its way by send number.
    outbox: sm_core::outbox::Outbox,
    collected: sm_core::collected::Collected,
    going: HashMap<u64, i64>,
    profile: Arc<Profile>,
    vault: Arc<Vault>,
    // Receives answers of dialogs opened over other windows.
    home: Main,
    // Gmail send-as identities per account.
    identities: HashMap<usize, Vec<Identity>>,
    // Last auto-reply answer, numbered so dialogs spot new ones.
    auto_replies: HashMap<usize, (u64, Result<AutoReply, String>)>,
    storages: HashMap<usize, Result<sm_core::Storage, String>>,
    // The last answer per account, numbered.
    signature_saves: HashMap<usize, (u64, Result<(), String>)>,
    signatures: signatures_page::Kept,
    categories: HashMap<usize, Result<Option<Vec<sm_core::Category>>, String>>,
    category_saves: HashMap<usize, (u64, Result<(), String>)>,
    own_categories: categories_page::Kept,
    shared_found: HashMap<usize, (u64, Result<Vec<sm_core::SharedMailbox>, String>)>,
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

const VIEWS: [(View, IconName, &str); 5] = [
    (View::Mail, IconName::Mail, "Mail"),
    (View::Calendar, IconName::Calendar, "Calendar"),
    (View::People, IconName::Users, "Contacts"),
    (View::Tasks, IconName::ListTodo, "Tasks"),
    (View::Notes, IconName::StickyNote, "Notes"),
];

// The tab's name in the app's language; VIEWS keeps the English one.
pub fn view_title(view: View) -> String {
    match view {
        View::Mail => t!("app.view.mail"),
        View::Calendar => t!("app.view.calendar"),
        View::People => t!("app.view.contacts"),
        View::Tasks => t!("app.view.tasks"),
        View::Notes => t!("app.view.notes"),
    }
}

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
        CloseSearch,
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
        OpenAccountSettings,
        EditRules,
        AboutApp,
        ShowShortcuts,
        ShowMail,
        ShowCalendar,
        ShowContacts,
        ReplyMail,
        ReplyAllMail,
        ForwardMail,
        CalendarBack,
        CalendarForward,
        CalendarToday,
        AccountSwitcher,
        SwitcherUp,
        SwitcherDown,
        SwitcherPick,
        SwitcherClose
    ]
);

// The nth account on the rail, Ctrl+1…9.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = sironamail, no_json)]
pub struct ShowAccount(usize);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = sironamail, no_json)]
pub struct ShowSpan(usize);

fn compact(count: u32) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..10_000 if !(count / 100).is_multiple_of(10) => format!("{}.{}k", count / 1000, count / 100 % 10),
        1000..1_000_000 => format!("{}k", count / 1000),
        _ => format!("{}M", count / 1_000_000),
    }
}

// The theme is shared by every window, and so is its text size.
static TEXT_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

// The app's surfaces, as the theme was last styled.
pub struct Surfaces(pub sm_core::palette::Surfaces);

impl Global for Surfaces {}

impl Surfaces {
    pub fn get(cx: &App) -> sm_core::palette::Surfaces {
        cx.try_global::<Self>()
            .map_or_else(|| sm_core::palette::Surfaces::fallback(cx.theme().is_dark()), |look| look.0)
    }
}

pub fn hsla_of(value: u32) -> Hsla {
    Hsla::from(rgb(value))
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
    // Content, panel and chrome, from the desktop's base, text and accent.
    let look = sm_core::palette::Surfaces::new(palette.view, palette.text, palette.selection, dark);
    cx.set_global(Surfaces(look));
    Theme::update(cx, |kit| {
        let scale = TEXT_SCALE.load(std::sync::atomic::Ordering::Relaxed).clamp(50, 200) as f32 / 100.;
        kit.font_size *= scale;
        let color = |value: u32| Hsla::from(rgb(value));
        let kit = &mut kit.colors;
        kit.background = color(look.content);
        kit.foreground = color(look.text);
        kit.border = color(look.border);
        kit.muted = color(look.panel);
        kit.muted_foreground = color(look.text_secondary);
        kit.link = color(look.accent_text);
        kit.sidebar = color(look.content);
        kit.sidebar_foreground = color(look.text);
        kit.sidebar_border = color(look.border);
        kit.sidebar_accent = color(look.selection(look.content));
        kit.list_active = color(look.selection(look.content));
        kit.list_hover = color(look.hover(look.content));
        kit.tab_bar_segmented = color(list.header);
        kit.title_bar = color(look.chrome);
    });
    cx.refresh_windows();
    // Qt draws its controls for the look now.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    gpui_look::draw_toolkit_controls(window, cx);
}

// Shows only when loading takes a while: a quick load goes straight to the content.
fn loading(id: &'static str, icon: IconName, text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    placeholder(icon, text, color)
        .with_animation(id, Animation::new(std::time::Duration::from_millis(700)), |note, t| {
            note.opacity(((t - 0.55) / 0.45).clamp(0., 1.))
        })
        .into_any_element()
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
        cx.defer_in(window, |this, window, cx| {
            this.check_updates(window, cx);
            // Their pictures show beside their mail.
            (0..this.accounts.len()).for_each(|at| this.engine.send(at, Command::Contacts));
        });
        let Start { engine, accounts, configs, mut events, banner, settings, profile, vault, opened } = start;
        let settings = settings.unwrap_or_else(|problem| {
            window.defer(cx, move |window, cx| window.push_notification(Notification::error(problem), cx));
            Settings::default()
        });
        dates::set_first_day(settings.first_day);
        sm_core::l10n::set_language(settings.language.as_deref());
        viewer::relabel();
        match opened {
            Opened::Locked => {
                let vault = vault.clone();
                window.defer(cx, move |window, cx| {
                    profile_view::ask(profile_view::Ask::Unlock, vault, window, cx, |_, _| {})
                })
            }
            Opened::Reset => window.defer(cx, |window, cx| {
                let note = Notification::warning(t!("app.signins_reset")).autohide(false);
                window.push_notification(note, cx)
            }),
            Opened::Open => {}
        }
        TEXT_SCALE.store(settings.text_scale, std::sync::atomic::Ordering::Relaxed);
        cx.set_global(Self::toolbar_layout(&settings));
        restyle(settings.appearance, window, cx);
        // Once the window's root exists.
        let look = settings.clone();
        window.defer(cx, move |window, cx| Self::set_backdrop(&look, window, cx));
        let password =
            cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(t!("app.password.placeholder")));
        let search = VIEWS.map(|(view, ..)| cx.new(|cx| InputState::new(window, cx).placeholder(search_hint(view))));
        let mut subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| restyle(this.settings.appearance, window, cx)),
            cx.observe_window_bounds(window, |this, window, cx| this.keep_place(window, cx)),
            cx.subscribe_in(&password, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.sign_in(window, cx),
                InputEvent::Change => this.typed_for = this.selected.0,
                _ => {}
            }),
        ];
        let new_task = cx.new(|cx| InputState::new(window, cx).placeholder(t!("app.task.add.placeholder")));
        subscriptions.push(cx.subscribe_in(&new_task, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.task_entered(window, cx);
            }
        }));
        let note_editor = cx.new(|cx| gpui_kit::component::input::TextareaState::new(window, cx));
        subscriptions.push(cx.subscribe_in(&note_editor, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.note_typed(cx);
            }
        }));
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
        let menu_bar = menus::menu_bar(cx.weak_entity(), focus.clone(), cx);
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
            week: {
                let span = resume.as_ref().map(|place| place.span).unwrap_or_default();
                span.first(
                    resume.as_ref().and_then(|place| place.week).unwrap_or_else(|| chrono::Local::now().date_naive()),
                )
            },
            span: resume.as_ref().map(|place| place.span).unwrap_or_default(),
            mini: None,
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
            standings: HashMap::new(),
            standing_of: None,
            replies_taken: HashSet::new(),
            _reminders: Self::start_reminders(window, cx),
            collapsed: HashSet::new(),
            selected: (account, Vec::new()),
            messages: HashMap::new(),
            changes: None,
            heights: Rc::default(),
            scroll_to: Cell::default(),
            folded: None,
            folded_groups: HashSet::new(),
            bodies: HashMap::new(),
            ai_note: None,
            translations: Default::default(),
            wanted: HashMap::new(),
            fetched: HashMap::new(),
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
            attachment_pane: None,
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
            photos: HashMap::new(),
            book: None,
            tasks_shown: false,
            free_busy_for: None,
            directory: Default::default(),
            tasks: HashMap::new(),
            task_list: None,
            new_task,
            menu_bar,
            ribbon_tab: 0,
            ribbon_peek: false,
            bar_widths: Rc::default(),
            bar_room: Rc::default(),
            ribbon_scroll: px(0.),
            notes: HashMap::new(),
            note: None,
            note_editor,
            note_typing: None,
            note_sending: false,
            contact_scroll: VirtualListScrollHandle::new(),
            folder_pane: true,
            reading_open: false,
            banner: banner.map(Into::into),
            search,
            query: Default::default(),
            found: None,
            scope: wide_search::Scope::Folder,
            search_open: [false; VIEWS.len()],
            typing: None,
            settings,
            marking: None,
            settings_page: 0,
            account_page: AccountPage::Account,
            entering: (0, 0., glide::VIEW),
            last_read: RefCell::default(),
            holding: Cell::default(),
            parked: HashMap::new(),
            reopen: Vec::new(),
            reopen_tab: None,
            reopened: HashSet::new(),
            header_wide: Rc::default(),
            rail_glide: glide::Glide::new(glide::MARK),
            switcher: None,
            switcher_focus: cx.focus_handle(),
            switcher_shut: Cell::new(None),
            placed: 0,
            password,
            typed_for: 0,
            composers: HashMap::new(),
            composed: 0,
            outbox: sm_engine::load_state(&profile, outbox::OUTBOX),
            signatures: sm_engine::load_state(&profile, signatures_page::SIGNATURES),
            own_categories: sm_engine::load_state(&profile, categories_page::CATEGORIES),
            categories: HashMap::new(),
            category_saves: HashMap::new(),
            collected: sm_engine::load_state(&profile, outbox::COLLECTED),
            going: HashMap::new(),
            profile,
            vault,
            home: Main::of(window),
            identities: HashMap::new(),
            auto_replies: HashMap::new(),
            storages: HashMap::new(),
            signature_saves: HashMap::new(),
            shared_found: HashMap::new(),
            rules: HashMap::new(),
            _subscriptions: subscriptions,
            _events: events,
        }
    }

    // Accounts changed: restart from the profile in this window.
    fn reload(&mut self, forget: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.save_session(cx);
        let (engine, events, accounts, configs, banner) = start_accounts(&self.profile, self.vault.clone());
        let (profile, vault) = (self.profile.clone(), self.vault.clone());
        let settings = Ok(self.settings.clone());
        let start = Start { engine, accounts, configs, events, banner, settings, profile, vault, opened: Opened::Open };
        let old = std::mem::replace(self, MailWindow::new(start, window, cx));
        (self.composers, self.composed) = (old.composers, old.composed);
        (self.settings_page, self.account_page) = (old.settings_page, old.account_page);
        (self.reminded, self.reminder_snoozes) = (old.reminded, old.reminder_snoozes);
        (self.outbox, self.going, self.collected) = (old.outbox, old.going, old.collected);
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
    // What the server calls the mailbox's own address, else the one it was added with.
    pub(crate) fn main_address(&self, index: usize) -> String {
        let main = self.identities.get(&index).and_then(|found| found.iter().find(|identity| identity.default));
        main.map(|identity| identity.address.clone())
            .unwrap_or_else(|| self.accounts.get(index).map(|account| account.address.clone()).unwrap_or_default())
    }

    pub(crate) fn config_of(&self, index: usize) -> Option<&AccountConfig> {
        let address = &self.accounts.get(index)?.address;
        self.configs.iter().find(|config| &config.address == address)
    }

    // The account whose sign-in opens this one: itself unless it is a shared mailbox.
    pub(crate) fn owner_of(&self, index: usize) -> usize {
        self.config_of(index).and_then(|config| self.account_of(config.owner.as_deref()?)).unwrap_or(index)
    }

    // The owner first, then the shared mailboxes it opens.
    pub(crate) fn family(&self, index: usize) -> Vec<usize> {
        let owner = self.owner_of(index);
        let shared = (0..self.accounts.len()).filter(|member| *member != owner && self.owner_of(*member) == owner);
        std::iter::once(owner).chain(shared).collect()
    }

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

    // The server refused a module: off, and its switch greyed out until the account is edited.
    fn unoffered(&mut self, account: usize, module: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(address) = self.accounts.get(account).map(|account| account.address.clone()) else { return };
        let Some(at) = self.configs.iter().position(|config| config.address == address) else { return };
        if self.configs[at].unoffered.iter().any(|off| off == module) {
            return;
        }
        let mut config = self.configs[at].clone();
        config.unoffered.push(module.into());
        match module {
            "notes" => config.notes = false,
            _ => config.tasks = false,
        }
        let saved = sm_engine::put_account(&self.profile, &config).map(|()| self.configs[at] = config);
        let text = match module {
            "notes" => t!("app.unoffered.notes", account = address),
            _ => t!("app.unoffered.tasks", account = address),
        };
        window.push_notification(Notification::info(text), cx);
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

    // Sent, whose own replies join the open folder's conversations.
    fn sent_beside(&self, account: usize, open: &str) -> Option<String> {
        let sent = folder_tree::with_role(&self.accounts.get(account)?.folders, FolderRole::Sent)?;
        (self.threaded() && sent.id != open).then(|| sent.id.clone())
    }

    fn select(&mut self, key: FolderKey, cx: &mut Context<Self>) {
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
        self.reading_open = false;
        (self.selection, self.anchor) = (Vec::new(), None);
        self.selected = key;
        self.search_mail(cx);
    }

    fn show_badge(&self, cx: &App) {
        let unread = badge::unread(&self.accounts);
        cx.global::<badge::Badge>().show(if self.settings.unread_badge { unread } else { 0 });
        cx.global::<tray::Tray>().show(Self::tray_tip(unread));
    }

    fn tray_tip(unread: u32) -> String {
        match unread {
            0 => t!("tray.no_unread"),
            count => t!("tray.unread", count = count),
        }
    }

    pub fn change_settings(&mut self, window: &mut Window, cx: &mut Context<Self>, edit: impl FnOnce(&mut Settings)) {
        let toolbar = Self::toolbar_layout(&self.settings);
        let (appearance, first_day, scale, language) = (
            self.settings.appearance,
            self.settings.first_day,
            self.settings.text_scale,
            self.settings.language.clone(),
        );
        let (tray, autostart, hour) = (self.settings.tray, self.settings.autostart, self.hour_px());
        edit(&mut self.settings);
        // The same time of day stays at the top when the time scale changes.
        let offset = self.grid.offset();
        self.grid.set_offset(point(offset.x, offset.y * (self.hour_px() / hour)));
        if self.settings.tray != tray {
            let tip = Self::tray_tip(badge::unread(&self.accounts));
            cx.global_mut::<tray::Tray>().set(self.settings.tray, tip);
        }
        if self.settings.autostart != autostart {
            let set = match (dirs::config_dir(), std::env::current_exe()) {
                (Some(config), Ok(exe)) => {
                    sm_core::autostart::set(&config.join("autostart"), &exe, self.settings.autostart)
                }
                (_, Err(error)) => Err(error),
                (None, _) => Err(std::io::Error::other("no config folder")),
            };
            if let Err(error) = set {
                window.push_notification(Notification::error(t!("settings.autostart.failed", reason = error)), cx);
            }
        }
        TEXT_SCALE.store(self.settings.text_scale, std::sync::atomic::Ordering::Relaxed);
        if self.settings.appearance != appearance || self.settings.text_scale != scale {
            restyle(self.settings.appearance, window, cx);
        }
        if self.settings.language != language {
            sm_core::l10n::set_language(self.settings.language.as_deref());
            _ = cx.global::<spelling::Speller>().reload();
            viewer::relabel();
            self.bar_widths.borrow_mut().clear();
            self.relabel(window, cx);
        }
        self.show_badge(cx);
        if Self::toolbar_layout(&self.settings) != toolbar {
            cx.set_global(Self::toolbar_layout(&self.settings));
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            gpui_look::draw_toolkit_controls(window, cx);
        }
        if self.settings.first_day != first_day {
            dates::set_first_day(self.settings.first_day);
            self.set_span(self.span, cx);
        }
        Self::set_backdrop(&self.settings, window, cx);
        if let Err(problem) = sm_engine::save_settings(&self.profile, &self.settings) {
            window.push_notification(Notification::error(problem), cx);
        }
        self.schedule_read(cx);
        cx.notify();
    }

    // Inputs made at start keep their hint text until told the new language.
    fn relabel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for ((view, ..), search) in VIEWS.iter().zip(&self.search) {
            search.update(cx, |input, cx| input.set_placeholder(search_hint(*view), window, cx));
        }
        self.password.update(cx, |input, cx| input.set_placeholder(t!("app.password.placeholder"), window, cx));
        self.new_task.update(cx, |input, cx| input.set_placeholder(t!("app.task.add.placeholder"), window, cx));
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
        let found = self.found.as_mut().and_then(|found| found.list_mut(account, folder));
        let lists = self.messages.get_mut(&(account, folder.to_string())).into_iter().chain(found);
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

    fn switch(&mut self, account: usize, cx: &mut Context<Self>) {
        if account == self.selected.0 || account >= self.accounts.len() {
            return;
        }
        self.keep_note(cx);
        self.note = None;
        self.entering = (self.entering.0 + 1, 0., glide::LIST);
        self.resume = None;
        self.book = None;
        self.task_list = None;
        self.places.insert(self.selected.0, self.place_here(cx));
        let place = self.places.get(&account).cloned().unwrap_or_default();
        let view = place.view.filter(|view| self.offers(account, *view));
        self.enter(account, place, cx);
        let first = VIEWS.into_iter().map(|(view, ..)| view).find(|view| self.offers(account, *view));
        if let Some(view) = view.or_else(|| first.filter(|_| !self.offers(account, self.view))) {
            self.show(view, cx);
        }
    }

    fn place_here(&self, cx: &App) -> Place {
        let (y, mut tabs) = (self.html.top, self.tabs.clone());
        let reading = match self.tab.checked_sub(1).and_then(|at| tabs.get_mut(at)) {
            Some(tab) => {
                tab.reading = y;
                self.preview_reading
            }
            None => y,
        };
        // Attachment and writing tabs aren't kept: the tab after them moves down.
        let passing = |tab: &session::Tab| tab.attachment.is_some() || tab.writing.is_some();
        let tab = match self.tab.checked_sub(1).and_then(|at| tabs.get(at)) {
            Some(tab) if passing(tab) => 0,
            _ => self.tab - tabs[..self.tab.saturating_sub(1)].iter().filter(|tab| passing(tab)).count(),
        };
        let drafts = tabs.iter().filter_map(|tab| tab.writing.as_ref()).map(|composer| composer.read(cx).as_draft(cx));
        let drafts = drafts.collect();
        let draft = self.tab.checked_sub(1).filter(|at| tabs.get(*at).is_some_and(|tab| tab.writing.is_some()));
        let draft = draft.map(|at| tabs[..at].iter().filter(|tab| tab.writing.is_some()).count());
        tabs.retain(|tab| !passing(tab));
        Place {
            drafts,
            draft,
            view: Some(self.view),
            folder: self.current().map(|folder| folder.id.clone()),
            message: self.message.clone(),
            list: f32::from(self.list_scroll.offset().y),
            reading,
            tabs,
            tab,
            week: Some(self.week),
            span: self.span,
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
        // Messages being written wait with their account, and come back with it; after a restart from the session.
        let writing: Vec<session::Tab> = self.tabs.drain(..).filter(|tab| tab.writing.is_some()).collect();
        let left = self.accounts[self.selected.0].address.clone();
        self.parked.insert(left, writing);
        let address = self.accounts[account].address.clone();
        let writing = self.parked.remove(&address).unwrap_or_default();
        if self.reopened.insert(address) && writing.is_empty() {
            (self.reopen, self.reopen_tab) = (place.drafts.clone(), place.draft);
        }
        let open_writing = place.draft.filter(|at| *at < writing.len());
        self.tab = 0;
        self.select((account, path), cx);
        self.span = place.span;
        self.week = self.span.first(place.week.unwrap_or_else(|| chrono::Local::now().date_naive()));
        (self.contact, self.hidden) = (place.contact, place.hidden);
        self.list_scroll.set_offset(point(px(0.), px(place.list)));
        self.grid.set_offset(point(px(0.), px(place.grid.unwrap_or(-7.5 * self.hour_px()))));
        self.contact_scroll.set_offset(point(px(0.), px(place.contacts)));
        if let Some(id) = place.message {
            self.open(id, cx);
            self.html.restore.set(Some(place.reading));
        }
        (self.tabs, self.preview_reading) = (place.tabs, place.reading);
        let written_from = self.tabs.len() + 1;
        self.tabs.extend(writing);
        if let Some(at) = open_writing {
            self.tab = written_from + at;
        } else if let Some(tab) = place.tab.checked_sub(1).and_then(|at| self.tabs.get(at)) {
            let (folder, id, y) = (tab.folder.clone(), tab.id.clone(), tab.reading);
            self.tab = place.tab;
            self.want_body(&folder, &id);
            self.html.restore.set(Some(y));
            self.reveal_tab.set(true);
        }
        self.load(false);
    }

    fn save_session(&self, cx: &App) {
        let mut places = self.places.clone();
        // Folders never arrived: keep the place it opened with.
        places.insert(self.selected.0, self.resume.clone().unwrap_or_else(|| self.place_here(cx)));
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
            View::Tasks if again || !self.tasks.contains_key(&account) => self.engine.send(account, Command::Tasks),
            View::Notes if again || !self.notes.contains_key(&account) => self.engine.send(account, Command::Notes),
            _ => {}
        }
    }

    fn show_offered(&mut self, view: View, cx: &mut Context<Self>) {
        if self.offers(self.selected.0, view) || self.accounts.is_empty() {
            self.show(view, cx);
        }
    }

    fn respond_key(&mut self, respond: Respond, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == View::Mail {
            self.respond(respond, window, cx);
        }
    }

    // Back, forward, or today when none.
    fn step_calendar(&mut self, forward: Option<bool>, cx: &mut Context<Self>) {
        if self.view != View::Calendar {
            return;
        }
        let day = match forward {
            Some(forward) => self.span.step(self.week, forward),
            None => chrono::Local::now().date_naive(),
        };
        self.move_week(day, cx);
    }

    fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.keep_note(cx);
        if view != self.view {
            self.entering =
                (self.entering.0 + 1, if view as usize > self.view as usize { 6. } else { -6. }, glide::VIEW);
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

    fn move_week(&mut self, week: NaiveDate, cx: &mut Context<Self>) {
        self.week = self.span.first(week);
        self.mini = None;
        self.load(false);
        cx.notify();
    }

    fn respond(&mut self, respond: Respond, window: &mut Window, cx: &mut Context<Self>) {
        let Some((folder, message)) = self.shown() else { return };
        self.respond_to(respond, self.selected.0, &folder, &message, window, cx);
    }

    pub fn respond_to(
        &mut self,
        respond: Respond,
        account: usize,
        folder: &str,
        message: &MessageSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (account, folder.to_string(), message.id.clone());
        let Some(body) = self.bodies.get(&key) else { return };
        let draft = respond::draft(respond, folder, message, body, &self.own_addresses(account));
        let draft = respond::Draft { remote: self.remote_pictures(&key), ..draft };
        self.compose(Some(draft), window, cx);
    }

    pub(crate) fn own_addresses(&self, account: usize) -> Vec<String> {
        let senders = self.senders(account).into_iter().filter(|(of, _)| *of == account);
        senders.map(|(_, identity)| identity.address).collect()
    }

    // Shows in tab 0.
    fn open(&mut self, id: String, cx: &mut Context<Self>) {
        (self.selection, self.anchor) = (vec![id.clone()], Some(id.clone()));
        (self.folded, self.attachment_pane) = (None, None);
        let folder = self.current().map(|folder| folder.id.clone());
        let pinned =
            |tab: &session::Tab| Some(&tab.folder) == folder.as_ref() && tab.id == id && tab.attachment.is_none();
        if let Some(at) = self.tabs.iter().position(pinned) {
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
            (false, _) => self.html.restore.set(None),
            (true, true) => self.reveal(self.preview_reading, cx),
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
        // One password for the owner and the shared mailboxes it opens.
        for member in self.family(account) {
            self.engine.sign_in(member, secret.clone());
            self.retry(member, cx);
        }
    }

    // F9: every account checked now, the open folder listed again.
    fn send_receive(&mut self, cx: &mut Context<Self>) {
        for account in 0..self.accounts.len() {
            self.engine.send(account, Command::Refresh);
        }
        if let Some(folder) = self.current().map(|folder| folder.id.clone()) {
            self.engine.send(self.selected.0, Command::Messages(folder));
        }
        cx.notify();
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
}

impl MailWindow {
    fn panes(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = |pane: AnyElement| {
            resizable_panel().visible(self.folder_pane).size(px(260.)).size_range(px(180.)..px(420.)).child(pane)
        };
        let list = |pane: AnyElement| resizable_panel().size(px(380.)).size_range(px(280.)..px(640.)).child(pane);
        match self.view {
            View::Mail => {
                let folders = side(self.folder_pane(cx).into_any_element());
                match self.settings.reading_pane {
                    ReadingPane::Right => h_resizable("mail-panes")
                        .child(folders)
                        .child(list(self.message_list(window, cx).into_any_element()))
                        .child(resizable_panel().child(self.reading_pane(window, cx))),
                    ReadingPane::Bottom => {
                        let split = v_resizable("mail-bottom")
                            .child(
                                resizable_panel()
                                    .size(px(320.))
                                    .size_range(px(120.)..px(900.))
                                    .child(self.message_list(window, cx)),
                            )
                            .child(resizable_panel().child(self.reading_pane(window, cx)));
                        h_resizable("mail-panes-bottom").child(folders).child(resizable_panel().child(split))
                    }
                    ReadingPane::Off | ReadingPane::Popout => {
                        let over = self.settings.reading_pane == ReadingPane::Off && self.reading_open;
                        let content = match over && (self.shown().is_some() || self.writing().is_some()) {
                            true => self.fill_reader(window, cx),
                            false => self.message_list(window, cx).into_any_element(),
                        };
                        h_resizable("mail-panes-wide").child(folders).child(resizable_panel().child(content))
                    }
                }
            }
            View::Calendar => h_resizable("calendar-panes")
                .child(side(self.calendar_pane(cx).into_any_element()))
                .child(resizable_panel().child(self.week_view(cx)))
                .child(
                    resizable_panel()
                        .visible(self.tasks_shown)
                        .size(px(300.))
                        .size_range(px(220.)..px(480.))
                        .child(self.tasks_pane(cx)),
                ),
            View::People => h_resizable("people-panes")
                .child(side(self.people_pane(cx).into_any_element()))
                .child(list(self.contact_list(window, cx).into_any_element()))
                .child(resizable_panel().child(self.contact_card(cx))),
            View::Tasks => h_resizable("tasks-panes")
                .child(side(self.task_lists_pane(cx).into_any_element()))
                .child(resizable_panel().child(self.task_list_view(cx))),
            View::Notes => h_resizable("notes-panes")
                .child(list(self.notes_list(cx).into_any_element()))
                .child(resizable_panel().child(self.note_view(cx))),
        }
    }
}

impl Render for MailWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // An account's writing tabs from the last run, opened once a window is at hand; never as windows.
        let reopen = std::mem::take(&mut self.reopen);
        if !self.settings.compose_in_window && self.settings.reading_pane != ReadingPane::Popout {
            let (tab, from) = (self.tab, self.tabs.len() + 1);
            let count = reopen.len();
            // Each opened shows itself, which must not lose the place the mail was read to.
            let reading = self.html.restore.get();
            reopen.into_iter().for_each(|draft| self.compose(Some(draft), window, cx));
            self.html.restore.set(reading);
            self.tab = match self.reopen_tab.take().filter(|at| *at < count && self.tabs.len() + 1 >= from + count) {
                Some(at) => from + at,
                None => tab,
            };
        }
        self.sync_html(window, cx);
        self.ask_standing();
        #[cfg(target_os = "macos")]
        if window.is_window_active() {
            menus::show(self, cx);
        }
        let background = cx.theme().background;
        let menu_bar = self.settings.menu_bar && !cfg!(target_os = "macos");
        v_flex()
            .size_full()
            // See-through, only the rail shows the desktop: the rest paints its own.
            .when(Self::rail_tint(&self.settings).is_none(), |this| this.bg(background))
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.open_search(window, cx)))
            .on_action(cx.listener(|this, _: &NewMail, window, cx| this.compose(None, window, cx)))
            .on_action(cx.listener(|this, _: &ShowMail, _, cx| this.show_offered(View::Mail, cx)))
            .on_action(cx.listener(|this, _: &ShowCalendar, _, cx| this.show_offered(View::Calendar, cx)))
            .on_action(cx.listener(|this, _: &ShowContacts, _, cx| this.show_offered(View::People, cx)))
            .on_action(cx.listener(|this, _: &ReplyMail, window, cx| this.respond_key(Respond::Reply, window, cx)))
            .on_action(
                cx.listener(|this, _: &ReplyAllMail, window, cx| this.respond_key(Respond::ReplyAll, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ForwardMail, window, cx| this.respond_key(Respond::Forward, window, cx)))
            .on_action(cx.listener(|this, _: &CalendarBack, _, cx| this.step_calendar(Some(false), cx)))
            .on_action(cx.listener(|this, _: &CalendarForward, _, cx| this.step_calendar(Some(true), cx)))
            .on_action(cx.listener(|this, _: &CalendarToday, _, cx| this.step_calendar(None, cx)))
            .on_action(cx.listener(|this, span: &ShowSpan, _, cx| {
                if let (View::Calendar, Some(span)) = (this.view, dates::Span::ALL.get(span.0)) {
                    this.set_span(*span, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &ManageAccounts, window, cx| this.manage_accounts(window, cx)))
            .on_action(
                cx.listener(|this, ShowAccount(at): &ShowAccount, window, cx| this.pick_account(*at, window, cx)),
            )
            .on_action(cx.listener(|this, _: &AccountSwitcher, window, cx| this.toggle_switcher(window, cx)))
            .on_action(cx.listener(|this, _: &AddAccount, window, cx| this.edit_account(None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenAccountSettings, window, cx| {
                this.open_account_settings(this.selected.0, window, cx)
            }))
            .on_action(cx.listener(|this, _: &EditRules, window, cx| {
                this.open_account_page(this.selected.0, AccountPage::Rules, window, cx)
            }))
            .on_action(cx.listener(|_, _: &AboutApp, window, cx| about_dialog::open(window, cx)))
            .on_action(cx.listener(|this, menus::Run(command): &menus::Run, window, cx| this.run(*command, window, cx)))
            .on_action(cx.listener(|_, _: &ShowShortcuts, window, cx| shortcuts_dialog::open(window, cx)))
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
            .when(menu_bar, |this| {
                let bar = self.menu_bar.clone();
                this.on_key_down(move |event, window, cx| {
                    if bar.update(cx, |bar, cx| bar.open_by_key(&event.keystroke, window, cx)) {
                        cx.stop_propagation();
                    }
                })
            })
            .child(
                // A line under the title bar, wall to wall; the accounts over their modules, the menu bar beside them.
                v_flex().flex_1().min_h_0().border_t_1().border_color(cx.theme().border).child(
                    h_flex().flex_1().min_h_0().child(self.module_rail(cx)).child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(background)
                            .when(menu_bar, |this| {
                                this.child(div().px_1().bg(cx.theme().title_bar).child(self.menu_bar.clone()))
                            })
                            .child(match self.on_rail(self.selected.0) {
                                false => {
                                    let text = t!("app.no_tabs");
                                    placeholder(IconName::CircleUser, text, cx.theme().muted_foreground)
                                        .into_any_element()
                                }
                                true => v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .child(self.command_bar(cx))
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
                                        let (count, x, length) = self.entering;
                                        // Without the 6 px slide a deeper fade reads as a blink.
                                        let dim = if x == 0. { 0.85 } else { 0.4 };
                                        let panes = div().relative().size_full().child(self.panes(window, cx));
                                        let panes = match count == 0 || cx.reduce_motion() {
                                            true => panes.into_any_element(),
                                            false => panes
                                                .with_animation(
                                                    ("entering", count),
                                                    glide::animation(length),
                                                    move |panes, t| {
                                                        panes.opacity(dim + (1. - dim) * t).left(px(x * (1. - t)))
                                                    },
                                                )
                                                .into_any_element(),
                                        };
                                        div().flex_1().min_h_0().overflow_hidden().child(panes)
                                    })
                                    .into_any_element(),
                            }),
                    ),
                ),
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
                    .child(crate::ribbon::sized("quit").primary().label(t!("app.quit")).on_click(|_, _, cx| cx.quit())),
            )
    }
}

// Provider logos and file icons over GPUI Kit's icons.
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let media = path.strip_prefix("media/").and_then(|name| {
            file_viewer_gpui::media_view::ICONS.iter().find(|(icon, _)| *icon == name).map(|(_, bytes)| *bytes)
        });
        match account_dialog::LOGOS.iter().find(|(name, _)| *name == path).map(|(_, bytes)| *bytes).or(media) {
            Some(bytes) => Ok(Some(std::borrow::Cow::Borrowed(bytes))),
            None => match file_icons::load(path) {
                Some(svg) => Ok(Some(svg)),
                None => AllAssets.load(path),
            },
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}

fn notice(problem: String) {
    eprintln!("{problem}");
    sm_core::l10n::set_language(None);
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

fn search_hint(view: View) -> String {
    match view {
        View::Mail => t!("app.search.mail"),
        View::Calendar => t!("app.search.calendar"),
        View::People => t!("app.search.contacts"),
        View::Tasks => t!("app.search.tasks"),
        View::Notes => t!("app.search.notes"),
    }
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
            let banner = t!("app.samples.banner");
            (mock::start(&mut engine), Vec::new(), Some(banner))
        }
        Err(error) => (mock::start(&mut engine), Vec::new(), Some(t!("app.samples.failed", reason = error))),
    };
    (engine, events, accounts, configs, banner)
}

fn main() {
    // Chromium starts this program again for its own processes.
    gpui_web::run_subprocess();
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
    // Before the sample banner is worded.
    sm_core::l10n::set_language(settings.as_ref().ok().and_then(|settings| settings.language.as_deref()));
    sm_pictures::keep_in(profile.file("pictures"));
    viewer::init(profile.file("cache"));
    let chromium = profile.file("cache").join("chromium");
    account_icon::keep_pictures_in(profile.file("icons"));
    let words = profile.file("words.txt");
    let (engine, events, accounts, configs, banner) = start_accounts(&profile, vault.clone());
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_global(spelling::Speller::start(words));
        cx.set_global(badge::Badge::start());
        let (tray, tray_acts) = tray::Tray::new();
        cx.set_global(tray);
        let icon = include_bytes!("../../../assets/icons/sirona-mail-64.png");
        cx.set_global(gpui_kit::component::AlertIcon(ImageSource::Image(Arc::new(Image::from_bytes(
            ImageFormat::Png,
            icon.to_vec(),
        )))));
        let window_icon = image::load_from_memory_with_format(icon, image::ImageFormat::Png)
            .ok()
            .map(|icon| Arc::new(icon.into_rgba8()));
        cx.set_global(gpui_look::frame::AppWindow { app_id: "sironamail".into(), icon: window_icon.clone() });
        // Notifications name the app by this, not by the program's file.
        cx.set_app_identity("sironamail", "Sirona Mail");
        gpui_look::dialogs::window::bind_keys(cx);
        menus::init(cx);
        if desktop_look::theme::button_order() != desktop_look::theme::ButtonOrder::MainLast {
            cx.set_global(gpui_kit::component::dialog::MainButtonFirst);
        }
        gpui_web::init(cx);
        cx.set_global(web::Folder(chromium));
        cx.bind_keys([
            KeyBinding::new(secondary!("c"), html_view::Copy, Some("Message")),
            KeyBinding::new(secondary!("a"), html_view::SelectAll, Some("Message")),
            KeyBinding::new(secondary!("k"), FocusSearch, None),
            KeyBinding::new("escape", CloseSearch, Some("SearchRow")),
            KeyBinding::new(module!("1"), ShowMail, None),
            KeyBinding::new(module!("2"), ShowCalendar, None),
            KeyBinding::new(module!("3"), ShowContacts, None),
            KeyBinding::new(module!("4"), menus::Run(sm_core::commands::Command::ShowTasks), None),
            KeyBinding::new(module!("5"), menus::Run(sm_core::commands::Command::ShowNotes), None),
            KeyBinding::new(secondary!("1"), ShowAccount(0), None),
            KeyBinding::new(secondary!("2"), ShowAccount(1), None),
            KeyBinding::new(secondary!("3"), ShowAccount(2), None),
            KeyBinding::new(secondary!("4"), ShowAccount(3), None),
            KeyBinding::new(secondary!("5"), ShowAccount(4), None),
            KeyBinding::new(secondary!("6"), ShowAccount(5), None),
            KeyBinding::new(secondary!("7"), ShowAccount(6), None),
            KeyBinding::new(secondary!("8"), ShowAccount(7), None),
            KeyBinding::new(secondary!("9"), ShowAccount(8), None),
            KeyBinding::new(secondary!("0"), AccountSwitcher, None),
            KeyBinding::new("up", SwitcherUp, Some("AccountSwitcher")),
            KeyBinding::new("down", SwitcherDown, Some("AccountSwitcher")),
            KeyBinding::new("enter", SwitcherPick, Some("AccountSwitcher")),
            KeyBinding::new("escape", SwitcherClose, Some("AccountSwitcher")),
            KeyBinding::new(secondary!("="), menus::Run(sm_core::commands::Command::ZoomIn), None),
            KeyBinding::new(secondary!("-"), menus::Run(sm_core::commands::Command::ZoomOut), None),
            KeyBinding::new("f9", menus::Run(sm_core::commands::Command::SendReceive), None),
            KeyBinding::new("ctrl-f1", menus::Run(sm_core::commands::Command::CollapseRibbon), None),
            KeyBinding::new(secondary!("r"), ReplyMail, None),
            KeyBinding::new(secondary!("shift-r"), ReplyAllMail, None),
            KeyBinding::new(secondary!("shift-f"), ForwardMail, None),
            KeyBinding::new("alt-left", CalendarBack, None),
            KeyBinding::new("alt-right", CalendarForward, None),
            KeyBinding::new("alt-home", CalendarToday, None),
            KeyBinding::new(secondary!("alt-1"), ShowSpan(0), None),
            KeyBinding::new(secondary!("alt-2"), ShowSpan(1), None),
            KeyBinding::new(secondary!("alt-3"), ShowSpan(2), None),
            KeyBinding::new(secondary!("alt-4"), ShowSpan(3), None),
            KeyBinding::new(secondary!("alt-5"), ShowSpan(4), None),
            KeyBinding::new(secondary!("alt-6"), ShowSpan(5), None),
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
            // After the input's and the editor's own Ctrl+Enter, so this one wins.
            KeyBinding::new(secondary!("enter"), composer::SendMail, Some("Composer > Input")),
            KeyBinding::new(secondary!("enter"), composer::SendMail, Some("Composer > WebView")),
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
        let shown = main.read(cx).settings.tray.then(|| MailWindow::tray_tip(badge::unread(&main.read(cx).accounts)));
        if let Some(tip) = shown {
            cx.global_mut::<tray::Tray>().set(true, tip);
        }
        tray::listen(tray_acts, window, main.downgrade(), cx);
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
