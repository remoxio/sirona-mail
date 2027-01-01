use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub mod about;
pub mod ai;
pub mod autostart;
pub mod birthdays;
pub mod categories;
pub mod checks;
pub mod cleanup;
pub mod collected;
pub mod commands;
pub mod contacts_csv;
pub mod conversations;
pub mod dates;
pub mod dictionaries;
pub mod folder_tree;
pub mod import;
pub mod l10n;
pub mod links;
pub mod list_filter;
pub mod mime;
pub mod names;
pub mod outbox;
pub mod palette;
pub mod pdf;
pub mod preview;
pub mod print;
pub mod respond;
pub mod rich;
pub mod rules;
pub mod search;
pub mod signatures;
pub mod snooze;
pub mod storage;
pub mod templates;
pub mod tnef;
pub mod translate;
pub mod wide_search;
pub mod zoom;

pub use categories::Category;
pub use storage::Storage;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Date,
    From,
    Subject,
}

// Step timings on stderr when SIRONAMAIL_TIMING is set.
pub async fn timed<T>(what: impl FnOnce() -> String, work: impl Future<Output = T>) -> T {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("SIRONAMAIL_TIMING").is_some()) {
        return work.await;
    }
    let start = Instant::now();
    let result = work.await;
    eprintln!("{:>6} ms  {}", start.elapsed().as_millis(), what());
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FolderRole {
    Inbox,
    Drafts,
    Sent,
    Archive,
    Junk,
    Trash,
    All,
    Flagged,
    Important,
}

impl FolderRole {
    fn key(self) -> &'static str {
        match self {
            FolderRole::Inbox => "folder.role.inbox",
            FolderRole::Drafts => "folder.role.drafts",
            FolderRole::Sent => "folder.role.sent",
            FolderRole::Archive => "folder.role.archive",
            FolderRole::Junk => "folder.role.junk",
            FolderRole::Trash => "folder.role.trash",
            FolderRole::All => "folder.role.all",
            FolderRole::Flagged => "folder.role.flagged",
            FolderRole::Important => "folder.role.important",
        }
    }
}

// Well-known folders named in the app's language; in English the server's names stay.
pub fn name_folders(folders: &mut [Folder]) {
    if l10n::language() == "en" {
        return;
    }
    for folder in folders {
        if let Some(role) = folder.role {
            folder.name = l10n::tr(role.key());
        }
        name_folders(&mut folder.children);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub role: Option<FolderRole>,
    pub unread: u32,
    pub total: u32,
    pub children: Vec<Folder>,
}

// Gmail: folders are labels on one pile of mail.
pub fn labels(folders: &[Folder]) -> bool {
    let has = |role| folder_tree::with_role(folders, role).is_some();
    !has(FolderRole::Archive) && has(FolderRole::All)
}

#[derive(Clone, Debug)]
pub struct Account {
    pub name: String,
    pub address: String,
    pub color: u32,
    pub icon: String,
    pub folders: Vec<Folder>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageSummary {
    // IMAP UID in decimal, or Graph/EWS item id.
    pub id: String,
    pub from: String,
    // The sender's address, lowercase.
    pub from_address: String,
    pub subject: String,
    pub date: i64,
    pub preview: String,
    pub unread: bool,
    pub flagged: bool,
    pub attachments: bool,
    // To and Cc addresses, lowercase.
    pub to: Vec<String>,
    // Shared by a conversation's messages; empty when unknown.
    pub thread: String,
    // Outlook's categories, IMAP and JMAP keywords.
    pub categories: Vec<String>,
}

// Thunderbird's tags, $label1 to $label5.
pub const TAGS: [&str; 5] = ["Important", "Work", "Personal", "To Do", "Later"];

// An IMAP or JMAP keyword's name, if it is one people set: Thunderbird's tags get their names.
pub fn category(keyword: &str) -> Option<String> {
    const SYSTEM: [&str; 6] = ["junk", "nonjunk", "notjunk", "forwarded", "redirected", "nonphishing"];
    if let Some(number) = keyword.strip_prefix("$label").or_else(|| keyword.strip_prefix("$Label")) {
        return number.parse::<usize>().ok().and_then(|at| TAGS.get(at.checked_sub(1)?)).map(|name| name.to_string());
    }
    let system = keyword.starts_with(['$', '\\']) || SYSTEM.contains(&keyword.to_ascii_lowercase().as_str());
    (!system && !keyword.is_empty()).then(|| keyword.to_string())
}

// The keyword a category is kept under; None for a name no keyword can carry.
pub fn keyword(name: &str) -> Option<String> {
    if let Some(at) = TAGS.iter().position(|tag| *tag == name) {
        return Some(format!("$label{}", at + 1));
    }
    let atom = |c: char| c.is_ascii_graphic() && !"(){%*\"]\\".contains(c);
    (!name.is_empty() && name.chars().all(atom) && category(name).is_some()).then(|| name.to_string())
}

// One of a few steady colours for a category, from its name.
pub fn category_color(name: &str) -> u32 {
    const COLORS: [u32; 8] = [0xD13438, 0xCA5010, 0x986F0B, 0x498205, 0x038387, 0x0078D4, 0x8764B8, 0xC239B3];
    let sum = name.bytes().fold(0u32, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
    COLORS[sum as usize % COLORS.len()]
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageBody {
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    pub headers: Headers,
    // The iCalendar text of an invitation, reply or cancellation (iMIP).
    pub invitation: Option<String>,
}

// What a reply needs from the original.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Headers {
    pub from: Vec<Mailbox>,
    pub reply_to: Vec<Mailbox>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    // To and Cc as the mail itself has them, where the server names people's main addresses above.
    pub written_to: Vec<Mailbox>,
    pub written_cc: Vec<Mailbox>,
    // Without angle brackets.
    pub message_id: String,
    pub references: Vec<String>,
    // List-Unsubscribe as written, and whether List-Unsubscribe-Post offers one click.
    pub unsubscribe: String,
    pub one_click: bool,
    // Where the sender wants a read receipt, if asked.
    pub receipt_to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Respond {
    Reply,
    ReplyAll,
    Forward,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Original {
    pub respond: Respond,
    pub folder: String,
    pub id: String,
    pub message_id: String,
    pub references: Vec<String>,
    // Forwarded parts the user kept.
    pub attachments: Vec<Attachment>,
}

impl MessageBody {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    // IMAP section ("2.1") or Graph attachment id.
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mailbox {
    pub name: String,
    pub address: String,
}

// Those of `found` not in `known`, each once, in any case.
pub fn unknown_addresses(found: Vec<Mailbox>, mut known: Vec<String>) -> Vec<Mailbox> {
    let mut fresh = |mailbox: &Mailbox| {
        let new = !known.iter().any(|address| address.eq_ignore_ascii_case(&mailbox.address));
        known.push(mailbox.address.clone());
        new
    };
    found.into_iter().filter(|mailbox| fresh(mailbox)).collect()
}

// Err holds the first invalid entry.
pub fn parse_addresses(text: &str) -> std::result::Result<Vec<Mailbox>, String> {
    let mut entries = vec![String::new()];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            ',' | ';' if !quoted => entries.push(String::new()),
            _ => {
                quoted ^= c == '"';
                entries.last_mut().expect("starts with one").push(c);
            }
        }
    }
    let entries = entries.iter().map(|entry| entry.trim()).filter(|entry| !entry.is_empty());
    entries
        .map(|entry| {
            let (name, address) = match entry.rsplit_once('<') {
                Some((name, rest)) => (name.trim().trim_matches('"').trim(), rest.strip_suffix('>').unwrap_or("")),
                None => ("", entry),
            };
            let address = address.trim();
            let valid =
                address.rsplit_once('@').is_some_and(|(local, domain)| {
                    !local.is_empty() && !domain.is_empty() && !domain.starts_with('.') && !domain.ends_with('.')
                }) && !address.chars().any(|c| c.is_whitespace() || c.is_control() || "<>()[],;:\"\\".contains(c));
            match valid {
                true => Ok(Mailbox { name: name.to_string(), address: address.to_string() }),
                false => Err(entry.to_string()),
            }
        })
        .collect()
}

// Files are read at send time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outgoing {
    pub from: Mailbox,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub subject: String,
    pub text: String,
    // Formatted, beside `text`.
    pub html: Option<String>,
    pub files: Vec<PathBuf>,
    pub original: Option<Original>,
    // An iMIP reply sent beside the text.
    pub calendar: Option<String>,
    // Its copy in Drafts, replaced when saved again and removed once sent.
    pub draft: Option<String>,
    // Ask for a read receipt (Disposition-Notification-To).
    pub receipt: bool,
}

impl Outgoing {
    pub fn recipients(&self) -> impl Iterator<Item = &Mailbox> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FolderChange {
    // At the top without a parent.
    Create { parent: Option<String>, name: String },
    Rename { id: String, name: String },
    Move { id: String, parent: Option<String> },
    // With the folders in it.
    Delete { id: String },
    // Its messages gone for good.
    Empty { id: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewAttachment {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

// Microsoft Graph's calendar colours, by its names; offered for every account's calendars.
pub const CALENDAR_COLORS: [(&str, u32); 9] = [
    ("lightBlue", 0x4F9AE0),
    ("lightGreen", 0x5CB85C),
    ("lightOrange", 0xF0A04B),
    ("lightGray", 0x9E9E9E),
    ("lightYellow", 0xE5C02F),
    ("lightTeal", 0x3CB4B4),
    ("lightPink", 0xE36DA8),
    ("lightBrown", 0xA67C52),
    ("lightRed", 0xE05252),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub color: Option<u32>,
    pub writable: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Reply {
    #[default]
    Waiting,
    Accepted,
    Tentative,
    Declined,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attendee {
    pub mailbox: Mailbox,
    pub reply: Reply,
}

// How an invitation stands in the user's calendar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Standing {
    pub answer: Reply,
    // When the user answered, if the server tells.
    pub at: Option<i64>,
    pub attendees: Vec<Attendee>,
}

// Who is asked now: those asked before keep their answers, the new ones wait.
pub fn asked(before: &[Attendee], typed: Vec<Mailbox>) -> Vec<Attendee> {
    typed
        .into_iter()
        .map(|mailbox| {
            let known = before.iter().find(|old| old.mailbox.address.eq_ignore_ascii_case(&mailbox.address));
            Attendee { reply: known.map_or(Reply::Waiting, |old| old.reply), mailbox }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Repeat {
    #[default]
    Never,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
    Yearly,
    // A rule not shown here, or one not known for an event of a series; it stays as it is.
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CalendarEvent {
    // The server's: a CalDAV resource's address or a Graph event's id.
    pub id: String,
    pub calendar: String,
    pub title: String,
    pub location: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    // The series' rule, for each of its events.
    pub repeat: Repeat,
    // Every this many days, weeks, months or years; 0 means 1.
    pub every: u16,
    // The series' last day; none for no end.
    pub until: Option<chrono::NaiveDate>,
    pub notes: String,
    pub organizer: Option<Mailbox>,
    pub attendees: Vec<Attendee>,
    pub join: Option<String>,
    // Minutes before the start; none for no reminder.
    pub reminder: Option<i64>,
    pub show_as: ShowAs,
    // Others who see the calendar see only that the time is taken.
    pub private: bool,
    // The zone its times are written in, as `Europe/Budapest`; none for the computer's.
    pub zone: Option<String>,
    // The server's version as read, so a change made elsewhere meanwhile is not overwritten.
    pub version: String,
}

// How the time shows to those looking for a free one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShowAs {
    #[default]
    Busy,
    Free,
    Tentative,
    Away,
}

impl ShowAs {
    pub const ALL: [ShowAs; 4] = [ShowAs::Busy, ShowAs::Free, ShowAs::Tentative, ShowAs::Away];

    pub fn name(self) -> &'static str {
        match self {
            ShowAs::Busy => "Busy",
            ShowAs::Free => "Free",
            ShowAs::Tentative => "Tentative",
            ShowAs::Away => "Away",
        }
    }
}

impl CalendarEvent {
    // Another's invitation is answered, not edited; the organizer's changes go out as updates.
    pub fn editable(&self, me: &str) -> bool {
        self.attendees.is_empty()
            || self.organizer.as_ref().is_some_and(|organizer| organizer.address.eq_ignore_ascii_case(me))
    }

    pub fn repeats(&self) -> bool {
        self.repeat != Repeat::Never
    }

    pub fn same_rule(&self, other: &CalendarEvent) -> bool {
        (self.repeat, self.every.max(1), self.until) == (other.repeat, other.every.max(1), other.until)
    }
}

// An iCalendar text's first UID, its folded lines joined.
pub fn ics_uid(text: &str) -> Option<String> {
    let unfolded = text.replace("\r\n ", "").replace("\n ", "").replace("\r\n\t", "").replace("\n\t", "");
    unfolded.lines().find_map(|line| line.strip_prefix("UID:")).map(|uid| uid.trim().to_string())
}

pub fn changed_elsewhere() -> Error {
    Error::Other(crate::t!("calendar.changed_elsewhere"))
}

const MEETINGS: [&str; 8] = [
    "teams.microsoft.com",
    "teams.live.com",
    "meet.google.com",
    "zoom.us",
    "meet.jit.si",
    "webex.com",
    "whereby.com",
    "meet.goto.com",
];

// The first link to a known online meeting service in the texts.
// A Jitsi room: no account needed; the random part keeps strangers out.
pub fn new_meeting_link(random: u64) -> String {
    format!("https://meet.jit.si/SironaMail-{random:016x}")
}

pub fn meeting_link<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    texts.into_iter().find_map(|text| {
        text.match_indices("https://").find_map(|(at, _)| {
            let link = text[at..].split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'')).next()?;
            let link = link.trim_end_matches(['.', ',', ')', ']', ';']);
            let host = link["https://".len()..].split(['/', '?', '#', ':']).next()?.to_ascii_lowercase();
            let known = MEETINGS.iter().any(|known| host == *known || host.ends_with(&format!(".{known}")));
            known.then(|| link.to_string())
        })
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contact {
    // A CardDAV card's address or a Graph contact's id; empty for a new one.
    pub id: String,
    pub name: String,
    pub organization: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    // The ETag a change must match; empty when unknown.
    pub version: String,
    // The card's picture as sent; empty when it has none.
    pub photo: Vec<u8>,
    // A group's people; a group has no addresses of its own.
    pub members: Vec<Mailbox>,
    // Its address book's name; empty when the account has one book.
    pub book: String, // `YYYY-MM-DD`, or `--MM-DD` without the year; empty when unknown.
    pub birthday: String,
}

// The address books among `contacts`, in the order met, with how many each holds.
pub fn books(contacts: &[Contact]) -> Vec<(String, usize)> {
    let mut books: Vec<(String, usize)> = Vec::new();
    for contact in contacts.iter().filter(|contact| !contact.book.is_empty()) {
        match books.iter_mut().find(|(name, _)| *name == contact.book) {
            Some((_, count)) => *count += 1,
            None => books.push((contact.book.clone(), 1)),
        }
    }
    books
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Auth(Option<String>),
    // The server could not be reached; worth trying again later.
    Offline(String),
    // The server doesn't offer this to the account, or wasn't allowed to: the module goes off.
    Unoffered(String),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Auth(None) => f.write_str("sign-in needed"),
            Error::Auth(Some(reason)) => write!(f, "sign-in failed: {reason}"),
            Error::Offline(reason) => write!(f, "the server cannot be reached: {reason}"),
            Error::Other(reason) | Error::Unoffered(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub fn other(error: impl fmt::Display) -> Error {
    Error::Other(error.to_string())
}

// Reply and forward marks, in the languages mail programs write them.
const PREFIXES: [&str; 12] = ["re", "fw", "fwd", "aw", "wg", "sv", "vs", "antw", "tr", "rif", "rv", "enc"];

// The subject without its reply and forward marks.
pub fn topic(subject: &str) -> &str {
    let mut rest = subject.trim();
    while let Some((mark, after)) = rest.split_once(':')
        && PREFIXES.iter().any(|prefix| mark.trim().eq_ignore_ascii_case(prefix))
    {
        rest = after.trim_start();
    }
    rest
}

// A send-as address.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub address: String,
    pub name: String,
    // HTML; None where the server keeps none.
    pub signature: Option<String>,
    pub default: bool,
}

// Times in Unix ms.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoReply {
    pub on: bool,
    pub subject: String,
    // To everyone, or to those outside when `inside` has its own.
    pub text: String,
    // The same formatted; empty when it is only text.
    pub html: String,
    // HTML for the own organisation, where the server keeps two texts.
    pub inside: Option<String>,
    pub contacts_only: bool,
    // Workspace's "only my organisation", passed through.
    pub domain_only: bool,
    pub start: Option<i64>,
    pub end: Option<i64>,
}

impl AutoReply {
    pub fn page(&self) -> String {
        match self.html.is_empty() {
            true => mime::html_of_text(&self.text),
            false => self.html.clone(),
        }
    }
}

// Given conditions must all match, by "contains", any case.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    #[serde(skip)]
    pub id: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub attachment: bool,
    // The account's folder id; empty leaves the mail where it is.
    pub move_to: String,
    pub read: bool,
    pub delete: bool,
    pub flag: bool,
    // Where the server sends a copy; the app does not forward by itself.
    pub forward: String,
    #[serde(skip)]
    pub on: bool,
    // The server's rule does more than this app shows, so it is not edited here.
    #[serde(skip)]
    pub locked: bool,
}

impl Rule {
    pub fn matches(&self, message: &MessageSummary) -> bool {
        let has = |text: &str, part: &str| text.to_lowercase().contains(&part.trim().to_lowercase());
        let from = format!("{} {}", message.from, message.from_address);
        (self.from.trim().is_empty() || has(&from, &self.from))
            && (self.to.trim().is_empty() || message.to.iter().any(|to| has(to, &self.to)))
            && (self.subject.trim().is_empty() || has(&message.subject, &self.subject))
            && (!self.attachment || message.attachments)
    }

    // Why it can't be saved, if it can't.
    pub fn problem(&self) -> Option<String> {
        let when = [&self.from, &self.to, &self.subject].iter().any(|text| !text.trim().is_empty()) || self.attachment;
        let forward = self.forward.trim();
        let then = self.read || self.delete || self.flag || !self.move_to.is_empty() || !forward.is_empty();
        match () {
            _ if !when => Some(t!("rules.need_when")),
            _ if !then => Some(t!("rules.need_then")),
            _ if !forward.is_empty() && !address_like(forward) => Some(t!("rules.bad_forward")),
            _ => None,
        }
    }
}

fn address_like(text: &str) -> bool {
    !text.contains(char::is_whitespace)
        && text.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.'))
}

// The part id that asks `attachment` for the whole message as received.
pub const SOURCE: &str = "source";

// Another's mailbox, or a shared one, opened with this account's sign-in: `place` is the IMAP folder it
// lives under or the JMAP account's id, empty where the address finds it (Graph, Exchange).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedMailbox {
    pub name: String,
    pub address: String,
    pub place: String,
}

pub trait MailBackend: Send {
    fn set_secret(&mut self, secret: String);
    fn folders(&mut self) -> impl Future<Output = Result<Vec<Folder>>> + Send;
    fn messages(&mut self, folder: &str, limit: u32) -> impl Future<Output = Result<Vec<MessageSummary>>> + Send;
    fn body(&mut self, folder: &str, id: &str) -> impl Future<Output = Result<MessageBody>> + Send;
    fn set_read(&mut self, folder: &str, id: &str, read: bool) -> impl Future<Output = Result<()>> + Send;
    fn set_flagged(&mut self, folder: &str, ids: &[String], flagged: bool) -> impl Future<Output = Result<()>> + Send;
    fn move_to(&mut self, folder: &str, ids: &[String], to: &str) -> impl Future<Output = Result<()>> + Send;
    // For good, as from Trash.
    fn delete(&mut self, folder: &str, ids: &[String]) -> impl Future<Output = Result<()>> + Send;
    // Gmail's labels, named by their folder's id; the mail stays where it is.
    fn label(
        &mut self,
        _folder: &str,
        _ids: &[String],
        _label: &str,
        _add: bool,
    ) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other(crate::t!("mail.labels_gmail_only"))) }
    }
    // Puts a category on the mail, or takes it off.
    fn categorize(
        &mut self,
        _folder: &str,
        _ids: &[String],
        _name: &str,
        _add: bool,
    ) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other(crate::t!("mail.categories.unsupported"))) }
    }
    fn attachment(&mut self, folder: &str, id: &str, part: &str) -> impl Future<Output = Result<Vec<u8>>> + Send;
    // Keeps the message in Drafts in place of its `draft`; its id there.
    fn save_draft(
        &mut self,
        message: &Outgoing,
        files: &[NewAttachment],
    ) -> impl Future<Output = Result<String>> + Send;
    fn delete_draft(&mut self, id: &str) -> impl Future<Output = Result<()>> + Send;
    fn change_folder(&mut self, change: &FolderChange) -> impl Future<Output = Result<()>> + Send;
    // Some: a warning about mail that did go out.
    fn send(
        &mut self,
        message: &Outgoing,
        files: &[NewAttachment],
    ) -> impl Future<Output = Result<Option<String>>> + Send;
    fn search(
        &mut self,
        folder: &str,
        query: &str,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<MessageSummary>>> + Send;
    // The same in many folders, answered as they come.
    fn search_folders(
        &mut self,
        folders: &[String],
        query: &str,
        limit: u32,
        found: &mut wide_search::Finds<'_>,
    ) -> impl Future<Output = Result<()>> + Send {
        wide_search::search_each(self, folders, query, limit, found)
    }
    // Whole messages as received, put into a folder as read.
    fn import(&mut self, _folder: &str, _messages: &[Vec<u8>]) -> impl Future<Output = Result<()>> + Send {
        async { Err(other("this account cannot take imported mail")) }
    }
    // None: the server keeps no rules, so the app runs its own.
    fn rules(&mut self) -> impl Future<Output = Result<Option<Vec<Rule>>>> + Send {
        async { Ok(None) }
    }
    fn save_rule(&mut self, _before: Option<&Rule>, _rule: &Rule) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other("this server keeps no rules".into())) }
    }
    fn delete_rule(&mut self, _rule: &Rule) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other("this server keeps no rules".into())) }
    }
    fn swap_rules(&mut self, _first: &Rule, _second: &Rule) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other("this server keeps no rules in order".into())) }
    }
    // The addresses to send from that the server keeps, the main one marked default.
    fn identities(&mut self) -> impl Future<Output = Result<Vec<Identity>>> + Send {
        async { Ok(Vec::new()) }
    }
    // The one the server keeps for an own address; empty takes it away.
    fn set_signature(&mut self, _address: &str, _html: &str) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other("this server keeps no signatures".into())) }
    }
    // The list of categories with their colours; None where the server keeps none.
    fn categories(&mut self) -> impl Future<Output = Result<Option<Vec<Category>>>> + Send {
        async { Ok(None) }
    }
    // Adds it, or gives a known one its colour.
    fn save_category(&mut self, _category: &Category) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other("this server keeps no categories".into())) }
    }
    // Off the list; mail keeps it.
    fn delete_category(&mut self, _name: &str) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Other("this server keeps no categories".into())) }
    }
    // Others' mailboxes this sign-in can open that the server can tell; Exchange and Graph tell none.
    fn shared_mailboxes(&mut self) -> impl Future<Output = Result<Vec<SharedMailbox>>> + Send {
        async { Ok(Vec::new()) }
    }
    // The room taken, by these folders each.
    fn storage(&mut self, folders: &[String]) -> impl Future<Output = Result<Storage>> + Send;
    fn auto_reply(&mut self) -> impl Future<Output = Result<AutoReply>> + Send {
        async { Err(Error::Other("this server takes no automatic replies".into())) }
    }
    fn set_auto_reply(&mut self, _reply: &AutoReply) -> impl Future<Output = Result<AutoReply>> + Send {
        async { Err(Error::Other("this server takes no automatic replies".into())) }
    }
    // True if the inbox may have changed; false after `most`.
    fn changes(&mut self, most: Duration) -> impl Future<Output = Result<bool>> + Send {
        let _ = most;
        std::future::pending()
    }
}

pub trait CalendarBackend: Send {
    fn set_secret(&mut self, secret: String);
    fn calendars(&mut self) -> impl Future<Output = Result<Vec<Calendar>>> + Send;
    fn events(
        &mut self,
        calendar: &str,
        start: i64,
        end: i64,
    ) -> impl Future<Output = Result<Vec<CalendarEvent>>> + Send;
    // Adds the event without `before`; otherwise changes only what differs from it: in the one
    // event, or for an event of a series in all of them with `series`. A move to another calendar
    // takes the whole event.
    fn save_event(
        &mut self,
        before: Option<&CalendarEvent>,
        event: &CalendarEvent,
        series: bool,
    ) -> impl Future<Output = Result<()>> + Send;
    fn delete_event(&mut self, event: &CalendarEvent, series: bool) -> impl Future<Output = Result<()>> + Send;
    // Adds the calendar without `before`; otherwise renames or recolours it as it differs.
    fn save_calendar(
        &mut self,
        before: Option<&Calendar>,
        calendar: &Calendar,
    ) -> impl Future<Output = Result<()>> + Send;
    fn delete_calendar(&mut self, calendar: &Calendar) -> impl Future<Output = Result<()>> + Send;
    // Answers an invitation in the calendar, or takes a cancelled event out with none.
    // True when the organizer is still to be told by mail.
    // The invitation for the app to mail, after a save that invited people the server will not tell.
    fn take_invitation(&mut self) -> Option<String> {
        None
    }
    fn answer_invitation(
        &mut self,
        invitation: &str,
        answer: Option<Reply>,
        me: &Mailbox,
    ) -> impl Future<Output = Result<bool>> + Send;
    // How the invitation in this message stands; none when it is not in the calendar.
    fn standing(
        &mut self,
        invitation: &str,
        message: &str,
        me: &Mailbox,
    ) -> impl Future<Output = Result<Option<Standing>>> + Send {
        let _ = (invitation, message, me);
        async { Ok(None) }
    }
    // A guest's iMIP REPLY written into the organizer's event, where the server does not; true when it changed.
    fn take_reply(&mut self, reply: &str, me: &Mailbox) -> impl Future<Output = Result<bool>> + Send {
        let _ = (reply, me);
        async { Ok(false) }
    }
    fn tasks(&mut self) -> impl Future<Output = Result<Tasks>> + Send {
        async { Err(Error::Other("this account keeps no tasks".into())) }
    }
    // A new one when `before` is None; it goes into `task.list`.
    fn save_task(&mut self, before: Option<&Task>, task: &Task) -> impl Future<Output = Result<()>> + Send {
        let _ = (before, task);
        async { Err(Error::Other("this account keeps no tasks".into())) }
    }
    fn delete_task(&mut self, task: &Task) -> impl Future<Output = Result<()>> + Send {
        let _ = task;
        async { Err(Error::Other("this account keeps no tasks".into())) }
    }
    fn notes(&mut self) -> impl Future<Output = Result<Vec<Note>>> + Send {
        async { Err(Error::Other("this account keeps no notes".into())) }
    }
    // A new one when `before` is None.
    fn save_note(&mut self, before: Option<&Note>, note: &Note) -> impl Future<Output = Result<()>> + Send {
        let _ = (before, note);
        async { Err(Error::Other("this account keeps no notes".into())) }
    }
    fn delete_note(&mut self, note: &Note) -> impl Future<Output = Result<()>> + Send {
        let _ = note;
        async { Err(Error::Other("this account keeps no notes".into())) }
    }
    // Each address's busy times from `start` to `end` (seconds); None where the server won't tell.
    fn free_busy(
        &mut self,
        me: &Mailbox,
        addresses: &[String],
        start: i64,
        end: i64,
    ) -> impl Future<Output = Result<Vec<Busy>>> + Send {
        let _ = (me, addresses, start, end);
        async { Err(Error::Other("this account's server does not tell when others are free".into())) }
    }
}

// Someone's busy times, or None when unknown.
pub type Busy = (String, Option<Vec<(i64, i64)>>);

// An account's task lists and the tasks in them.
pub type Tasks = (Vec<TaskList>, Vec<Task>);

#[derive(Clone, Debug, PartialEq)]
pub struct TaskList {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    // A CalDAV file's address or a To Do task's id; empty for a new one.
    pub id: String,
    pub list: String,
    pub title: String,
    pub notes: String,
    // The day it is due, as YYYY-MM-DD.
    pub due: Option<String>,
    pub done: bool,
    // The ETag a change must match; empty when unknown.
    pub version: String,
}

// A change kept for the server shown at once: `task` in place of `before`, or `before` gone.
pub fn change_task(tasks: &mut Vec<Task>, before: Option<&Task>, task: Option<&Task>) {
    let at = before.and_then(|before| tasks.iter().position(|kept| kept.id == before.id && kept.list == before.list));
    match (at, task) {
        (Some(at), Some(task)) => tasks[at] = task.clone(),
        (Some(at), None) => drop(tasks.remove(at)),
        (None, Some(task)) => tasks.push(task.clone()),
        (None, None) => {}
    }
    task_order(tasks);
}

// Open ones first, by due day, the undated last; then the done ones.
pub fn task_order(tasks: &mut [Task]) {
    tasks.sort_by(|a, b| {
        let due = |task: &Task| (task.due.is_none(), task.due.clone());
        (a.done, due(a), a.title.to_lowercase()).cmp(&(b.done, due(b), b.title.to_lowercase()))
    });
}

// A sticky note of Outlook's Notes folder: its first line is its title.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    // Empty for a new one.
    pub id: String,
    pub text: String,
    // Seconds; 0 when unknown.
    pub modified: i64,
    pub version: String,
}

impl Note {
    pub fn title(&self) -> &str {
        self.text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
    }
}

// The newest first.
pub fn note_order(notes: &mut [Note]) {
    notes.sort_by_key(|note| std::cmp::Reverse(note.modified));
}

pub trait ContactBackend: Send {
    fn set_secret(&mut self, secret: String);
    fn contacts(&mut self) -> impl Future<Output = Result<Vec<Contact>>> + Send;
    // `before` as read, so only what changed is written; none adds the contact.
    fn save_contact(&mut self, before: Option<&Contact>, contact: &Contact) -> impl Future<Output = Result<()>> + Send {
        let _ = (before, contact);
        async { Err(Error::Other("contacts can't be changed here".into())) }
    }
    fn delete_contact(&mut self, contact: &Contact) -> impl Future<Output = Result<()>> + Send {
        let _ = contact;
        async { Err(Error::Other("contacts can't be changed here".into())) }
    }
    // People of the organization's directory matching `query`; none where there is no directory.
    fn directory(&mut self, query: &str) -> impl Future<Output = Result<Vec<Contact>>> + Send {
        let _ = query;
        async { Ok(Vec::new()) }
    }
}

#[cfg(test)]
mod task_tests {
    use super::*;

    #[test]
    fn kept_task_changes_show_at_once() {
        let task =
            |id: &str, title: &str| Task { id: id.into(), list: "l".into(), title: title.into(), ..Task::default() };
        let mut tasks = vec![task("1", "b"), task("2", "c")];
        change_task(&mut tasks, Some(&task("2", "c")), Some(&Task { done: true, ..task("2", "c") }));
        change_task(&mut tasks, None, Some(&task("", "a")));
        change_task(&mut tasks, Some(&task("1", "b")), None);
        let shown: Vec<_> = tasks.iter().map(|task| (task.title.as_str(), task.done)).collect();
        assert_eq!(shown, [("a", false), ("c", true)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_answers_of_those_asked_before() {
        let person = |address: &str| Mailbox { name: String::new(), address: address.into() };
        let before = [Attendee { mailbox: person("ada@x"), reply: Reply::Accepted }];
        let now = asked(&before, vec![person("ADA@x"), person("bob@x")]);
        assert_eq!(now.iter().map(|attendee| attendee.reply).collect::<Vec<_>>(), [Reply::Accepted, Reply::Waiting]);
    }

    #[test]
    fn puts_open_tasks_by_due_day_first() {
        let task = |title: &str, due: Option<&str>, done| Task {
            title: title.into(),
            due: due.map(str::to_string),
            done,
            ..Task::default()
        };
        let mut tasks = [
            task("done", Some("2026-01-01"), true),
            task("later", None, false),
            task("b", Some("2026-02-01"), false),
            task("a", Some("2026-01-15"), false),
        ];
        task_order(&mut tasks);
        let titles: Vec<&str> = tasks.iter().map(|task| task.title.as_str()).collect();
        assert_eq!(titles, ["a", "b", "later", "done"]);
    }

    #[test]
    fn counts_the_address_books() {
        let in_book = |book: &str| Contact { book: book.into(), ..Contact::default() };
        let contacts = [in_book("Work"), in_book("Home"), in_book("Work"), in_book("")];
        assert_eq!(books(&contacts), [("Work".to_string(), 2), ("Home".to_string(), 1)]);
    }

    #[test]
    fn keeps_a_category_under_a_keyword_that_reads_back() {
        assert_eq!(keyword("To Do").as_deref(), Some("$label4"));
        assert_eq!(keyword("Invoices").as_deref(), Some("Invoices"));
        assert_eq!(keyword("Two words"), None);
        assert_eq!(keyword("Junk"), None);
        assert_eq!(keyword("To Do").and_then(|kw| category(&kw)).as_deref(), Some("To Do"));
    }

    #[test]
    fn names_the_keywords_people_set() {
        assert_eq!(category("$label2").as_deref(), Some("Work"));
        assert_eq!(category("Travel").as_deref(), Some("Travel"));
        for system in ["$Forwarded", "$label9", "NonJunk", "\\Seen", "$MDNSent"] {
            assert_eq!(category(system), None, "{system}");
        }
        assert_eq!(category_color("Travel"), category_color("Travel"));
    }

    #[test]
    fn new_meeting_links_are_found_again() {
        let link = new_meeting_link(0xabc);
        assert_eq!(meeting_link([format!("Room 4, {link}").as_str()]), Some(link));
    }

    #[test]
    fn strips_reply_marks_in_any_language() {
        assert_eq!(topic(" RE: AW: Fwd:  Plans: Q4 "), "Plans: Q4");
        assert_eq!(topic("Ready: set"), "Ready: set");
    }

    fn mailbox(name: &str, address: &str) -> Mailbox {
        Mailbox { name: name.into(), address: address.into() }
    }

    #[test]
    fn reads_addresses_as_typed_and_names_the_first_wrong_one() {
        let typed = r#" Ada Weber <ada@example.com>, bob@example.org; "Weber, Ada" <ada.w@example.com>,, "#;
        assert_eq!(
            parse_addresses(typed),
            Ok(vec![
                mailbox("Ada Weber", "ada@example.com"),
                mailbox("", "bob@example.org"),
                mailbox("Weber, Ada", "ada.w@example.com"),
            ])
        );
        assert_eq!(parse_addresses("  "), Ok(Vec::new()));
        let typed = parse_addresses("Me@example.org, Sales <sales@example.org>, SALES@example.org").unwrap();
        let new = unknown_addresses(typed, vec!["me@example.org".into()]);
        assert_eq!(new, [Mailbox { name: "Sales".into(), address: "sales@example.org".into() }]);
        for wrong in ["ada", "ada@", "@example.com", "ada @example.com", "Ada <ada@example.com", "a@b.", "a<b@c.d>e"] {
            assert_eq!(parse_addresses(&format!("bob@example.org, {wrong}")), Err(wrong.to_string()), "{wrong}");
        }
    }

    #[test]
    fn finds_the_meeting_link_among_other_links() {
        let notes = "Agenda: https://example.com/doc.\nJoin: <https://us02web.zoom.us/j/123?pwd=x>, or dial in.";
        assert_eq!(meeting_link(["Room 4", notes]), Some("https://us02web.zoom.us/j/123?pwd=x".into()));
        assert_eq!(
            meeting_link(["https://meet.google.com/abc-defg-hij."]),
            Some("https://meet.google.com/abc-defg-hij".into())
        );
        assert_eq!(meeting_link(["https://notzoom.us/j/1 https://example.com"]), None);
    }
}
