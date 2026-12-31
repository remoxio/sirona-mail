mod account_file;
mod ai;
mod autoconfig;
mod config;
mod files;
mod profile;
mod searches;
mod share;
mod site_icon;
pub mod update;
mod vault;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use account_file::{move_account, put_account, remove_account};
pub use autoconfig::{Found, find};
pub use config::*;
pub use files::safe_name;
pub use profile::{Profile, STORE_FILE, knock, write_atomic};
use serde::{Deserialize, Serialize};
pub use share::{Unpacked, missing, pack, qr_svg, share_code, unpack};
pub use site_icon::{contact_photo, icon_mark, icon_png};
use sm_auth::Tokens;
pub use sm_auth::{OAuthSettings, Provider};
use sm_core::{
    Attachment, AutoReply, Calendar, CalendarBackend, CalendarEvent, Category, Contact, ContactBackend, Error, Folder,
    FolderChange, Identity, MailBackend, Mailbox, MessageBody, MessageSummary, NewAttachment, Note, Outgoing, Reply,
    Rule, SharedMailbox, Task,
};
use sm_dav::DavBackend;
pub use sm_dav::{DavSettings, Invitation, contacts_text, file_events, invitation, reply_text};
use sm_ews::EwsBackend;
pub use sm_ews::EwsSettings;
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
// The vault's name for the directory's password.
pub const DIRECTORY_SECRET: &str = "directory";
// The vault's name for the model server's key.
pub const AI_SECRET: &str = "ai";
// Routers drop idle connections after a few minutes.
const WATCH: Duration = Duration::from_secs(5 * 60);
// Kept changes are tried again this often while the server cannot be reached.
const AGAIN: Duration = Duration::from_secs(60);
// A feed is fetched again after this long.
const FEED_AGE: Duration = Duration::from_secs(60 * 60);
pub(crate) const KEYRING_SERVICE: &str = "Sirona Mail";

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
    Tasks,
    // Who asks, about whom, from, to.
    FreeBusy(Mailbox, Vec<String>, i64, i64),
    // Before, after.
    SaveTask(Option<Task>, Task),
    DeleteTask(Task),
    Notes,
    SaveNote(Option<Note>, Note),
    DeleteNote(Note),
    // A calendar's id and an `.ics` file.
    ImportEvents(String, PathBuf),
    ExportEvents(String, PathBuf),
    // An invitation's text answered (none: a cancelled event taken out), as this address.
    AnswerInvitation(String, Option<Reply>, Mailbox),
    // How an invitation stands in the calendar: its text, its message's id, and this address.
    Standing(String, String, Mailbox),
    // A guest's reply, for the organizer at this address.
    TakeReply(String, Mailbox),
    Contacts,
    // The contact as read (none: a new one) and as it should be.
    SaveContact(Option<Contact>, Contact),
    // A `.vcf` file.
    ImportContacts(PathBuf),
    ExportContacts(PathBuf),
    DeleteContact(Contact),
    // People in the organization's directory.
    Directory(String),
    // The folders and the query.
    Search(Vec<String>, String),
    SetRead(String, String, bool),
    Flag(String, Vec<String>, bool),
    Move(String, Vec<String>, String),
    // For good.
    Delete(String, Vec<String>),
    // Gmail: folder, messages, the label's folder, add or take away.
    Label(String, Vec<String>, String, bool),
    // A category put on the mail, or taken off.
    Categorize(String, Vec<String>, String, bool),
    Attachment(String, String, Attachment),
    // Composer number for routing the answer.
    Send(u64, Outgoing),
    // Composer number; the message's `draft` is the copy it replaces.
    SaveDraft(u64, Outgoing),
    DeleteDraft(String),
    ChangeFolder(FolderChange),
    Identities,
    // An own address and the HTML its server keeps for it.
    SetSignature(String, String),
    Categories,
    SaveCategory(Category),
    DeleteCategory(String),
    AutoReply,
    SetAutoReply(AutoReply),
    // The room these folders take.
    Storage(Vec<String>),
    // Others' mailboxes the server says this sign-in opens.
    SharedMailboxes,
    Rules,
    // Mail files put into a folder.
    Import(String, Vec<PathBuf>),
    // The rule as read, if changed, and as it is to be.
    SaveRule(Option<Rule>, Rule),
    DeleteRule(Rule),
    // The two trade places; the first match wins.
    SwapRules(Rule, Rule),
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
    // The invitation's text; none when it is not in the calendar or could not be asked.
    Standing(String, Option<sm_core::Standing>),
    // True when a guest's reply changed an event.
    ReplyTaken(bool),
    Contacts(Vec<Contact>),
    ContactChanged(Result<(), String>),
    // The query, the people found.
    Directory(String, Result<Vec<Contact>, String>),
    // The query and what some folders have.
    Found(String, sm_core::wide_search::Found),
    // No more comes for these folders and the query.
    Searched(Vec<String>, String),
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
    SignatureSaved(Result<(), String>),
    // None where the server keeps no list.
    Categories(Result<Option<Vec<Category>>, String>),
    CategorySaved(Result<(), String>),
    AutoReply(Result<AutoReply, String>),
    Storage(Result<sm_core::Storage, String>),
    SharedMailboxes(Result<Vec<SharedMailbox>, String>),
    // Ok(None): the server keeps no rules, so the app runs them.
    // The folder, and how many went in.
    Imported(String, Result<usize, String>),
    // What an `.ics` import or export did, to tell.
    CalendarFile(Result<String, String>),
    ContactsFile(Result<String, String>),
    // Saved; the invitation in it is for the app to mail, as the server will not.
    Invite(Vec<String>),
    Tasks(Result<sm_core::Tasks, String>),
    TaskChanged(Result<(), String>),
    Notes(Result<Vec<Note>, String>),
    // "tasks" or "notes": the server doesn't offer it to this account.
    Unoffered(&'static str),
    NoteChanged(Result<(), String>),
    FreeBusy(Result<Vec<sm_core::Busy>, String>),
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
    // A long search holds up nothing else.
    pub searches: M,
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
    searches: UnboundedSender<Input>,
    wanted: searches::Wanted,
    shared: Shared,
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
            // Downloads run here, not ahead of message opens.
            Command::Refresh
            | Command::Attachment(..)
            | Command::ChangeFolder(_)
            | Command::Import(..)
            | Command::Storage(_) => Some(&self.folders),
            Command::Search(..) => Some(&self.searches),
            Command::Messages(_)
            | Command::Body(..)
            | Command::SetRead(..)
            | Command::Flag(..)
            | Command::Move(..)
            | Command::Delete(..)
            | Command::Label(..)
            | Command::Categorize(..) => Some(&self.messages),
            Command::Send(..) | Command::SaveDraft(..) | Command::DeleteDraft(_) => Some(&self.outbox),
            Command::Calendar(..)
            | Command::SaveEvent(..)
            | Command::DeleteEvent(..)
            | Command::SaveCalendar(..)
            | Command::DeleteCalendar(..)
            | Command::CheckFeed(..)
            | Command::ImportEvents(..)
            | Command::ExportEvents(..)
            | Command::Tasks
            | Command::FreeBusy(..)
            | Command::SaveTask(..)
            | Command::DeleteTask(_)
            | Command::Notes
            | Command::SaveNote(..)
            | Command::DeleteNote(_)
            | Command::AnswerInvitation(..)
            | Command::Standing(..)
            | Command::TakeReply(..) => self.calendar.as_ref(),
            Command::Contacts
            | Command::SaveContact(..)
            | Command::DeleteContact(_)
            | Command::Directory(_)
            | Command::ImportContacts(_)
            | Command::ExportContacts(_) => self.contacts.as_ref(),
            Command::Identities | Command::SetSignature(..) => self.settings.as_ref().or(Some(&self.messages)),
            Command::SharedMailboxes | Command::Categories | Command::SaveCategory(_) | Command::DeleteCategory(_) => {
                Some(&self.messages)
            }
            // Gmail's filters and vacation are in its API; other servers keep them beside the mail.
            Command::Rules
            | Command::SaveRule(..)
            | Command::DeleteRule(_)
            | Command::SwapRules(..)
            | Command::AutoReply
            | Command::SetAutoReply(_) => self.settings.as_ref().or(Some(&self.messages)),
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

    // Where files for the desktop to open are kept; old ones are pruned.
    pub fn files(&self) -> Option<&std::path::Path> {
        self.files.as_deref()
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
        self.start(backends, address, None, None, None, true)
    }

    pub fn add_account(&mut self, account: &AccountConfig) -> usize {
        // A shared mailbox signs in as its owner.
        let (user, shared) =
            (account.owner.clone().unwrap_or_else(|| account.address.clone()), account.owner.is_some());
        let login =
            account.oauth.as_ref().map(|settings| Login::new(settings, Some(user.clone()), self.vault.clone(), shared));
        if let Some(pop3) = &account.pop3 {
            let smtp = account.smtp.clone().or_else(|| sm_smtp::known(&pop3.host, &account.address));
            // Beside attachments/, in the profile.
            let marks = self.files.as_deref().and_then(Path::parent);
            let marks = marks.map(|dir| dir.join(format!("pop3-{}.json", files::safe_name(&account.address))));
            return self.start_plain(account, login, || Pop3Backend::new(pop3.clone(), smtp.clone(), marks.clone()));
        }
        if let Some(jmap) = &account.jmap {
            let jmap = JmapSettings { account: shared.then(|| account.place.clone()), ..jmap.clone() };
            return self.start_plain(account, login, || JmapBackend::new(jmap.clone()));
        }
        if let Some(ews) = &account.ews {
            let ews = EwsSettings { mailbox: shared.then(|| account.address.clone()), ..ews.clone() };
            let ews = || EwsBackend::new(ews.clone());
            let backends = Backends {
                folders: ews(),
                messages: ews(),
                searches: ews(),
                outbox: ews(),
                calendar: account.calendar_server().then(ews),
                contacts: account.contacts.then(ews),
                watch: account.mail.then(ews),
                settings: None,
                subscriptions: account.subscriptions.clone(),
            };
            let (address, sender) = (Some(account.address.clone()), account.sender.clone());
            let index = self.start(backends, address, sender, Some(user), login, account.mail);
            if account.mail {
                self.send(index, Command::Identities);
                self.send(index, Command::Categories);
            }
            return index;
        }
        let graph = || GraphBackend::shared(shared.then(|| account.address.clone()));
        let imap = match &account.imap {
            Some(imap) if !microsoft(account) => imap.clone(),
            _ => {
                let backends = Backends {
                    folders: graph(),
                    messages: graph(),
                    searches: graph(),
                    outbox: graph(),
                    calendar: account.calendar_server().then(graph),
                    contacts: account.contacts.then(graph),
                    watch: account.mail.then(graph),
                    settings: None,
                    subscriptions: account.subscriptions.clone(),
                };
                let (address, sender) = (Some(account.address.clone()), account.sender.clone());
                let index = self.start(backends, address, sender, Some(user), login, account.mail);
                // The mailbox's main address, which may differ from the sign-in name.
                if !shared && account.mail {
                    self.send(index, Command::Identities);
                    self.send(index, Command::Categories);
                }
                return index;
            }
        };
        let oauth = account.oauth.is_some();
        let google = account.oauth.as_ref().is_some_and(|oauth| oauth.provider == Provider::Google);
        let imap = ImapSettings { oauth, root: shared.then(|| account.place.clone()), ..imap };
        let dav = |settings: &Option<DavSettings>, on: bool| {
            settings.clone().filter(|_| on).map(|settings| DavBackend::new(DavSettings { oauth, ..settings }))
        };
        let smtp = account.smtp.clone().or_else(|| sm_smtp::known(&imap.host, &user));
        let backends = Backends {
            folders: ImapBackend::new(imap.clone()),
            messages: ImapBackend::new(imap.clone()),
            searches: ImapBackend::new(imap.clone()),
            outbox: ImapBackend::new(imap.clone()).with_smtp(smtp),
            calendar: dav(&account.caldav, account.calendar_server()),
            contacts: dav(&account.carddav, account.contacts),
            watch: account.mail.then(|| ImapBackend::new(imap)),
            settings: google.then(GmailSettings::default),
            subscriptions: account.subscriptions.clone(),
        };
        self.start(backends, Some(account.address.clone()), account.sender.clone(), Some(user), login, account.mail)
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
            searches: backend(),
            outbox: backend(),
            calendar: dav(&account.caldav, account.calendar_server()),
            contacts: dav(&account.carddav, account.contacts),
            watch: account.mail.then(&backend),
            settings: None,
            subscriptions: account.subscriptions.clone(),
        };
        let user = account.owner.clone().unwrap_or_else(|| account.address.clone());
        let (address, sender) = (Some(account.address.clone()), account.sender.clone());
        let index = self.start(backends, address, sender, Some(user), login, account.mail);
        if account.mail {
            self.send(index, Command::Identities);
        }
        index
    }

    fn start<M, C, P>(
        &mut self,
        backends: Backends<M, C, P>,
        address: Option<String>,
        sender: Option<String>,
        // The keyring's name for the password: the owner's for a shared mailbox.
        keyring: Option<String>,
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
            secret_name: keyring.filter(|_| login.is_none()),
            vault: self.vault.clone(),
            secret: Arc::new(OnceCell::new()),
            login: login.clone(),
            store: self.store.clone().zip(address.clone()),
            events: self.events.clone(),
        };
        let files = self.files.clone().zip(address.clone());
        let name = sender.clone().unwrap_or_else(|| whoami::realname().unwrap_or_default());
        let fallback = whoami::realname().unwrap_or_default();
        let wanted = searches::Wanted::default();
        let searches =
            searches::Searches { backend: backends.searches, wanted: wanted.clone(), shared: shared.clone() };
        let handle = Handle {
            from: Mailbox { name, address: address.clone().unwrap_or_default() },
            address,
            folders: self.spawn(Mail(backends.folders, files), &shared, Duty::SavesSecret),
            messages: self.spawn(Mail(backends.messages, None), &shared, Duty::KeepsChanges),
            searches: self.spawn(searches, &shared, Duty::Plain),
            wanted,
            shared: shared.clone(),
            outbox: self.spawn(Mail(backends.outbox, None), &shared, Duty::Plain),
            calendar: backends.calendar.map(|calendar| {
                self.spawn(Calendars(calendar, backends.subscriptions, HashMap::new()), &shared, Duty::KeepsTasks)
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

    // Signs in to the account's IMAP and SMTP servers with this password; others are not checked.
    pub fn check_account(
        &self,
        account: AccountConfig,
        password: String,
    ) -> tokio::task::JoinHandle<Result<(), String>> {
        self.runtime.spawn(async move {
            let limit = Duration::from_secs(30);
            if let Some(imap) = account.imap.clone() {
                let username = imap.username.clone();
                let mut backend = sm_imap::ImapBackend::new(imap);
                backend.set_secret(password.clone());
                let listed = tokio::time::timeout(limit, backend.folders()).await;
                match listed {
                    Err(_) => return Err("The mail server did not answer in time.".into()),
                    Ok(Err(Error::Auth(reason))) => {
                        let reason = reason.map(|reason| format!(": {reason}")).unwrap_or_default();
                        return Err(format!("The mail server did not take {username} and this password{reason}."));
                    }
                    Ok(Err(error)) => return Err(format!("The mail server could not be reached: {error}")),
                    Ok(Ok(_)) => {}
                }
                if let Some(smtp) = &account.smtp {
                    let username = smtp.username.clone().unwrap_or(username);
                    match tokio::time::timeout(limit, sm_smtp::check(smtp, &username, &password)).await {
                        Err(_) => return Err("The sending server did not answer in time.".into()),
                        Ok(Err(error)) => return Err(format!("The sending server refused: {error}")),
                        Ok(Ok(())) => {}
                    }
                }
            }
            Ok(())
        })
    }

    // People in the company directory; nothing when none is set.
    pub fn search_directory(
        &self,
        settings: Option<sm_ldap::LdapSettings>,
        password: Option<String>,
        query: String,
    ) -> tokio::task::JoinHandle<Result<Vec<Contact>, String>> {
        self.runtime.spawn(async move {
            let Some(settings) = settings.filter(|settings| !settings.url.is_empty()) else { return Ok(Vec::new()) };
            sm_ldap::search(&settings, password.as_deref(), &query, 50).await.map_err(|error| error.to_string())
        })
    }

    // A model's answer; the key comes from the vault.
    pub fn ask_ai(&self, endpoint: String, body: String) -> tokio::task::JoinHandle<Result<String, String>> {
        let vault = self.vault.clone();
        self.runtime.spawn(async move {
            let key = stored_secret(&vault, AI_SECRET.to_string()).await;
            ai::ask(&endpoint, key, body).await
        })
    }

    // A key typed but not yet saved goes before the vault's.
    pub fn ai_models(
        &self,
        endpoint: String,
        typed: Option<String>,
    ) -> tokio::task::JoinHandle<Result<Vec<String>, String>> {
        let vault = self.vault.clone();
        self.runtime.spawn(async move {
            let key = match typed {
                Some(key) => Some(key),
                None => stored_secret(&vault, AI_SECRET.to_string()).await,
            };
            ai::models(&endpoint, key).await
        })
    }

    pub fn newer_release(&self) -> tokio::task::JoinHandle<Option<update::Release>> {
        self.runtime.spawn(update::newer_release())
    }

    pub fn download_dictionary(
        &self,
        language: String,
        folder: PathBuf,
    ) -> tokio::task::JoinHandle<Result<(), String>> {
        self.runtime.spawn(update::download_dictionary(language, folder))
    }

    pub fn install_release(
        &self,
        release: update::Release,
    ) -> tokio::task::JoinHandle<Result<std::path::PathBuf, String>> {
        self.runtime.spawn(update::install(release))
    }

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

    // A small PNG of `domain`'s own icon.
    pub fn find_site_icon(&self, domain: String) -> tokio::task::JoinHandle<Option<Vec<u8>>> {
        self.runtime.spawn(async move { site_icon::site_icon(&domain).await })
    }

    // The photo the account signs in with (Google, Microsoft), as a small PNG.
    pub fn find_account_photo(&self, address: &str) -> Option<tokio::task::JoinHandle<Option<Vec<u8>>>> {
        let handle = self.accounts.iter().find(|handle| handle.address.as_deref() == Some(address))?;
        let login = handle.login.clone()?;
        Some(self.runtime.spawn(async move {
            let token = login.token(false).await.ok()?;
            site_icon::account_photo(login.client.provider, &token).await
        }))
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
                | Command::ImportEvents(..)
                | Command::ExportEvents(..)
                | Command::Tasks
                | Command::FreeBusy(..)
                | Command::SaveTask(..)
                | Command::DeleteTask(_)
                | Command::Notes
                | Command::SaveNote(..)
                | Command::DeleteNote(_)
                | Command::AnswerInvitation(..)
                | Command::Standing(..)
                | Command::TakeReply(..)
        );
        let contacts = matches!(
            command,
            Command::Contacts
                | Command::SaveContact(..)
                | Command::DeleteContact(_)
                | Command::Directory(_)
                | Command::ImportContacts(_)
                | Command::ExportContacts(_)
        );
        if !handle.mail && !calendar && !contacts && !matches!(command, Command::Send(..)) {
            return;
        }
        if let Command::Search(..) = command {
            let (wanted, shared) = (handle.wanted.clone(), handle.shared.clone());
            self.runtime.spawn(searches::begin(command, wanted, shared, handle.searches.clone()));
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
                    | Command::CheckFeed(..)
                    | Command::ImportEvents(..)
                    | Command::ExportEvents(..)
                    | Command::Tasks
                    | Command::FreeBusy(..)
                    | Command::SaveTask(..)
                    | Command::DeleteTask(_)
                    | Command::Notes
                    | Command::SaveNote(..)
                    | Command::DeleteNote(_) => "this account's calendars are turned off.",
                    Command::SaveContact(..)
                    | Command::DeleteContact(_)
                    | Command::Directory(_)
                    | Command::ImportContacts(_)
                    | Command::ExportContacts(_) => "this account's contacts are turned off.",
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
            Some(&handle.searches),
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
        let Some(login) = handle.login.clone() else { return };
        let Some(hint) = login.user.clone().or_else(|| handle.address.clone()) else { return };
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
                Err(error @ (Error::Other(_) | Error::Offline(_) | Error::Unoffered(_))) => {
                    Event::SecretNeeded(Some(error.to_string()))
                }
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
    fn new(settings: &OAuthSettings, user: Option<String>, vault: Arc<Vault>, shared: bool) -> Self {
        Self {
            provider: settings.provider.name(),
            client: if shared { settings.shared_client() } else { settings.client() },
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
            Command::AutoReply => Event::AutoReply(Ok(self.0.auto_reply().await?)),
            Command::Storage(folders) => Event::Storage(Ok(self.0.storage(&folders).await?)),
            Command::SharedMailboxes => Event::SharedMailboxes(Ok(self.0.shared_mailboxes().await?)),
            Command::Identities => Event::Identities(self.0.identities().await?),
            Command::Categories => Event::Categories(Ok(self.0.categories().await?)),
            Command::SaveCategory(category) => {
                self.0.save_category(&category).await?;
                Event::CategorySaved(Ok(()))
            }
            Command::DeleteCategory(name) => {
                self.0.delete_category(&name).await?;
                Event::CategorySaved(Ok(()))
            }
            Command::SetSignature(address, html) => {
                self.0.set_signature(&address, &html).await?;
                Event::SignatureSaved(Ok(()))
            }
            Command::SetAutoReply(reply) => Event::AutoReply(Ok(self.0.set_auto_reply(&reply).await?)),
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
            Command::SwapRules(first, second) => {
                self.0.swap_rules(&first, &second).await?;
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
            Command::Categorize(folder, ids, name, add) => {
                self.0.categorize(&folder, &ids, &name, add).await?;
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
                let texts: Vec<String> = std::iter::from_fn(|| self.0.take_invitation()).collect();
                Ok(if texts.is_empty() { Event::EventChanged(Ok(())) } else { Event::Invite(texts) })
            }
            Command::DeleteEvent(event, series) => {
                self.0.delete_event(&event, series).await?;
                let texts: Vec<String> = std::iter::from_fn(|| self.0.take_invitation()).collect();
                Ok(if texts.is_empty() { Event::EventChanged(Ok(())) } else { Event::Invite(texts) })
            }
            Command::SaveCalendar(before, calendar) => {
                self.0.save_calendar(before.as_ref(), &calendar).await?;
                Ok(Event::EventChanged(Ok(())))
            }
            Command::DeleteCalendar(calendar) => {
                self.0.delete_calendar(&calendar).await?;
                Ok(Event::EventChanged(Ok(())))
            }
            Command::ImportEvents(calendar, file) => {
                let text = tokio::fs::read_to_string(&file)
                    .await
                    .map_err(|error| sm_core::other(format!("{}: {error}", file.display())))?;
                let events = sm_dav::file_events(&text);
                if events.is_empty() {
                    return Ok(Event::CalendarFile(Err(format!("{} holds no events", file.display()))));
                }
                if let [event] = events.as_slice() {
                    let kept = self.0.events(&calendar, event.start, event.end.max(event.start + 1)).await?;
                    if kept.iter().any(|known| (&known.title, known.start) == (&event.title, event.start)) {
                        return Ok(Event::CalendarFile(Ok("The event is already in the calendar.".into())));
                    }
                }
                for event in &events {
                    let event = CalendarEvent {
                        id: String::new(),
                        version: String::new(),
                        // Servers would mail an invitation to everyone named in the file.
                        organizer: None,
                        attendees: Vec::new(),
                        calendar: calendar.clone(),
                        ..event.clone()
                    };
                    self.0.save_event(None, &event, true).await?;
                }
                Ok(Event::CalendarFile(Ok(match events.len() {
                    1 => "1 event was added.".into(),
                    count => format!("{count} events were added."),
                })))
            }
            Command::ExportEvents(calendar, file) => {
                // shortcut: two years back and ahead, enough for a personal calendar; widen if asked.
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |now| now.as_secs() as i64);
                let mut events = self.0.events(&calendar, now - 730 * 86_400, now + 730 * 86_400).await?;
                events.sort_by_key(|event| event.start);
                let mut seen = std::collections::HashSet::new();
                events.retain(|event| seen.insert(event.id.clone()));
                let text = sm_dav::file_text(&events)?;
                tokio::fs::write(&file, text)
                    .await
                    .map_err(|error| sm_core::other(format!("{}: {error}", file.display())))?;
                Ok(Event::CalendarFile(Ok(match events.len() {
                    1 => "1 event was saved.".into(),
                    count => format!("{count} events were saved."),
                })))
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
            Command::Standing(text, message, me) => {
                let standing = self.0.standing(&text, &message, &me).await?;
                Ok(Event::Standing(text, standing))
            }
            Command::TakeReply(text, me) => Ok(Event::ReplyTaken(self.0.take_reply(&text, &me).await?)),
            Command::Tasks => {
                let (lists, mut tasks) = self.0.tasks().await?;
                if lists.is_empty() {
                    return Err(Error::Unoffered("no task lists".into()));
                }
                sm_core::task_order(&mut tasks);
                Ok(Event::Tasks(Ok((lists, tasks))))
            }
            Command::FreeBusy(me, addresses, start, end) => {
                let found = self.0.free_busy(&me, &addresses, start, end).await?;
                Ok(Event::FreeBusy(Ok(found)))
            }
            Command::SaveTask(before, task) => {
                self.0.save_task(before.as_ref(), &task).await?;
                Ok(Event::TaskChanged(Ok(())))
            }
            Command::DeleteTask(task) => {
                self.0.delete_task(&task).await?;
                Ok(Event::TaskChanged(Ok(())))
            }
            Command::Notes => {
                let mut notes = self.0.notes().await?;
                sm_core::note_order(&mut notes);
                Ok(Event::Notes(Ok(notes)))
            }
            Command::SaveNote(before, note) => {
                self.0.save_note(before.as_ref(), &note).await?;
                Ok(Event::NoteChanged(Ok(())))
            }
            Command::DeleteNote(note) => {
                self.0.delete_note(&note).await?;
                Ok(Event::NoteChanged(Ok(())))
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
            Command::Directory(query) => {
                let found = self.0.directory(&query).await?;
                Ok(Event::Directory(query, Ok(found)))
            }
            Command::DeleteContact(contact) => {
                self.0.delete_contact(&contact).await?;
                Ok(Event::ContactChanged(Ok(())))
            }
            Command::ImportContacts(file) => {
                let text = tokio::fs::read_to_string(&file)
                    .await
                    .map_err(|error| sm_core::other(format!("{}: {error}", file.display())))?;
                let csv = file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("csv"));
                let contacts = match csv {
                    true => sm_core::contacts_csv::csv_contacts(&text),
                    false => sm_dav::file_contacts(&text),
                };
                if contacts.is_empty() {
                    return Ok(Event::ContactsFile(Err(format!("{} holds no contacts", file.display()))));
                }
                for contact in &contacts {
                    self.0.save_contact(None, contact).await?;
                }
                Ok(Event::ContactsFile(Ok(match contacts.len() {
                    1 => "1 contact was added.".into(),
                    count => format!("{count} contacts were added."),
                })))
            }
            Command::ExportContacts(file) => {
                let contacts = self.0.contacts().await?;
                tokio::fs::write(&file, sm_dav::contacts_text(&contacts))
                    .await
                    .map_err(|error| sm_core::other(format!("{}: {error}", file.display())))?;
                Ok(Event::ContactsFile(Ok(match contacts.len() {
                    1 => "1 contact was saved.".into(),
                    count => format!("{count} contacts were saved."),
                })))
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
            Command::SetSignature(address, html) => {
                self.gmail.set_signature(&address, &html).await?;
                Event::SignatureSaved(Ok(()))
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

// The module a command belongs to, for those a server may not offer.
fn module_of(command: &Command) -> Option<&'static str> {
    match command {
        Command::Tasks | Command::SaveTask(..) | Command::DeleteTask(_) => Some("tasks"),
        Command::Notes | Command::SaveNote(..) | Command::DeleteNote(_) => Some("notes"),
        _ => None,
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
        Command::Label(folder, ids, ..) | Command::Categorize(folder, ids, ..) => {
            Some(Event::Labelled(folder.clone(), ids.clone(), Err(reason)))
        }
        Command::AutoReply | Command::SetAutoReply(_) => Some(Event::AutoReply(Err(reason))),
        Command::Storage(_) => Some(Event::Storage(Err(reason))),
        Command::SharedMailboxes => Some(Event::SharedMailboxes(Err(reason))),
        Command::Rules => Some(Event::Rules(Err(reason))),
        Command::Import(folder, _) => Some(Event::Imported(folder.clone(), Err(reason))),
        Command::ImportEvents(..) | Command::ExportEvents(..) => Some(Event::CalendarFile(Err(reason))),
        Command::ImportContacts(_) | Command::ExportContacts(_) => Some(Event::ContactsFile(Err(reason))),
        Command::SaveRule(..) | Command::DeleteRule(_) | Command::SwapRules(..) => {
            Some(Event::RuleChanged(Err(reason)))
        }
        Command::SaveEvent(..) | Command::DeleteEvent(..) | Command::SaveCalendar(..) | Command::DeleteCalendar(..) => {
            Some(Event::EventChanged(Err(reason)))
        }
        Command::CheckFeed(url) => Some(Event::FeedChecked(url.clone(), Err(reason))),
        Command::Tasks => Some(Event::Tasks(Err(reason))),
        Command::FreeBusy(..) => Some(Event::FreeBusy(Err(reason))),
        Command::SaveTask(..) | Command::DeleteTask(_) => Some(Event::TaskChanged(Err(reason))),
        Command::Notes => Some(Event::Notes(Err(reason))),
        Command::SaveNote(..) | Command::DeleteNote(_) => Some(Event::NoteChanged(Err(reason))),
        Command::SaveContact(..) | Command::DeleteContact(_) => Some(Event::ContactChanged(Err(reason))),
        Command::Directory(query) => Some(Event::Directory(query.clone(), Err(reason))),
        Command::AnswerInvitation(text, answer, _) => Some(Event::Answered(text.clone(), *answer, Err(reason))),
        Command::Standing(text, ..) => Some(Event::Standing(text.clone(), None)),
        // The composer falls back to the account's address.
        Command::Identities => Some(Event::Identities(Vec::new())),
        Command::SetSignature(..) => Some(Event::SignatureSaved(Err(reason))),
        Command::Categories => Some(Event::Categories(Err(reason))),
        Command::SaveCategory(_) | Command::DeleteCategory(_) => Some(Event::CategorySaved(Err(reason))),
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
        Command::Tasks => store.tasks(address)?.map(|tasks| Event::Tasks(Ok(tasks))),
        Command::Notes => store.notes(address)?.map(|notes| Event::Notes(Ok(notes))),
        Command::SaveContact(..)
        | Command::DeleteContact(_)
        | Command::SaveEvent(..)
        | Command::DeleteEvent(..)
        | Command::SaveCalendar(..)
        | Command::DeleteCalendar(..)
        | Command::CheckFeed(..)
        | Command::FreeBusy(..)
        | Command::Directory(_)
        | Command::SaveTask(..)
        | Command::DeleteTask(_)
        | Command::SaveNote(..)
        | Command::DeleteNote(_)
        | Command::ImportEvents(..)
        | Command::ExportEvents(..)
        | Command::ImportContacts(_)
        | Command::ExportContacts(_)
        | Command::AnswerInvitation(..)
        | Command::Standing(..)
        | Command::TakeReply(..)
        | Command::SetRead(..)
        | Command::Flag(..)
        | Command::Move(..)
        | Command::Delete(..)
        | Command::Label(..)
        | Command::Categorize(..)
        | Command::Attachment(..)
        | Command::Send(..)
        | Command::SaveDraft(..)
        | Command::DeleteDraft(_)
        | Command::ChangeFolder(_)
        | Command::Search(..)
        | Command::Identities
        | Command::SetSignature(..)
        | Command::Categories
        | Command::SaveCategory(_)
        | Command::DeleteCategory(_)
        | Command::AutoReply
        | Command::SetAutoReply(_)
        | Command::Storage(_)
        | Command::SharedMailboxes
        | Command::Rules
        | Command::Import(..)
        | Command::SaveRule(..)
        | Command::SwapRules(..)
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
        (_, Event::Tasks(Ok(tasks))) => store.set_tasks(address, tasks),
        (_, Event::Notes(Ok(notes))) => store.set_notes(address, notes),
        (_, Event::Read(folder, id, read)) => store.set_read(address, folder, id, *read),
        (_, Event::Flagged(folder, ids, flagged)) => store.set_flagged(address, folder, ids, *flagged),
        (_, Event::Moved(folder, ids, Ok(()))) => store.forget_messages(address, folder, ids),
        (Command::SaveTask(..) | Command::DeleteTask(_), Event::TaskChanged(Ok(()))) => {
            let Some((lists, mut tasks)) = store.tasks(address)? else { return Ok(()) };
            match command {
                Command::SaveTask(before, task) => sm_core::change_task(&mut tasks, before.as_ref(), Some(task)),
                Command::DeleteTask(task) => sm_core::change_task(&mut tasks, Some(task), None),
                _ => {}
            }
            store.set_tasks(address, &(lists, tasks))
        }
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
    // The same for tasks, on the calendar's worker.
    KeepsTasks,
}

// Which worker sends a kept change.
fn kept_by(kind: &str) -> Duty {
    match kind {
        "task" | "untask" => Duty::KeepsTasks,
        _ => Duty::KeepsChanges,
    }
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
        Command::Categorize(folder, ids, name, add) => {
            let kind = if *add { "category" } else { "uncategory" };
            (kept(kind, folder, ids, name.clone()), Event::Labelled(folder.clone(), ids.clone(), Ok(())))
        }
        // shortcut: a task made offline has no id yet, so changing it again before it is sent makes a second one.
        Command::SaveTask(before, task) => {
            let value = serde_json::to_string(&(before, task)).ok()?;
            (kept("task", &String::new(), &[], value), Event::TaskChanged(Ok(())))
        }
        Command::DeleteTask(task) => {
            (kept("untask", &String::new(), &[], serde_json::to_string(task).ok()?), Event::TaskChanged(Ok(())))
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
        "category" | "uncategory" => Command::Categorize(folder, ids, value, kind == "category"),
        "task" => {
            let (before, task) = serde_json::from_str(&value).ok()?;
            Command::SaveTask(before, task)
        }
        "untask" => Command::DeleteTask(serde_json::from_str(&value).ok()?),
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
async fn send_kept<W: Worker>(worker: &mut W, shared: &Shared, bearer: &mut Option<String>, duty: Duty) -> bool {
    let Some((store, address)) = &shared.store else { return true };
    let (mut sent, mut all) = (false, true);
    let waiting = logged(store.waiting(address)).unwrap_or_default();
    for waiting in waiting.into_iter().filter(|waiting| kept_by(&waiting.kind) == duty) {
        let number = waiting.number;
        if let Some(command) = waited(waiting) {
            match perform(worker, shared, bearer, &command).await {
                Ok(_) => sent = true,
                Err(Error::Other(reason) | Error::Unoffered(reason)) => {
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
    let mut held = matches!(duty, Duty::KeepsChanges | Duty::KeepsTasks) && shared.store.is_some();
    loop {
        let input = match held {
            true => match tokio::time::timeout(AGAIN, inputs.recv()).await {
                Ok(input) => input,
                Err(_) => {
                    held = !send_kept(&mut worker, &shared, &mut bearer, duty).await;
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
            held = !send_kept(&mut worker, &shared, &mut bearer, duty).await;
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
                    (None, _, Error::Unoffered(_)) if module_of(&command).is_some() => {
                        Event::Unoffered(module_of(&command).unwrap_or_default())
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
mod tests;
