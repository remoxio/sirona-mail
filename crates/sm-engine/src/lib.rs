mod account_file;
mod autoconfig;
mod files;
mod profile;
mod share;
mod site_icon;
mod vault;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use account_file::{move_account, put_account, remove_account};
pub use autoconfig::Found;
pub use profile::{Profile, STORE_FILE, knock, write_atomic};
use serde::{Deserialize, Serialize};
pub use share::{Unpacked, missing, pack, qr_svg, share_code, unpack};
pub use site_icon::icon_png;
use sm_auth::Tokens;
pub use sm_auth::{OAuthSettings, Provider};
use sm_core::{
    Attachment, AutoReply, Calendar, CalendarBackend, CalendarEvent, Contact, ContactBackend, Error, Folder,
    FolderChange, Identity, MailBackend, Mailbox, MessageBody, MessageSummary, NewAttachment, Outgoing, Reply, Rule,
};
use sm_dav::DavBackend;
pub use sm_dav::{DavSettings, Invitation, invitation, reply_text};
pub use sm_gmail::GmailSettings;
use sm_graph::GraphBackend;
use sm_imap::ImapBackend;
pub use sm_imap::ImapSettings;
use sm_jmap::JmapBackend;
pub use sm_jmap::JmapSettings;
use sm_pop3::Pop3Backend;
pub use sm_pop3::Pop3Settings;
pub use sm_smtp::{Security, SmtpSettings};
pub use sm_store::Store;
use sm_store::Waiting;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, OnceCell};
use tokio::task::JoinHandle;
pub use vault::{KeyStore, MIN_PASSWORD, MasterError, Opened, SystemKeys, Vault};

const LIMIT: u32 = 200;
// Routers drop idle connections after a few minutes.
const WATCH: Duration = Duration::from_secs(5 * 60);
// Kept changes are tried again this often while the server cannot be reached.
const AGAIN: Duration = Duration::from_secs(60);
pub(crate) const KEYRING_SERVICE: &str = "Sirona Mail";

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AccountConfig {
    pub name: String,
    pub address: String,
    pub color: u32,
    pub icon: String,
    // None for Microsoft (Graph).
    pub imap: Option<ImapSettings>,
    // Instead of IMAP: only the Inbox, marks kept on this computer.
    #[serde(default)]
    pub pop3: Option<Pop3Settings>,
    #[serde(default)]
    pub jmap: Option<JmapSettings>,
    pub caldav: Option<DavSettings>,
    pub carddav: Option<DavSettings>,
    pub oauth: Option<OAuthSettings>,
    // Known for Gmail, iCloud, Yahoo, AOL and Fastmail.
    pub smtp: Option<SmtpSettings>,
    // Defaults to the OS user's full name.
    pub sender: Option<String>,
    // Off leaves the mail, calendars or contacts out.
    #[serde(default = "on")]
    pub mail: bool,
    #[serde(default = "on")]
    pub calendar: bool,
    #[serde(default = "on")]
    pub contacts: bool,
    // `.ics` links shown with the account's calendars, read only.
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    // Plain text below new mail, from any of the account's addresses.
    #[serde(default)]
    pub signature: String,
    // More addresses to send from: "Name <address>" or the address.
    #[serde(default)]
    pub aliases: Vec<String>,
    // Run by the app, for servers that keep no rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Subscription {
    pub name: String,
    pub url: String,
    pub color: Option<u32>,
}

// A subscription's calendar id: its link behind this mark, apart from the server's own.
pub const SUBSCRIBED: &str = "subscribed:";
// A feed is fetched again after this long.
const FEED_AGE: Duration = Duration::from_secs(60 * 60);

fn on() -> bool {
    true
}

#[derive(Deserialize)]
struct AccountsFile {
    #[serde(default)]
    account: Vec<AccountConfig>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

pub use sm_core::Sort;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub mark_read: bool,
    pub read_after: u32,
    pub show_pictures: bool,
    // Senders, or "@domain"s, whose pictures always show.
    pub picture_senders: Vec<String>,
    // Mail from these goes to Junk as it arrives.
    pub blocked_senders: Vec<String>,
    // Trash and Junk mail goes for good after this many days there; 0 keeps it.
    pub empty_after: u32,
    // Seconds a sent message waits for Undo.
    pub undo_send: u32,
    pub templates: Vec<sm_core::templates::Template>,
    // Mail drawn light while the app is dark.
    pub light_mail: bool,
    pub conversations: bool,
    pub sort: Sort,
    // Oldest, or Z, on top.
    pub sort_reversed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            mark_read: true,
            read_after: 0,
            show_pictures: false,
            picture_senders: Vec::new(),
            blocked_senders: Vec::new(),
            empty_after: 0,
            undo_send: 5,
            templates: Vec::new(),
            light_mail: false,
            conversations: true,
            sort: Sort::Date,
            sort_reversed: false,
        }
    }
}

pub fn load_settings(profile: &Profile) -> Result<Settings, String> {
    read_settings(&profile.file("settings.toml"))
}

pub fn save_settings(profile: &Profile, settings: &Settings) -> Result<(), String> {
    write_settings(&profile.file("settings.toml"), settings)
}

fn read_settings(path: &std::path::Path) -> Result<Settings, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn write_settings(path: &std::path::Path, settings: &Settings) -> Result<(), String> {
    let text = toml::to_string(settings).map_err(|error| error.to_string())?;
    profile::write_atomic(path, text.as_bytes(), false).map_err(|error| format!("{}: {error}", path.display()))
}

// Snoozed mail by account address; kept apart from the store, which can be thrown away.
pub type Snoozes = std::collections::BTreeMap<String, Vec<sm_core::snooze::Snoozed>>;

// What the app keeps between runs, beside the settings: "snoozed.toml", "seen.toml".
pub fn load_state<T: serde::de::DeserializeOwned + Default>(profile: &Profile, name: &str) -> T {
    let text = std::fs::read_to_string(profile.file(name)).unwrap_or_default();
    toml::from_str(&text).unwrap_or_default()
}

pub fn save_state<T: Serialize>(profile: &Profile, name: &str, state: &T) -> Result<(), String> {
    let path = profile.file(name);
    let text = toml::to_string(state).map_err(|error| error.to_string())?;
    profile::write_atomic(&path, text.as_bytes(), false).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn open_store(profile: &Profile) -> Result<Store, String> {
    let path = profile.file(STORE_FILE);
    Store::open(&path).map_err(|error| format!("{}: {error}", path.display()))
}

fn microsoft(account: &AccountConfig) -> bool {
    account.oauth.as_ref().is_some_and(|oauth| oauth.provider == Provider::Microsoft)
}

pub(crate) fn parse_accounts(text: &str) -> Result<Vec<AccountConfig>, String> {
    let accounts = toml::from_str::<AccountsFile>(text).map_err(|error| error.to_string())?.account;
    match accounts.iter().find(|account| account.imap.is_none() && !microsoft(account)) {
        Some(account) => Err(format!("{} needs imap settings, or oauth with provider = \"microsoft\"", account.name)),
        None => Ok(accounts),
    }
}

pub fn load_accounts(profile: &Profile) -> Result<Vec<AccountConfig>, String> {
    let path = profile.file("accounts.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_accounts(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

// Few and short-lived: their size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Refresh,
    Messages(String),
    Body(String, String),
    Calendar(i64, i64),
    // The event as read (none for a new one), then as edited.
    // With true, for all events of the series.
    SaveEvent(Option<CalendarEvent>, CalendarEvent, bool),
    DeleteEvent(CalendarEvent, bool),
    // The calendar as read (none for a new one), then as edited.
    SaveCalendar(Option<Calendar>, Calendar),
    DeleteCalendar(Calendar),
    // An `.ics` link tried before subscribing to it.
    CheckFeed(String),
    // An invitation's text answered (none: a cancelled event taken out), as this address.
    AnswerInvitation(String, Option<Reply>, Mailbox),
    Contacts,
    // The contact as read (none: a new one) and as it should be.
    SaveContact(Option<Contact>, Contact),
    DeleteContact(Contact),
    Search(String, String),
    // The query in each of these folders.
    SearchFolders(Vec<String>, String),
    SetRead(String, String, bool),
    Flag(String, Vec<String>, bool),
    Move(String, Vec<String>, String),
    // For good.
    Delete(String, Vec<String>),
    // Gmail: folder, messages, the label's folder, add or take away.
    Label(String, Vec<String>, String, bool),
    Attachment(String, String, Attachment),
    // Composer number for routing the answer.
    Send(u64, Outgoing),
    // Composer number; the message's `draft` is the copy it replaces.
    SaveDraft(u64, Outgoing),
    DeleteDraft(String),
    ChangeFolder(FolderChange),
    Identities,
    AutoReply,
    SetAutoReply(AutoReply),
    Rules,
    // Mail files put into a folder.
    Import(String, Vec<PathBuf>),
    // The rule as read, if changed, and as it is to be.
    SaveRule(Option<Rule>, Rule),
    DeleteRule(Rule),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Folders(Vec<Folder>),
    Messages(String, Vec<MessageSummary>),
    Body(String, String, Box<MessageBody>),
    Calendar(i64, i64, Vec<Calendar>, Vec<CalendarEvent>),
    // An event saved or deleted, or why not.
    EventChanged(Result<(), String>),
    // The link and the feed's own name.
    FeedChecked(String, Result<Option<String>, String>),
    // The invitation and answer; Ok(true) when the organizer is still to be told by mail.
    Answered(String, Option<Reply>, Result<bool, String>),
    Contacts(Vec<Contact>),
    ContactChanged(Result<(), String>),
    Found(String, String, Vec<MessageSummary>),
    // The query and what each folder had.
    FoundIn(String, Vec<(String, MessageSummary)>),
    Read(String, String, bool),
    Flagged(String, Vec<String>, bool),
    // Moved or deleted out of the folder.
    Moved(String, Vec<String>, Result<(), String>),
    Labelled(String, Vec<String>, Result<(), String>),
    // Folder, message, attachment id and the downloaded file.
    Attachment(String, String, String, PathBuf),
    // Ok(warning) if sent, Err(reason) if not.
    Sent(u64, Result<Option<String>, String>),
    // Composer number and the draft's id in Drafts.
    DraftSaved(u64, Result<String, String>),
    FolderChanged(FolderChange, Result<(), String>),
    // The inbox may have changed.
    Changed,
    // Send-as addresses; empty if only its own.
    Identities(Vec<Identity>),
    AutoReply(Result<AutoReply, String>),
    // Ok(None): the server keeps no rules, so the app runs them.
    // The folder, and how many went in.
    Imported(String, Result<usize, String>),
    Rules(Result<Option<Vec<Rule>>, String>),
    RuleChanged(Result<(), String>),
    SecretNeeded(Option<String>),
    Browse(String),
    SignedIn,
    Failed(String),
}

pub type Events = UnboundedReceiver<(usize, Event)>;

enum Input {
    Run(Box<Command>),
    Secret(String),
}

pub struct Backends<M, C, P> {
    pub folders: M,
    pub messages: M,
    pub outbox: M,
    pub calendar: Option<C>,
    pub contacts: Option<P>,
    // Own connection for IDLE.
    pub watch: Option<M>,
    // Gmail API, for what IMAP can't do.
    pub settings: Option<GmailSettings>,
    pub subscriptions: Vec<Subscription>,
}

struct Handle {
    address: Option<String>,
    from: Mailbox,
    folders: UnboundedSender<Input>,
    messages: UnboundedSender<Input>,
    // A large upload holds up nothing else.
    outbox: UnboundedSender<Input>,
    calendar: Option<UnboundedSender<Input>>,
    contacts: Option<UnboundedSender<Input>>,
    watch: Option<UnboundedSender<Input>>,
    settings: Option<UnboundedSender<Input>>,
    login: Option<Arc<Login>>,
    authorizing: Option<JoinHandle<()>>,
    // Off: only calendars, contacts and sending reach its servers.
    mail: bool,
}

impl Handle {
    fn queue(&self, command: &Command) -> Option<&UnboundedSender<Input>> {
        match command {
            // Downloads and long searches run here, not ahead of message opens.
            Command::Refresh
            | Command::Attachment(..)
            | Command::ChangeFolder(_)
            | Command::SearchFolders(..)
            | Command::Import(..) => Some(&self.folders),
            Command::Messages(_)
            | Command::Body(..)
            | Command::Search(..)
            | Command::SetRead(..)
            | Command::Flag(..)
            | Command::Move(..)
            | Command::Delete(..)
            | Command::Label(..) => Some(&self.messages),
            Command::Send(..) | Command::SaveDraft(..) | Command::DeleteDraft(_) => Some(&self.outbox),
            Command::Calendar(..)
            | Command::SaveEvent(..)
            | Command::DeleteEvent(..)
            | Command::SaveCalendar(..)
            | Command::DeleteCalendar(..)
            | Command::CheckFeed(..)
            | Command::AnswerInvitation(..) => self.calendar.as_ref(),
            Command::Contacts | Command::SaveContact(..) | Command::DeleteContact(_) => self.contacts.as_ref(),
            Command::Identities | Command::AutoReply | Command::SetAutoReply(_) => self.settings.as_ref(),
            // Gmail's filters are in its API; other servers keep rules beside the mail.
            Command::Rules | Command::SaveRule(..) | Command::DeleteRule(_) => {
                self.settings.as_ref().or(Some(&self.messages))
            }
        }
    }
}

#[derive(Clone)]
struct Shared {
    account: usize,
    // How timing lines name the account.
    label: String,
    secret_name: Option<String>,
    vault: Arc<Vault>,
    secret: Arc<OnceCell<Option<String>>>,
    login: Option<Arc<Login>>,
    store: Option<(Arc<Store>, String)>,
    events: UnboundedSender<(usize, Event)>,
}

pub struct Engine {
    runtime: Runtime,
    events: UnboundedSender<(usize, Event)>,
    accounts: Vec<Handle>,
    store: Option<Arc<Store>>,
    vault: Arc<Vault>,
    files: Option<PathBuf>,
}

impl Engine {
    pub fn new(store: Option<Store>, vault: Arc<Vault>) -> std::io::Result<(Self, Events)> {
        let runtime =
            tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("engine").enable_all().build()?;
        let (events, receiver) = unbounded_channel();
        let store = store.map(Arc::new);
        Ok((Self { runtime, events, accounts: Vec::new(), store, vault, files: None }, receiver))
    }

    // Set before adding accounts.
    pub fn keep_attachments_in(&mut self, dir: PathBuf) {
        let pruned = dir.clone();
        self.runtime.spawn_blocking(move || files::prune(&pruned, files::MAX_FILES));
        self.files = Some(dir);
    }

    pub fn store(&self) -> Option<Arc<Store>> {
        self.store.clone()
    }

    pub fn add<M, C, P>(&mut self, backends: Backends<M, C, P>, address: Option<String>) -> usize
    where
        M: MailBackend + 'static,
        C: CalendarBackend + 'static,
        P: ContactBackend + 'static,
    {
        self.start(backends, address, None, false, None, true)
    }

    pub fn add_account(&mut self, account: &AccountConfig) -> usize {
        let login = account
            .oauth
            .as_ref()
            .map(|settings| Login::new(settings, Some(account.address.clone()), self.vault.clone()));
        if let Some(pop3) = &account.pop3 {
            let smtp = account.smtp.clone().or_else(|| sm_smtp::known(&pop3.host, &account.address));
            // Beside attachments/, in the profile.
            let marks = self.files.as_deref().and_then(Path::parent);
            let marks = marks.map(|dir| dir.join(format!("pop3-{}.json", files::safe_name(&account.address))));
            return self.start_plain(account, login, || Pop3Backend::new(pop3.clone(), smtp.clone(), marks.clone()));
        }
        if let Some(jmap) = &account.jmap {
            return self.start_plain(account, login, || JmapBackend::new(jmap.clone()));
        }
        let imap = match &account.imap {
            Some(imap) if !microsoft(account) => imap.clone(),
            _ => {
                let backends = Backends {
                    folders: GraphBackend::default(),
                    messages: GraphBackend::default(),
                    outbox: GraphBackend::default(),
                    calendar: account.calendar.then(GraphBackend::default),
                    contacts: account.contacts.then(GraphBackend::default),
                    watch: account.mail.then(GraphBackend::default),
                    settings: None,
                    subscriptions: account.subscriptions.clone(),
                };
                let (address, sender) = (Some(account.address.clone()), account.sender.clone());
                return self.start(backends, address, sender, true, login, account.mail);
            }
        };
        let oauth = account.oauth.is_some();
        let google = account.oauth.as_ref().is_some_and(|oauth| oauth.provider == Provider::Google);
        let imap = ImapSettings { oauth, ..imap };
        let dav = |settings: &Option<DavSettings>, on: bool| {
            settings.clone().filter(|_| on).map(|settings| DavBackend::new(DavSettings { oauth, ..settings }))
        };
        let smtp = account.smtp.clone().or_else(|| sm_smtp::known(&imap.host, &account.address));
        let backends = Backends {
            folders: ImapBackend::new(imap.clone()),
            messages: ImapBackend::new(imap.clone()),
            outbox: ImapBackend::new(imap.clone()).with_smtp(smtp),
            calendar: dav(&account.caldav, account.calendar),
            contacts: dav(&account.carddav, account.contacts),
            watch: account.mail.then(|| ImapBackend::new(imap)),
            settings: google.then(GmailSettings::default),
            subscriptions: account.subscriptions.clone(),
        };
        self.start(backends, Some(account.address.clone()), account.sender.clone(), true, login, account.mail)
    }

    // A mail backend signed in with the account's password, beside its own CalDAV and CardDAV.
    fn start_plain<M: MailBackend + 'static>(
        &mut self,
        account: &AccountConfig,
        login: Option<Login>,
        backend: impl Fn() -> M,
    ) -> usize {
        let dav = |settings: &Option<DavSettings>, on: bool| settings.clone().filter(|_| on).map(DavBackend::new);
        let backends = Backends {
            folders: backend(),
            messages: backend(),
            outbox: backend(),
            calendar: dav(&account.caldav, account.calendar),
            contacts: dav(&account.carddav, account.contacts),
            watch: account.mail.then(&backend),
            settings: None,
            subscriptions: account.subscriptions.clone(),
        };
        self.start(backends, Some(account.address.clone()), account.sender.clone(), true, login, account.mail)
    }

    fn start<M, C, P>(
        &mut self,
        backends: Backends<M, C, P>,
        address: Option<String>,
        sender: Option<String>,
        keyring: bool,
        login: Option<Login>,
        mail: bool,
    ) -> usize
    where
        M: MailBackend + 'static,
        C: CalendarBackend + 'static,
        P: ContactBackend + 'static,
    {
        let index = self.accounts.len();
        let login = login.map(Arc::new);
        let shared = Shared {
            account: index,
            label: address.clone().unwrap_or_else(|| format!("account {index}")),
            secret_name: address.clone().filter(|_| keyring && login.is_none()),
            vault: self.vault.clone(),
            secret: Arc::new(OnceCell::new()),
            login: login.clone(),
            store: self.store.clone().zip(address.clone()),
            events: self.events.clone(),
        };
        let files = self.files.clone().zip(address.clone());
        let name = sender.clone().unwrap_or_else(|| whoami::realname().unwrap_or_default());
        let fallback = whoami::realname().unwrap_or_default();
        let handle = Handle {
            from: Mailbox { name, address: address.clone().unwrap_or_default() },
            address,
            folders: self.spawn(Mail(backends.folders, files), &shared, Duty::SavesSecret),
            messages: self.spawn(Mail(backends.messages, None), &shared, Duty::KeepsChanges),
            outbox: self.spawn(Mail(backends.outbox, None), &shared, Duty::Plain),
            calendar: backends.calendar.map(|calendar| {
                self.spawn(Calendars(calendar, backends.subscriptions, HashMap::new()), &shared, Duty::Plain)
            }),
            contacts: backends.contacts.map(|contacts| self.spawn(Contacts(contacts), &shared, Duty::Plain)),
            watch: backends.watch.map(|backend| {
                let (inputs, receiver) = unbounded_channel();
                self.runtime.spawn(watch(backend, shared.clone(), receiver));
                inputs
            }),
            settings: backends
                .settings
                .map(|gmail| self.spawn(GmailWorker { gmail, sender, fallback }, &shared, Duty::Plain)),
            login,
            authorizing: None,
            mail,
        };
        let identities = handle.settings.is_some();
        self.accounts.push(handle);
        self.send(index, Command::Refresh);
        if identities {
            self.send(index, Command::Identities);
        }
        index
    }

    fn spawn<W: Worker>(&self, worker: W, shared: &Shared, duty: Duty) -> UnboundedSender<Input> {
        let (inputs, receiver) = unbounded_channel();
        self.runtime.spawn(run(worker, shared.clone(), duty, receiver));
        inputs
    }

    // The servers for an address, and where they were found.
    pub fn find_servers(&self, address: String) -> tokio::task::JoinHandle<Option<(Found, &'static str)>> {
        self.runtime.spawn(async move { autoconfig::find(&address).await })
    }

    // A small PNG of `domain`'s own icon.
    // RFC 8058 one-click unsubscribe.
    pub fn unsubscribe(&self, url: String) -> tokio::task::JoinHandle<Result<(), String>> {
        self.runtime.spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .map_err(|error| error.to_string())?;
            let sent = client
                .post(&url)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body("List-Unsubscribe=One-Click")
                .send()
                .await
                .map_err(|error| error.to_string())?;
            match sent.status().is_success() {
                true => Ok(()),
                false => Err(format!("the list answered {}", sent.status())),
            }
        })
    }

    pub fn find_site_icon(&self, domain: String) -> tokio::task::JoinHandle<Option<Vec<u8>>> {
        self.runtime.spawn(async move { site_icon::site_icon(&domain).await })
    }

    pub fn send(&self, account: usize, command: Command) {
        let Some(handle) = self.accounts.get(account) else { return };
        let calendar = matches!(
            command,
            Command::Calendar(..)
                | Command::SaveEvent(..)
                | Command::DeleteEvent(..)
                | Command::SaveCalendar(..)
                | Command::DeleteCalendar(..)
                | Command::CheckFeed(..)
                | Command::AnswerInvitation(..)
        );
        let contacts = matches!(command, Command::Contacts | Command::SaveContact(..) | Command::DeleteContact(_));
        if !handle.mail && !calendar && !contacts && !matches!(command, Command::Send(..)) {
            return;
        }
        if let (Command::Attachment(folder, id, attachment), Some(files), Some(address)) =
            (&command, &self.files, &handle.address)
        {
            let file = files::attachment_file(files, address, folder, id, attachment);
            if file.exists() {
                let _ = self
                    .events
                    .send((account, Event::Attachment(folder.clone(), id.clone(), attachment.id.clone(), file)));
                return;
            }
        }
        if let (Some(store), Some(address)) = (&self.store, &handle.address)
            && let Some(event) = logged(stored(store, address, &command)).flatten()
        {
            let _ = self.events.send((account, event));
            if matches!(command, Command::Body(..)) {
                return;
            }
        }
        // A retry also wakes a watch waiting out an error.
        if let (Command::Refresh, Some(watch)) = (&command, &handle.watch) {
            let _ = watch.send(Input::Run(Box::new(Command::Refresh)));
        }
        let empty = match (handle.queue(&command), &command) {
            (Some(queue), _) => {
                let _ = queue.send(Input::Run(Box::new(command)));
                return;
            }
            (None, Command::Calendar(start, end)) => Event::Calendar(*start, *end, Vec::new(), Vec::new()),
            (None, Command::Contacts) => Event::Contacts(Vec::new()),
            // No calendar here: the organizer hears by mail only.
            (None, Command::AnswerInvitation(text, answer, _)) => {
                Event::Answered(text.clone(), *answer, Ok(answer.is_some()))
            }
            (None, command) => {
                let reason = match command {
                    Command::SaveEvent(..)
                    | Command::DeleteEvent(..)
                    | Command::SaveCalendar(..)
                    | Command::DeleteCalendar(..)
                    | Command::CheckFeed(..) => "this account's calendars are turned off.",
                    Command::SaveContact(..) | Command::DeleteContact(_) => "this account's contacts are turned off.",
                    _ => "Automatic replies are set here only for Gmail.",
                };
                match answer(command, reason.into()) {
                    Some(answer) => answer,
                    None => return,
                }
            }
        };
        let _ = self.events.send((account, empty));
    }

    pub fn sign_in(&self, account: usize, secret: String) {
        let Some(handle) = self.accounts.get(account) else { return };
        let queues = [
            Some(&handle.folders),
            Some(&handle.messages),
            Some(&handle.outbox),
            handle.calendar.as_ref(),
            handle.contacts.as_ref(),
            handle.watch.as_ref(),
            handle.settings.as_ref(),
        ];
        for queue in queues.into_iter().flatten() {
            let _ = queue.send(Input::Secret(secret.clone()));
        }
    }

    pub fn sender(&self, account: usize) -> Option<Mailbox> {
        Some(self.accounts.get(account)?.from.clone())
    }

    pub fn signs_in_with(&self, account: usize) -> Option<&'static str> {
        self.accounts.get(account)?.login.as_ref().map(|login| login.provider)
    }

    pub fn authorize(&mut self, account: usize) {
        let events = self.events.clone();
        let Some(handle) = self.accounts.get_mut(account) else { return };
        let (Some(login), Some(hint)) = (handle.login.clone(), handle.address.clone()) else { return };
        if let Some(task) = handle.authorizing.take() {
            task.abort();
        }
        handle.authorizing = Some(self.runtime.spawn(async move {
            let browse = events.clone();
            let open = move |url| {
                let _ = browse.send((account, Event::Browse(url)));
            };
            let event = match login.authorize(&hint, open).await {
                Ok(()) => Event::SignedIn,
                Err(Error::Auth(reason)) => Event::SecretNeeded(reason),
                Err(error @ (Error::Other(_) | Error::Offline(_))) => Event::SecretNeeded(Some(error.to_string())),
            };
            let _ = events.send((account, event));
        }));
    }
}

struct Login {
    provider: &'static str,
    client: sm_auth::Client,
    user: Option<String>,
    vault: Arc<Vault>,
    stored: OnceCell<Option<String>>,
    current: Mutex<Option<Tokens>>,
}

impl Login {
    fn new(settings: &OAuthSettings, user: Option<String>, vault: Arc<Vault>) -> Self {
        Self {
            provider: settings.provider.name(),
            client: settings.client(),
            user,
            vault,
            stored: OnceCell::new(),
            current: Mutex::new(None),
        }
    }

    async fn save(&self, refresh: &str) {
        if let Some(user) = &self.user {
            store_secret(&self.vault, user.clone(), refresh.to_string()).await;
        }
    }

    async fn token(&self, renew: bool) -> sm_core::Result<String> {
        let mut current = self.current.lock().await;
        if let Some(tokens) = current.as_ref().filter(|tokens| !renew && Instant::now() < tokens.expires) {
            return Ok(tokens.access.clone());
        }
        let refresh = match current.as_ref().and_then(|tokens| tokens.refresh.clone()) {
            Some(refresh) => refresh,
            None => {
                let user = self.user.clone().ok_or(Error::Auth(None))?;
                self.stored.get_or_init(|| stored_secret(&self.vault, user)).await.clone().ok_or(Error::Auth(None))?
            }
        };
        let renewing = sm_auth::refresh(&self.client, &refresh);
        let mut fresh = sm_core::timed(|| format!("{} token renewed", self.provider), renewing).await?;
        if let Some(rotated) = fresh.refresh.as_ref().filter(|rotated| **rotated != refresh) {
            self.save(rotated).await;
        }
        fresh.refresh.get_or_insert(refresh);
        let access = fresh.access.clone();
        *current = Some(fresh);
        Ok(access)
    }

    async fn authorize(&self, hint: &str, open: impl FnOnce(String)) -> sm_core::Result<()> {
        let mut fresh = sm_auth::authorize(&self.client, hint, open).await?;
        if let Some(refresh) = &fresh.refresh {
            self.save(refresh).await;
        }
        let mut current = self.current.lock().await;
        if fresh.refresh.is_none() {
            fresh.refresh = current.take().and_then(|tokens| tokens.refresh);
        }
        *current = Some(fresh);
        Ok(())
    }
}

type Attempt<'a, T> = std::pin::Pin<Box<dyn Future<Output = sm_core::Result<T>> + Send + 'a>>;

// Signs in with the current token, and once more with a renewed one when it is turned down.
async fn renewing<X, T>(
    target: &mut X,
    login: &Login,
    bearer: &mut Option<String>,
    set_secret: fn(&mut X, String),
    mut attempt: impl for<'a> FnMut(&'a mut X) -> Attempt<'a, T>,
) -> sm_core::Result<T> {
    let mut renew = false;
    loop {
        let token = login.token(renew).await?;
        if bearer.as_ref() != Some(&token) {
            set_secret(target, token.clone());
            *bearer = Some(token);
        }
        match attempt(target).await {
            Err(Error::Auth(_)) if !renew => renew = true,
            result => return result,
        }
    }
}

async fn changes<B: MailBackend>(
    backend: &mut B,
    login: Option<&Login>,
    bearer: &mut Option<String>,
) -> sm_core::Result<bool> {
    match login {
        Some(login) => {
            renewing(backend, login, bearer, B::set_secret, |backend| Box::pin(backend.changes(WATCH))).await
        }
        None => backend.changes(WATCH).await,
    }
}

// Errors are left to the other workers to report.
async fn watch<B: MailBackend>(mut backend: B, shared: Shared, mut inputs: UnboundedReceiver<Input>) {
    if let Some(name) = &shared.secret_name
        && let Some(secret) = shared.secret.get_or_init(|| stored_secret(&shared.vault, name.clone())).await.clone()
    {
        backend.set_secret(secret);
    }
    let (mut bearer, mut pause) = (None, Duration::ZERO);
    loop {
        while let Ok(input) = inputs.try_recv() {
            if let Input::Secret(secret) = input {
                backend.set_secret(secret);
            }
        }
        match changes(&mut backend, shared.login.as_deref(), &mut bearer).await {
            Ok(changed) => {
                pause = Duration::ZERO;
                if changed && shared.events.send((shared.account, Event::Changed)).is_err() {
                    return;
                }
            }
            Err(_) => {
                pause = (pause * 2).clamp(Duration::from_secs(5), WATCH);
                tokio::select! {
                    input = inputs.recv() => match input {
                        Some(Input::Secret(secret)) => backend.set_secret(secret),
                        Some(Input::Run(_)) => {}
                        None => return,
                    },
                    _ = tokio::time::sleep(pause) => {}
                }
            }
        }
    }
}

trait Worker: Send + 'static {
    fn set_secret(&mut self, secret: String);
    fn execute(&mut self, command: Command) -> impl Future<Output = sm_core::Result<Event>> + Send;
}

// Attachment folder and account address.
struct Mail<B>(B, Option<(PathBuf, String)>);
// The feeds subscribed to, and each one's text as last fetched.
struct Calendars<B>(B, Vec<Subscription>, HashMap<String, (Instant, String)>);
struct Contacts<B>(B);

fn misrouted(command: Command) -> Error {
    Error::Other(format!("{command:?} reached the wrong worker"))
}

impl<B: MailBackend + 'static> Worker for Mail<B> {
    fn set_secret(&mut self, secret: String) {
        self.0.set_secret(secret);
    }

    async fn execute(&mut self, command: Command) -> sm_core::Result<Event> {
        Ok(match command {
            Command::Refresh => Event::Folders(self.0.folders().await?),
            Command::Rules => Event::Rules(Ok(self.0.rules().await?)),
            Command::Import(folder, files) => {
                let read = tokio::task::spawn_blocking(move || {
                    let mut found = Vec::new();
                    for file in &files {
                        let bytes = std::fs::read(file)
                            .map_err(|error| sm_core::other(format!("{}: {error}", file.display())))?;
                        found.extend(sm_core::import::messages(&bytes));
                    }
                    Ok::<_, Error>(found)
                });
                let messages = read.await.map_err(|error| sm_core::other(error.to_string()))??;
                self.0.import(&folder, &messages).await?;
                Event::Imported(folder, Ok(messages.len()))
            }
            Command::SaveRule(before, rule) => {
                self.0.save_rule(before.as_ref(), &rule).await?;
                Event::RuleChanged(Ok(()))
            }
            Command::DeleteRule(rule) => {
                self.0.delete_rule(&rule).await?;
                Event::RuleChanged(Ok(()))
            }
            Command::Messages(folder) => {
                let messages = self.0.messages(&folder, LIMIT).await?;
                Event::Messages(folder, messages)
            }
            Command::Body(folder, id) => {
                let body = self.0.body(&folder, &id).await?;
                Event::Body(folder, id, Box::new(body))
            }
            Command::Search(folder, query) => {
                let mut found = self.0.search(&folder, &query, LIMIT).await?;
                let wanted = sm_core::search::parse(&query);
                found.retain(|message| wanted.keeps(message));
                Event::Found(folder, query, found)
            }
            Command::SearchFolders(folders, query) => {
                // A folder that fails is left out, unless all do.
                let (mut found, mut failed) = (Vec::new(), None);
                for folder in &folders {
                    match self.0.search(folder, &query, LIMIT).await {
                        Ok(list) => found.extend(
                            list.into_iter()
                                .filter(|message| sm_core::search::parse(&query).keeps(message))
                                .map(|message| (folder.clone(), message)),
                        ),
                        Err(error) => failed = Some(error),
                    }
                }
                match failed {
                    Some(error) if found.is_empty() => return Err(error),
                    _ => Event::FoundIn(query, found),
                }
            }
            Command::SetRead(folder, id, read) => {
                self.0.set_read(&folder, &id, read).await?;
                Event::Read(folder, id, read)
            }
            Command::Flag(folder, ids, flagged) => {
                self.0.set_flagged(&folder, &ids, flagged).await?;
                Event::Flagged(folder, ids, flagged)
            }
            Command::Move(folder, ids, to) => {
                self.0.move_to(&folder, &ids, &to).await?;
                Event::Moved(folder, ids, Ok(()))
            }
            Command::Delete(folder, ids) => {
                self.0.delete(&folder, &ids).await?;
                Event::Moved(folder, ids, Ok(()))
            }
            Command::Label(folder, ids, label, add) => {
                self.0.label(&folder, &ids, &label, add).await?;
                Event::Labelled(folder, ids, Ok(()))
            }
            Command::Attachment(folder, id, attachment) => {
                let Some((files, address)) = &self.1 else {
                    return Err(misrouted(Command::Attachment(folder, id, attachment)));
                };
                let file = files::attachment_file(files, address, &folder, &id, &attachment);
                if !file.exists() {
                    let bytes = self.0.attachment(&folder, &id, &attachment.id).await?;
                    // Before saving, so the file about to be opened is never the one pruned.
                    let dir = files.clone();
                    let _ = tokio::task::spawn_blocking(move || files::prune(&dir, files::MAX_FILES)).await;
                    files::save(&file, &bytes).map_err(|error| Error::Other(format!("{}: {error}", file.display())))?;
                }
                Event::Attachment(folder, id, attachment.id, file)
            }
            Command::Send(id, message) => {
                let paths = message.files.clone();
                let files = tokio::task::spawn_blocking(move || read_files(&paths))
                    .await
                    .map_err(|error| Error::Other(error.to_string()))??;
                let note = self.0.send(&message, &files).await?;
                if let Some(draft) = &message.draft
                    && let Err(error) = self.0.delete_draft(draft).await
                {
                    eprintln!("the sent message's draft stays in Drafts: {error}");
                }
                Event::Sent(id, Ok(note))
            }
            Command::SaveDraft(id, message) => {
                let paths = message.files.clone();
                let files = tokio::task::spawn_blocking(move || read_files(&paths))
                    .await
                    .map_err(|error| Error::Other(error.to_string()))??;
                Event::DraftSaved(id, Ok(self.0.save_draft(&message, &files).await?))
            }
            Command::DeleteDraft(draft) => {
                self.0.delete_draft(&draft).await?;
                Event::Changed
            }
            Command::ChangeFolder(change) => {
                self.0.change_folder(&change).await?;
                Event::FolderChanged(change, Ok(()))
            }
            command => return Err(misrouted(command)),
        })
    }
}

impl<B: CalendarBackend + 'static> Worker for Calendars<B> {
    fn set_secret(&mut self, secret: String) {
        self.0.set_secret(secret);
    }

    async fn execute(&mut self, command: Command) -> sm_core::Result<Event> {
        match command {
            Command::Calendar(start, end) => {
                let mut calendars = self.0.calendars().await?;
                let mut events = Vec::new();
                for calendar in &calendars {
                    events.extend(self.0.events(&calendar.id, start, end).await?);
                }
                for subscription in self.1.clone() {
                    let id = format!("{SUBSCRIBED}{}", subscription.url);
                    if let Some(text) = self.feed(&subscription.url).await {
                        events.extend(sm_dav::feed_events(&id, &text, start, end));
                    }
                    let (name, color) = (subscription.name, subscription.color);
                    calendars.push(Calendar { id, name, color, writable: false });
                }
                Ok(Event::Calendar(start, end, calendars, events))
            }
            Command::SaveEvent(before, event, series) => {
                self.0.save_event(before.as_ref(), &event, series).await?;
                Ok(Event::EventChanged(Ok(())))
            }
            Command::DeleteEvent(event, series) => {
                self.0.delete_event(&event, series).await?;
                Ok(Event::EventChanged(Ok(())))
            }
            Command::SaveCalendar(before, calendar) => {
                self.0.save_calendar(before.as_ref(), &calendar).await?;
                Ok(Event::EventChanged(Ok(())))
            }
            Command::DeleteCalendar(calendar) => {
                self.0.delete_calendar(&calendar).await?;
                Ok(Event::EventChanged(Ok(())))
            }
            Command::CheckFeed(url) => {
                let checked = sm_dav::fetch_feed(&url).await.map_err(|error| error.to_string());
                let name = checked.map(|text| {
                    let name = sm_dav::feed_name(&text);
                    self.2.insert(url.clone(), (Instant::now(), text));
                    name
                });
                Ok(Event::FeedChecked(url, name))
            }
            Command::AnswerInvitation(text, answer, me) => {
                let mail = self.0.answer_invitation(&text, answer, &me).await?;
                Ok(Event::Answered(text, answer, Ok(mail)))
            }
            command => Err(misrouted(command)),
        }
    }
}

impl<B> Calendars<B> {
    // The feed's text, fetched again once an hour old; the last one while it can't be.
    async fn feed(&mut self, url: &str) -> Option<String> {
        if let Some((_, text)) = self.2.get(url).filter(|(at, _)| at.elapsed() < FEED_AGE) {
            return Some(text.clone());
        }
        match sm_dav::fetch_feed(url).await {
            Ok(text) => {
                self.2.insert(url.to_string(), (Instant::now(), text.clone()));
                Some(text)
            }
            Err(error) => {
                eprintln!("subscription {url}: {error}");
                self.2.get(url).map(|(_, text)| text.clone())
            }
        }
    }
}

impl<B: ContactBackend + 'static> Worker for Contacts<B> {
    fn set_secret(&mut self, secret: String) {
        self.0.set_secret(secret);
    }

    async fn execute(&mut self, command: Command) -> sm_core::Result<Event> {
        match command {
            Command::Contacts => Ok(Event::Contacts(self.0.contacts().await?)),
            Command::SaveContact(before, contact) => {
                self.0.save_contact(before.as_ref(), &contact).await?;
                Ok(Event::ContactChanged(Ok(())))
            }
            Command::DeleteContact(contact) => {
                self.0.delete_contact(&contact).await?;
                Ok(Event::ContactChanged(Ok(())))
            }
            command => Err(misrouted(command)),
        }
    }
}

struct GmailWorker {
    gmail: GmailSettings,
    // accounts.toml name, then the OS user's.
    sender: Option<String>,
    fallback: String,
}

impl Worker for GmailWorker {
    fn set_secret(&mut self, secret: String) {
        self.gmail.set_secret(secret);
    }

    async fn execute(&mut self, command: Command) -> sm_core::Result<Event> {
        Ok(match command {
            Command::Identities => {
                Event::Identities(self.gmail.identities(self.sender.as_deref(), &self.fallback).await?)
            }
            Command::AutoReply => Event::AutoReply(Ok(self.gmail.auto_reply().await?)),
            Command::SetAutoReply(reply) => Event::AutoReply(Ok(self.gmail.set_auto_reply(&reply).await?)),
            Command::Rules => Event::Rules(Ok(Some(self.gmail.rules().await?))),
            Command::SaveRule(before, rule) => {
                self.gmail.save_rule(before.as_ref(), &rule).await?;
                Event::RuleChanged(Ok(()))
            }
            Command::DeleteRule(rule) => {
                self.gmail.delete_rule(&rule).await?;
                Event::RuleChanged(Ok(()))
            }
            command => return Err(misrouted(command)),
        })
    }
}

// Reply owed to a waiter when a command fails.
fn answer(command: &Command, reason: String) -> Option<Event> {
    match command {
        Command::Send(id, _) => Some(Event::Sent(*id, Err(reason))),
        Command::SaveDraft(id, _) => Some(Event::DraftSaved(*id, Err(reason))),
        Command::ChangeFolder(change) => Some(Event::FolderChanged(change.clone(), Err(reason))),
        Command::Move(folder, ids, _) | Command::Delete(folder, ids) => {
            Some(Event::Moved(folder.clone(), ids.clone(), Err(reason)))
        }
        Command::Label(folder, ids, ..) => Some(Event::Labelled(folder.clone(), ids.clone(), Err(reason))),
        Command::AutoReply | Command::SetAutoReply(_) => Some(Event::AutoReply(Err(reason))),
        Command::Rules => Some(Event::Rules(Err(reason))),
        Command::Import(folder, _) => Some(Event::Imported(folder.clone(), Err(reason))),
        Command::SaveRule(..) | Command::DeleteRule(_) => Some(Event::RuleChanged(Err(reason))),
        Command::SaveEvent(..) | Command::DeleteEvent(..) | Command::SaveCalendar(..) | Command::DeleteCalendar(..) => {
            Some(Event::EventChanged(Err(reason)))
        }
        Command::CheckFeed(url) => Some(Event::FeedChecked(url.clone(), Err(reason))),
        Command::SaveContact(..) | Command::DeleteContact(_) => Some(Event::ContactChanged(Err(reason))),
        Command::AnswerInvitation(text, answer, _) => Some(Event::Answered(text.clone(), *answer, Err(reason))),
        // The composer falls back to the account's address.
        Command::Identities => Some(Event::Identities(Vec::new())),
        _ => None,
    }
}

fn read_files(paths: &[PathBuf]) -> sm_core::Result<Vec<NewAttachment>> {
    let read = |path: &PathBuf| {
        let data = std::fs::read(path).map_err(|error| Error::Other(format!("{}: {error}", path.display())))?;
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let mime = mime_guess::from_path(path).first_or_octet_stream().essence_str().to_string();
        Ok(NewAttachment { name, mime, data })
    };
    paths.iter().map(read).collect()
}

fn logged<T>(result: sm_store::Result<T>) -> Option<T> {
    result.map_err(|error| eprintln!("local store: {error}")).ok()
}

fn stored(store: &Store, address: &str, command: &Command) -> sm_store::Result<Option<Event>> {
    Ok(match command {
        Command::Refresh => store.folders(address)?.map(Event::Folders),
        Command::Messages(folder) => store.messages(address, folder)?.map(|list| Event::Messages(folder.clone(), list)),
        Command::Body(folder, id) => {
            store.body(address, folder, id)?.map(|body| Event::Body(folder.clone(), id.clone(), Box::new(body)))
        }
        Command::Calendar(start, end) => store
            .calendar(address, *start, *end)?
            .map(|(calendars, events)| Event::Calendar(*start, *end, calendars, events)),
        Command::Contacts => store.contacts(address)?.map(Event::Contacts),
        Command::Search(..)
        | Command::SearchFolders(..)
        | Command::SaveContact(..)
        | Command::DeleteContact(_)
        | Command::SaveEvent(..)
        | Command::DeleteEvent(..)
        | Command::SaveCalendar(..)
        | Command::DeleteCalendar(..)
        | Command::CheckFeed(..)
        | Command::AnswerInvitation(..)
        | Command::SetRead(..)
        | Command::Flag(..)
        | Command::Move(..)
        | Command::Delete(..)
        | Command::Label(..)
        | Command::Attachment(..)
        | Command::Send(..)
        | Command::SaveDraft(..)
        | Command::DeleteDraft(_)
        | Command::ChangeFolder(_)
        | Command::Identities
        | Command::AutoReply
        | Command::SetAutoReply(_)
        | Command::Rules
        | Command::Import(..)
        | Command::SaveRule(..)
        | Command::DeleteRule(_) => None,
    })
}

fn save(store: &Store, address: &str, command: &Command, event: &Event) -> sm_store::Result<()> {
    match (command, event) {
        (_, Event::Folders(folders)) => store.set_folders(address, folders),
        (_, Event::Messages(folder, messages)) => store.set_messages(address, folder, messages),
        (_, Event::Body(folder, id, body)) => store.set_body(address, folder, id, body),
        (Command::Calendar(start, end), Event::Calendar(_, _, calendars, events)) => {
            store.set_calendar(address, *start, *end, calendars, events)
        }
        (_, Event::Contacts(contacts)) => store.set_contacts(address, contacts),
        (_, Event::Read(folder, id, read)) => store.set_read(address, folder, id, *read),
        (_, Event::Flagged(folder, ids, flagged)) => store.set_flagged(address, folder, ids, *flagged),
        (_, Event::Moved(folder, ids, Ok(()))) => store.forget_messages(address, folder, ids),
        _ => Ok(()),
    }
}

async fn stored_secret(vault: &Arc<Vault>, name: String) -> Option<String> {
    vault.ready().await;
    let vault = vault.clone();
    tokio::task::spawn_blocking(move || vault.get(&name)).await.ok().flatten()
}

async fn store_secret(vault: &Arc<Vault>, name: String, secret: String) {
    let vault = vault.clone();
    let _ = tokio::task::spawn_blocking(move || vault.set(&name, &secret)).await;
}

// What a worker does beside its commands.
#[derive(Clone, Copy, PartialEq)]
enum Duty {
    Plain,
    // Keeps a password once it worked.
    SavesSecret,
    // Keeps changes the server could not be told of, and sends them later.
    KeepsChanges,
}

async fn perform<W: Worker>(
    worker: &mut W,
    shared: &Shared,
    bearer: &mut Option<String>,
    command: &Command,
) -> sm_core::Result<Event> {
    let working = async {
        match &shared.login {
            Some(login) => {
                renewing(worker, login, bearer, W::set_secret, |worker| Box::pin(worker.execute(command.clone()))).await
            }
            None => worker.execute(command.clone()).await,
        }
    };
    sm_core::timed(|| format!("{} {command:?} done", shared.label), working).await
}

// A change that can wait for the server: how the store keeps it, and its answer once sent.
fn change(command: &Command) -> Option<(Waiting, Event)> {
    let kept = |kind: &str, folder: &String, ids: &[String], value: String| Waiting {
        number: 0,
        kind: kind.into(),
        folder: folder.clone(),
        ids: ids.to_vec(),
        value,
    };
    let on = |on: bool| if on { "1" } else { "0" }.to_string();
    Some(match command {
        Command::SetRead(folder, id, read) => {
            (kept("read", folder, std::slice::from_ref(id), on(*read)), Event::Read(folder.clone(), id.clone(), *read))
        }
        Command::Flag(folder, ids, flagged) => {
            (kept("flag", folder, ids, on(*flagged)), Event::Flagged(folder.clone(), ids.clone(), *flagged))
        }
        Command::Move(folder, ids, to) => {
            (kept("move", folder, ids, to.clone()), Event::Moved(folder.clone(), ids.clone(), Ok(())))
        }
        Command::Delete(folder, ids) => {
            (kept("delete", folder, ids, String::new()), Event::Moved(folder.clone(), ids.clone(), Ok(())))
        }
        Command::Label(folder, ids, label, add) => {
            let kind = if *add { "label" } else { "unlabel" };
            (kept(kind, folder, ids, label.clone()), Event::Labelled(folder.clone(), ids.clone(), Ok(())))
        }
        _ => return None,
    })
}

fn waited(waiting: Waiting) -> Option<Command> {
    let Waiting { kind, folder, mut ids, value, .. } = waiting;
    Some(match kind.as_str() {
        "read" => Command::SetRead(folder, ids.pop()?, value == "1"),
        "flag" => Command::Flag(folder, ids, value == "1"),
        "move" => Command::Move(folder, ids, value),
        "delete" => Command::Delete(folder, ids),
        "label" | "unlabel" => Command::Label(folder, ids, value, kind == "label"),
        _ => return None,
    })
}

// Kept for later; the store and the window go on as if the server had it.
fn keep(shared: &Shared, command: &Command) -> Option<Event> {
    let (store, address) = shared.store.as_ref()?;
    let (kept, event) = change(command)?;
    logged(store.wait(address, &kept.kind, &kept.folder, &kept.ids, &kept.value))?;
    logged(save(store, address, command, &event));
    Some(event)
}

// Kept changes go first, oldest first; true once none wait.
async fn send_kept<W: Worker>(worker: &mut W, shared: &Shared, bearer: &mut Option<String>) -> bool {
    let Some((store, address)) = &shared.store else { return true };
    let (mut sent, mut all) = (false, true);
    for waiting in logged(store.waiting(address)).unwrap_or_default() {
        let number = waiting.number;
        if let Some(command) = waited(waiting) {
            match perform(worker, shared, bearer, &command).await {
                Ok(_) => sent = true,
                Err(Error::Other(reason)) => {
                    if let Some(answer) = answer(&command, reason) {
                        let _ = shared.events.send((shared.account, answer));
                    }
                }
                Err(Error::Offline(_) | Error::Auth(_)) => {
                    all = false;
                    break;
                }
            }
        }
        logged(store.sent(number));
    }
    if sent {
        let _ = shared.events.send((shared.account, Event::Changed));
    }
    all
}

async fn run<W: Worker>(mut worker: W, shared: Shared, duty: Duty, mut inputs: UnboundedReceiver<Input>) {
    if let Some(name) = &shared.secret_name
        && let Some(secret) = shared.secret.get_or_init(|| stored_secret(&shared.vault, name.clone())).await.clone()
    {
        worker.set_secret(secret);
    }
    let (mut unsaved, mut bearer) = (None, None);
    // Changes may wait from the last run.
    let mut held = duty == Duty::KeepsChanges && shared.store.is_some();
    loop {
        let input = match held {
            true => match tokio::time::timeout(AGAIN, inputs.recv()).await {
                Ok(input) => input,
                Err(_) => {
                    held = !send_kept(&mut worker, &shared, &mut bearer).await;
                    continue;
                }
            },
            false => inputs.recv().await,
        };
        let Some(input) = input else { break };
        let command = match input {
            Input::Run(command) => *command,
            Input::Secret(secret) => {
                worker.set_secret(secret.clone());
                unsaved = (duty == Duty::SavesSecret).then_some(secret);
                continue;
            }
        };
        if held {
            held = !send_kept(&mut worker, &shared, &mut bearer).await;
        }
        // Behind changes still waiting, so kept with them, in order.
        let result = match held && change(&command).is_some() {
            true => Err(Error::Offline(String::new())),
            false => perform(&mut worker, &shared, &mut bearer, &command).await,
        };
        let event = match result {
            Ok(event) => {
                if let Some((store, address)) = &shared.store {
                    logged(save(store, address, &command, &event));
                }
                if let (Some(name), Some(secret)) = (&shared.secret_name, unsaved.take()) {
                    store_secret(&shared.vault, name.clone(), secret).await;
                }
                event
            }
            Err(error) => {
                let kept = matches!(error, Error::Offline(_)).then(|| keep(&shared, &command)).flatten();
                match (kept, answer(&command, error.to_string()), error) {
                    (Some(kept), _, _) => {
                        held = true;
                        kept
                    }
                    (None, answer, Error::Auth(reason)) => {
                        if let Some(answer) = answer {
                            let _ = shared.events.send((shared.account, answer));
                        }
                        Event::SecretNeeded(reason)
                    }
                    (None, Some(answer), _) => answer,
                    (None, None, error) => Event::Failed(error.to_string()),
                }
            }
        };
        if shared.events.send((shared.account, event)).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_vault() -> Arc<Vault> {
        let dir = vault::tests::scratch("engine");
        Arc::new(Vault::open(dir.join("secrets.toml"), "engine", Box::new(vault::tests::MemoryKeys::default())).0)
    }

    #[derive(Clone)]
    struct Locked {
        secret: Option<String>,
    }

    fn backends(secret: Option<&str>) -> Backends<Locked, Locked, Locked> {
        let locked = Locked { secret: secret.map(str::to_string) };
        Backends {
            folders: locked.clone(),
            messages: locked.clone(),
            outbox: locked.clone(),
            calendar: Some(locked.clone()),
            contacts: Some(locked),
            watch: None,
            settings: None,
            subscriptions: Vec::new(),
        }
    }

    fn inbox() -> Vec<Folder> {
        vec![Folder { id: "INBOX".into(), name: "Inbox".into(), role: None, unread: 2, total: 3, children: Vec::new() }]
    }

    impl MailBackend for Locked {
        fn set_secret(&mut self, secret: String) {
            self.secret = Some(secret);
        }

        async fn folders(&mut self) -> sm_core::Result<Vec<Folder>> {
            match self.secret.as_deref() {
                Some("stuck") => std::future::pending().await,
                Some("right") => Ok(inbox()),
                Some(_) => Err(Error::Auth(Some("wrong password".into()))),
                None => Err(Error::Auth(None)),
            }
        }

        async fn messages(&mut self, folder: &str, _: u32) -> sm_core::Result<Vec<MessageSummary>> {
            Err(Error::Other(format!("no {folder}")))
        }

        async fn body(&mut self, _: &str, id: &str) -> sm_core::Result<MessageBody> {
            Ok(MessageBody::plain(format!("body {id}")))
        }

        async fn search(&mut self, folder: &str, query: &str, _: u32) -> sm_core::Result<Vec<MessageSummary>> {
            match (folder, query) {
                ("Spam", _) => Err(Error::Other("no Spam".into())),
                (_, "plan") => Ok(vec![MessageSummary { id: "7".into(), ..MessageSummary::default() }]),
                _ => Ok(Vec::new()),
            }
        }

        async fn set_read(&mut self, folder: &str, _: &str, _: bool) -> sm_core::Result<()> {
            match (self.secret.as_deref(), folder) {
                (Some("offline"), _) => Err(Error::Offline("no network".into())),
                (_, "INBOX") => Ok(()),
                _ => Err(Error::Other(format!("no {folder}"))),
            }
        }

        async fn set_flagged(&mut self, _: &str, _: &[String], _: bool) -> sm_core::Result<()> {
            Ok(())
        }

        async fn move_to(&mut self, _: &str, _: &[String], to: &str) -> sm_core::Result<()> {
            match (self.secret.as_deref(), to) {
                (Some("offline"), _) => Err(Error::Offline("no network".into())),
                (_, "Trash") => Ok(()),
                _ => Err(Error::Other(format!("no {to}"))),
            }
        }

        async fn delete(&mut self, _: &str, _: &[String]) -> sm_core::Result<()> {
            Ok(())
        }

        async fn attachment(&mut self, _: &str, id: &str, part: &str) -> sm_core::Result<Vec<u8>> {
            match part {
                "gone" => Err(Error::Other("the attachment is gone".into())),
                _ => Ok(format!("{id}/{part}").into_bytes()),
            }
        }

        async fn save_draft(&mut self, message: &Outgoing, _: &[NewAttachment]) -> sm_core::Result<String> {
            Ok(format!("draft-{}", message.subject))
        }

        async fn delete_draft(&mut self, _: &str) -> sm_core::Result<()> {
            Ok(())
        }

        async fn change_folder(&mut self, _: &FolderChange) -> sm_core::Result<()> {
            Ok(())
        }

        async fn send(&mut self, message: &Outgoing, files: &[NewAttachment]) -> sm_core::Result<Option<String>> {
            match message.subject.as_str() {
                "refused" => Err(Error::Auth(Some("wrong password".into()))),
                "bounced" => Err(Error::Other("the mailbox is full".into())),
                _ => Ok(files.first().map(|file| format!("{} {} {}", file.name, file.mime, file.data.len()))),
            }
        }

        // One piece of news once signed in, then quiet.
        async fn changes(&mut self, _: Duration) -> sm_core::Result<bool> {
            match self.secret.as_deref() {
                Some("right") => {
                    self.secret = Some("told".into());
                    Ok(true)
                }
                Some("told") => std::future::pending().await,
                _ => Err(Error::Auth(None)),
            }
        }
    }

    impl CalendarBackend for Locked {
        fn set_secret(&mut self, secret: String) {
            self.secret = Some(secret);
        }

        async fn calendars(&mut self) -> sm_core::Result<Vec<Calendar>> {
            Ok(vec![Calendar { id: "home".into(), name: "Home".into(), color: None, writable: true }])
        }

        async fn events(&mut self, calendar: &str, start: i64, end: i64) -> sm_core::Result<Vec<CalendarEvent>> {
            let title = calendar.to_string();
            Ok(vec![CalendarEvent { calendar: calendar.into(), title, start, end, ..CalendarEvent::default() }])
        }

        async fn save_event(
            &mut self,
            _: Option<&CalendarEvent>,
            event: &CalendarEvent,
            _: bool,
        ) -> sm_core::Result<()> {
            match event.version.as_str() {
                "old" => Err(sm_core::changed_elsewhere()),
                _ => Ok(()),
            }
        }

        async fn delete_event(&mut self, _: &CalendarEvent, _: bool) -> sm_core::Result<()> {
            Ok(())
        }

        async fn save_calendar(&mut self, _: Option<&Calendar>, _: &Calendar) -> sm_core::Result<()> {
            Ok(())
        }

        async fn delete_calendar(&mut self, _: &Calendar) -> sm_core::Result<()> {
            Ok(())
        }

        async fn answer_invitation(&mut self, _: &str, _: Option<Reply>, _: &Mailbox) -> sm_core::Result<bool> {
            Ok(true)
        }
    }

    impl ContactBackend for Locked {
        fn set_secret(&mut self, secret: String) {
            self.secret = Some(secret);
        }

        async fn contacts(&mut self) -> sm_core::Result<Vec<Contact>> {
            Err(Error::Auth(Some("contacts refused".into())))
        }
    }

    #[test]
    fn tells_of_inbox_news_once_signed_in_and_nothing_before() {
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        let account = engine.add(Backends { watch: Some(Locked { secret: None }), ..backends(None) }, None);
        assert_eq!(events.blocking_recv(), Some((account, Event::SecretNeeded(None))));
        engine.sign_in(account, "right".into());
        assert_eq!(events.blocking_recv(), Some((account, Event::Changed)));
        engine.send(account, Command::Refresh);
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
    }

    #[test]
    fn downloads_an_attachment_into_its_own_folder_under_a_safe_name() {
        let files = vault::tests::scratch("engine-files");
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        engine.keep_attachments_in(files.clone());
        let account = engine.add(backends(Some("right")), Some("a@x".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
        let pdf = Attachment { id: "2".into(), name: "../Plan.pdf".into(), mime: "application/pdf".into(), size: 3 };
        for _ in 0..2 {
            engine.send(account, Command::Attachment("INBOX".into(), "7".into(), pdf.clone()));
            let Some((_, Event::Attachment(folder, id, part, file))) = events.blocking_recv() else { panic!() };
            assert_eq!((folder.as_str(), id.as_str(), part.as_str()), ("INBOX", "7", "2"));
            assert!(file.starts_with(&files) && file.ends_with("_Plan.pdf"), "{}", file.display());
            assert_eq!(std::fs::read(&file).unwrap(), b"7/2");
        }
        engine.send(account, Command::Attachment("INBOX".into(), "7".into(), Attachment { id: "gone".into(), ..pdf }));
        assert_eq!(events.blocking_recv(), Some((account, Event::Failed("the attachment is gone".into()))));
    }

    #[test]
    fn sends_with_its_files_and_tells_the_composer_how_it_went() {
        let dir = vault::tests::scratch("engine-send");
        std::fs::write(dir.join("Plan.pdf"), b"%PDF-").unwrap();
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        let account = engine.add(backends(Some("right")), Some("a@x".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
        assert_eq!(engine.sender(account).map(|from| from.address), Some("a@x".into()));
        let message = Outgoing { subject: "Plan".into(), files: vec![dir.join("Plan.pdf")], ..Outgoing::default() };
        engine.send(account, Command::Send(1, message.clone()));
        let read = Some("Plan.pdf application/pdf 5".to_string());
        assert_eq!(events.blocking_recv(), Some((account, Event::Sent(1, Ok(read)))));
        engine.send(account, Command::Send(2, Outgoing { subject: "bounced".into(), ..message.clone() }));
        assert_eq!(events.blocking_recv(), Some((account, Event::Sent(2, Err("the mailbox is full".into())))));
        engine.send(account, Command::Send(3, Outgoing { files: vec![dir.join("gone.txt")], ..message.clone() }));
        let Some((_, Event::Sent(3, Err(missing)))) = events.blocking_recv() else { panic!("sent without its file") };
        assert!(missing.contains("gone.txt"), "{missing}");
        engine.send(account, Command::SaveDraft(5, Outgoing { subject: "plan".into(), ..message.clone() }));
        assert_eq!(events.blocking_recv(), Some((account, Event::DraftSaved(5, Ok("draft-plan".into())))));
        engine.send(account, Command::Send(4, Outgoing { subject: "refused".into(), ..message }));
        let unsent = Event::Sent(4, Err("sign-in failed: wrong password".into()));
        assert_eq!(events.blocking_recv(), Some((account, unsent)));
        assert_eq!(events.blocking_recv(), Some((account, Event::SecretNeeded(Some("wrong password".into())))));
    }

    #[test]
    fn keeps_settings_and_defaults_what_is_missing() {
        let folder = std::env::temp_dir().join(format!("sironamail-settings-{}", std::process::id()));
        let path = folder.join("settings.toml");
        assert_eq!(read_settings(&path), Ok(Settings::default()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&path, "read_after = 5\nappearance = \"dark\"\n").unwrap();
        let partial = Settings { appearance: Appearance::Dark, read_after: 5, ..Settings::default() };
        assert_eq!(read_settings(&path), Ok(partial));
        let changed = Settings { mark_read: false, show_pictures: true, light_mail: true, ..Settings::default() };
        write_settings(&path, &changed).unwrap();
        assert_eq!(read_settings(&path), Ok(changed));
        std::fs::write(&path, "mark_read = 3").unwrap();
        assert!(read_settings(&path).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn keeps_changes_while_offline_and_sends_them_in_order() {
        let (mut engine, mut events) = Engine::new(Some(Store::in_memory().unwrap()), test_vault()).unwrap();
        let account = engine.add(backends(Some("offline")), Some("a@x".into()));
        assert!(matches!(events.blocking_recv(), Some((_, Event::SecretNeeded(_)))));
        let ids = vec!["7".to_string()];
        engine.send(account, Command::Move("INBOX".into(), ids.clone(), "Trash".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Moved("INBOX".into(), ids, Ok(())))));
        engine.send(account, Command::SetRead("INBOX".into(), "8".into(), true));
        assert_eq!(events.blocking_recv(), Some((account, Event::Read("INBOX".into(), "8".into(), true))));
        let store = engine.store().unwrap();
        let kinds = |store: &Store| store.waiting("a@x").unwrap().into_iter().map(|kept| kept.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&store), ["move", "read"]);
        engine.sign_in(account, "right".into());
        engine.send(account, Command::Search("INBOX".into(), "x".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Changed)));
        assert_eq!(events.blocking_recv(), Some((account, Event::Found("INBOX".into(), "x".into(), Vec::new()))));
        assert!(kinds(&store).is_empty());
    }

    #[test]
    fn asks_for_secret_then_retries() {
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        let account = engine.add(backends(None), None);
        assert_eq!(events.blocking_recv(), Some((account, Event::SecretNeeded(None))));
        engine.sign_in(account, "wrong".into());
        engine.send(account, Command::Refresh);
        assert_eq!(events.blocking_recv(), Some((account, Event::SecretNeeded(Some("wrong password".into())))));
        engine.sign_in(account, "right".into());
        engine.send(account, Command::Refresh);
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
        engine.send(account, Command::Body("INBOX".into(), "7".into()));
        assert_eq!(
            events.blocking_recv(),
            Some((account, Event::Body("INBOX".into(), "7".into(), Box::new(MessageBody::plain("body 7")))))
        );
        engine.send(account, Command::Messages("Spam".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Failed("no Spam".into()))));
        engine.send(account, Command::Search("INBOX".into(), "café".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Found("INBOX".into(), "café".into(), Vec::new()))));
        // A folder that fails leaves the others' results.
        engine.send(account, Command::SearchFolders(vec!["Spam".into(), "INBOX".into()], "plan".into()));
        let found = vec![("INBOX".to_string(), MessageSummary { id: "7".into(), ..MessageSummary::default() })];
        assert_eq!(events.blocking_recv(), Some((account, Event::FoundIn("plan".into(), found))));
        engine.send(account, Command::SearchFolders(vec!["Spam".into()], "plan".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Failed("no Spam".into()))));
        engine.send(account, Command::SetRead("INBOX".into(), "7".into(), true));
        assert_eq!(events.blocking_recv(), Some((account, Event::Read("INBOX".into(), "7".into(), true))));
        engine.send(account, Command::SetRead("Spam".into(), "7".into(), false));
        assert_eq!(events.blocking_recv(), Some((account, Event::Failed("no Spam".into()))));
        let ids = vec!["7".to_string()];
        engine.send(account, Command::Move("INBOX".into(), ids.clone(), "Trash".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Moved("INBOX".into(), ids.clone(), Ok(())))));
        engine.send(account, Command::Move("INBOX".into(), ids.clone(), "Gone".into()));
        let refused = Event::Moved("INBOX".into(), ids.clone(), Err("no Gone".into()));
        assert_eq!(events.blocking_recv(), Some((account, refused)));
        engine.send(account, Command::Calendar(10, 20));
        let Some((_, Event::Calendar(10, 20, calendars, found))) = events.blocking_recv() else {
            panic!("no calendar")
        };
        assert_eq!((calendars.len(), found.len(), found[0].title.as_str(), found[0].end), (1, 1, "home", 20));
        engine.send(account, Command::Contacts);
        assert_eq!(events.blocking_recv(), Some((account, Event::SecretNeeded(Some("contacts refused".into())))));
    }

    #[test]
    fn leaves_mail_alone_when_mail_is_off() {
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        let account = engine.start(backends(Some("right")), None, None, false, None, false);
        engine.send(account, Command::Messages("INBOX".into()));
        engine.send(account, Command::Calendar(10, 20));
        let Some((_, Event::Calendar(10, 20, ..))) = events.blocking_recv() else { panic!("mail came first") };
        let event = CalendarEvent { title: "Lunch".into(), ..CalendarEvent::default() };
        engine.send(account, Command::SaveEvent(None, event.clone(), false));
        assert_eq!(events.blocking_recv(), Some((account, Event::EventChanged(Ok(())))));
        let old = CalendarEvent { version: "old".into(), ..event };
        engine.send(account, Command::SaveEvent(Some(old.clone()), old, false));
        let refused = Event::EventChanged(Err(sm_core::changed_elsewhere().to_string()));
        assert_eq!(events.blocking_recv(), Some((account, refused)));
    }

    #[test]
    fn shows_stored_data_first_then_syncs() {
        let store = Store::in_memory().unwrap();
        let stale = vec![Folder {
            id: "INBOX".into(),
            name: "Inbox".into(),
            role: None,
            unread: 9,
            total: 9,
            children: Vec::new(),
        }];
        store.set_folders("a@x", &stale).unwrap();
        store.set_body("a@x", "INBOX", "7", &MessageBody::plain("stored body")).unwrap();
        let (mut engine, mut events) = Engine::new(Some(store), test_vault()).unwrap();
        let account = engine.add(backends(Some("right")), Some("a@x".into()));
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(stale))));
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
        engine.send(account, Command::Body("INBOX".into(), "7".into()));
        engine.send(account, Command::Body("INBOX".into(), "8".into()));
        assert_eq!(
            events.blocking_recv(),
            Some((account, Event::Body("INBOX".into(), "7".into(), Box::new(MessageBody::plain("stored body")))))
        );
        assert_eq!(
            events.blocking_recv(),
            Some((account, Event::Body("INBOX".into(), "8".into(), Box::new(MessageBody::plain("body 8")))))
        );
        engine.send(account, Command::Refresh);
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
    }

    #[test]
    fn calendar_and_messages_do_not_wait_for_folders() {
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        let account = engine.add(backends(Some("stuck")), None);
        engine.send(account, Command::Calendar(10, 20));
        assert!(matches!(events.blocking_recv(), Some((_, Event::Calendar(10, 20, _, _)))));
        engine.send(account, Command::Body("INBOX".into(), "3".into()));
        assert_eq!(
            events.blocking_recv(),
            Some((account, Event::Body("INBOX".into(), "3".into(), Box::new(MessageBody::plain("body 3")))))
        );
        let empty = Backends::<Locked, Locked, Locked> { calendar: None, contacts: None, ..backends(Some("stuck")) };
        let bare = engine.add(empty, None);
        engine.send(bare, Command::Contacts);
        assert_eq!(events.blocking_recv(), Some((bare, Event::Contacts(Vec::new()))));
        engine.send(bare, Command::DeleteEvent(CalendarEvent::default(), false));
        let off = Event::EventChanged(Err("this account's calendars are turned off.".into()));
        assert_eq!(events.blocking_recv(), Some((bare, off)));
    }

    fn token_server(replies: &'static [(&'static str, &'static str)]) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let (sender, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (status, json) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let (mut line, mut length) = (String::new(), 0);
                while reader.read_line(&mut line).unwrap() > 2 {
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                sender.send(String::from_utf8(body).unwrap()).unwrap();
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        (url, received)
    }

    #[test]
    fn reads_outlook_accounts_without_imap_settings() {
        let outlook = r#"
            [[account]]
            name = "Outlook"
            address = "ada@outlook.com"
            color = 0x0F6CBD
            icon = "outlook"
            oauth = { provider = "microsoft", client_id = "app" }
        "#;
        let accounts = parse_accounts(outlook).unwrap();
        assert!(accounts[0].imap.is_none() && microsoft(&accounts[0]));
        let broken = outlook.replace("microsoft", "google");
        assert_eq!(
            parse_accounts(&broken).unwrap_err(),
            r#"Outlook needs imap settings, or oauth with provider = "microsoft""#
        );
    }

    #[test]
    fn asks_microsoft_for_the_scopes_again_and_keeps_its_new_refresh_token() {
        let (token, sent) =
            token_server(&[("200 OK", r#"{"access_token":"right","refresh_token":"r2","expires_in":3600}"#)]);
        let client = sm_auth::Client {
            provider: sm_auth::Provider::Microsoft,
            authorize: String::new(),
            token,
            scope: "offline_access Mail.ReadWrite".into(),
            id: "app".into(),
            secret: None,
        };
        let fresh = tokio::runtime::Runtime::new().unwrap().block_on(sm_auth::refresh(&client, "r1")).unwrap();
        assert_eq!(fresh.refresh.as_deref(), Some("r2"));
        let body = sent.recv().unwrap();
        assert!(body.contains("scope=offline_access+Mail.ReadWrite") && body.contains("refresh_token=r1"), "{body}");
    }

    #[test]
    fn renews_the_sign_in_once_then_asks_for_it() {
        let (token, sent) = token_server(&[
            ("200 OK", r#"{"access_token":"right","expires_in":3600}"#),
            (
                "400 Bad Request",
                r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
            ),
        ]);
        let stale = Tokens {
            access: "stale".into(),
            refresh: Some("r1".into()),
            expires: Instant::now() + std::time::Duration::from_secs(600),
        };
        let login = Login {
            provider: "Test",
            client: sm_auth::Client {
                provider: sm_auth::Provider::Google,
                authorize: String::new(),
                token,
                scope: String::new(),
                id: "app".into(),
                secret: None,
            },
            user: None,
            vault: test_vault(),
            stored: OnceCell::new(),
            current: Mutex::new(Some(stale)),
        };
        let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
        let account = engine.start(backends(None), None, None, false, Some(login), true);
        assert_eq!(engine.signs_in_with(account), Some("Test"));
        assert_eq!(events.blocking_recv(), Some((account, Event::Folders(inbox()))));
        assert!(sent.recv().unwrap().contains("refresh_token=r1"));
        engine.send(account, Command::Body("INBOX".into(), "7".into()));
        assert_eq!(
            events.blocking_recv(),
            Some((account, Event::Body("INBOX".into(), "7".into(), Box::new(MessageBody::plain("body 7")))))
        );
        engine.send(account, Command::Contacts);
        assert_eq!(
            events.blocking_recv(),
            Some((account, Event::SecretNeeded(Some("invalid_grant: Token has been expired or revoked.".into()))))
        );
        assert!(sent.try_recv().unwrap().contains("refresh_token=r1"));
        assert!(sent.try_recv().is_err());
    }
}
