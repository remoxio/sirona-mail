mod sieve;

use std::collections::HashMap;
use std::fmt::Debug;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use FolderRole::{All, Archive, Drafts, Flagged, Important, Inbox, Junk, Sent, Trash};
use async_imap::extensions::idle::IdleResponse;
use async_imap::imap_proto::{
    BodyContentCommon, BodyStructure, ContentEncoding, MailboxDatum, MessageSection, Response, SectionPath,
    StatusAttribute,
};
use async_imap::types::{Fetch, Flag, Name, NameAttribute, QuotaResourceName, UnsolicitedResponse};
use async_imap::{Client, Session};
use futures::TryStreamExt;
use mail_parser::decoders::base64::base64_decode;
use mail_parser::decoders::quoted_printable::quoted_printable_decode;
use mail_parser::{MessageParser, MimeHeaders};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use serde::Deserialize;
use sm_core::mime::{headers, read, thread};
use sm_core::{
    Attachment, AutoReply, Error, Folder, FolderChange, FolderRole, MailBackend, MessageBody, MessageSummary,
    NewAttachment, Outgoing, Respond, Result, Rule, SharedMailbox, Storage, other, timed,
};
use sm_smtp::SmtpSettings;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ImapSettings {
    pub host: String,
    pub port: u16,
    #[serde(default = "tls_by_default")]
    pub tls: bool,
    pub username: String,
    #[serde(skip)]
    pub oauth: bool,
    // Another's mailbox this login opens: the folder it lives under, e.g. "Other Users/anna".
    #[serde(skip)]
    pub root: Option<String>,
}

// Where servers put others' and shared mailboxes (RFC 2342's usual names).
const SHARED_TOPS: [&str; 8] =
    ["Other Users", "Shared Folders", "Shared", "user", "Users", "Public Folders", "#shared", "#public"];

// Each mailbox under those, from the folder names and their delimiters.
fn shared_roots(names: &[(String, Option<String>)]) -> Vec<SharedMailbox> {
    let mut found: Vec<SharedMailbox> = Vec::new();
    for (name, delimiter) in names {
        let Some(delimiter) = delimiter else { continue };
        let mut parts = name.splitn(3, delimiter.as_str());
        let (Some(top), Some(who)) = (parts.next(), parts.next()) else { continue };
        let place = format!("{top}{delimiter}{who}");
        if who.is_empty() || !SHARED_TOPS.iter().any(|known| known.eq_ignore_ascii_case(top)) {
            continue;
        }
        if found.iter().all(|known| known.place != place) {
            let who = utf7_imap::decode_utf7_imap(who.to_string());
            let address = if who.contains('@') { who.clone() } else { String::new() };
            found.push(SharedMailbox { name: who, address, place });
        }
    }
    found
}

// Ids found under the root back to the server's names; folders only implied get the root before them.
fn rebase(folders: &mut [Folder], names: &HashMap<String, String>, root: &str, delimiter: &str) {
    for folder in folders {
        folder.id = names.get(&folder.id).cloned().unwrap_or_else(|| format!("{root}{delimiter}{}", folder.id));
        rebase(&mut folder.children, names, root, delimiter);
    }
}

fn tls_by_default() -> bool {
    true
}

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send + Debug {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + Debug> Stream for T {}

type ImapSession = Session<Box<dyn Stream>>;

pub struct ImapBackend {
    settings: ImapSettings,
    smtp: Option<SmtpSettings>,
    password: Option<String>,
    session: Option<ImapSession>,
    wire: Arc<Wire>,
    // When the session last answered.
    heard: Instant,
    open: Option<(String, bool)>,
    // Open folder's message count.
    exists: u32,
    // IDLE support, once known.
    idle: Option<bool>,
    // MOVE and UIDPLUS support, once known.
    moves: Option<(bool, bool)>,
    // Last listing, so saving a draft needs no LIST and STATUS of every folder.
    folders: Option<Vec<Folder>>,
    // Open folder's UIDVALIDITY.
    validity: Option<u32>,
    // Headers already fetched, by folder and UIDVALIDITY, so a refresh asks only for flags.
    known: HashMap<String, (Option<u32>, HashMap<String, MessageSummary>)>,
    // CONDSTORE support, once known, and each folder's highest MODSEQ seen.
    condstore: Option<bool>,
    modseq: HashMap<String, u64>,
}

// A server that does not answer is as unreachable as one that refuses.
const CONNECT_WAIT: Duration = Duration::from_secs(30);
// A connection quiet this long may have died unseen (sleep, network change), which the system notices only after minutes.
const QUIET: Duration = Duration::from_secs(60);
const NOOP_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
// A server silent this long within a command has hung; IDLE may be silent for longer.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 120 });

// A dropped connection is worth another try; a refusal is not.
fn lost(error: async_imap::error::Error) -> Error {
    match error {
        async_imap::error::Error::Io(_) | async_imap::error::Error::ConnectionLost => Error::Offline(error.to_string()),
        error => other(error),
    }
}

struct XOAuth2(String);

impl async_imap::Authenticator for XOAuth2 {
    type Response = String;

    fn process(&mut self, _: &[u8]) -> String {
        std::mem::take(&mut self.0)
    }
}

// A server that takes the connection but never greets or signs in would hang the account.
// async-imap ends a FETCH, LIST or SEARCH at the server's last line without reading it, and its stream
// quietly when the server hangs up: a refusal or a lost connection then looks like an empty answer.
// The connection is watched here so neither is taken for "nothing there".
#[derive(Debug, Default)]
struct Wire {
    ended: AtomicBool,
    idle: AtomicBool,
    tail: Mutex<Vec<u8>>,
}

impl Wire {
    fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    // The server's last line, when it turned the command down.
    fn refusal(&self) -> Option<String> {
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        let text = String::from_utf8_lossy(&tail);
        let line = text.trim_end().rsplit("\r\n").next()?;
        let mut words = line.split(' ');
        let tag = words.next()?;
        (tag != "*" && tag != "+" && matches!(words.next(), Some("NO" | "BAD"))).then(|| line.to_string())
    }

    fn checked<T>(&self, host: &str, got: async_imap::error::Result<T>) -> Result<T> {
        let got = got.map_err(lost)?;
        match self.refusal() {
            Some(line) => Err(Error::Offline(format!("{host} answered: {line}"))),
            None if self.ended() => Err(Error::Offline(format!("{host} closed the connection"))),
            None => Ok(got),
        }
    }
}

#[derive(Debug)]
struct Watched {
    inner: Box<dyn Stream>,
    wire: Arc<Wire>,
    silent: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl AsyncRead for Watched {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let (before, room) = (buf.filled().len(), buf.remaining() > 0);
        let read = Pin::new(&mut self.inner).poll_read(cx, buf);
        if read.is_pending() && !self.wire.idle.load(Ordering::Relaxed) {
            let silent = self.silent.get_or_insert_with(|| Box::pin(tokio::time::sleep(SILENCE)));
            if silent.as_mut().poll(cx).is_ready() {
                self.silent = None;
                self.wire.ended.store(true, Ordering::Relaxed);
                return Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "the server stopped answering")));
            }
        } else {
            self.silent = None;
        }
        let empty = room && buf.filled().len() == before;
        if matches!(&read, Poll::Ready(Err(_))) || matches!(&read, Poll::Ready(Ok(())) if empty) {
            self.wire.ended.store(true, Ordering::Relaxed);
        }
        let mut tail = self.wire.tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.extend_from_slice(&buf.filled()[before..]);
        let over = tail.len().saturating_sub(TAIL);
        tail.drain(..over);
        drop(tail);
        read
    }
}

impl AsyncWrite for Watched {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

// Enough for a tagged reply line.
const TAIL: usize = 512;

async fn connect(settings: &ImapSettings, password: &str, wire: Arc<Wire>) -> Result<ImapSession> {
    tokio::time::timeout(CONNECT_WAIT, sign_in(settings, password, wire))
        .await
        .unwrap_or_else(|_| Err(Error::Offline(format!("{} did not answer", settings.host))))
}

// Also POP3's and ManageSieve's.
pub async fn tls<S: Stream + 'static>(host: &str, plain: S) -> Result<Box<dyn Stream>> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    if roots.is_empty() {
        return Err(other("no trusted root certificates were found on this system"));
    }
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).map_err(other)?;
    Ok(Box::new(TlsConnector::from(Arc::new(config)).connect(name, plain).await.map_err(other)?))
}

async fn sign_in(settings: &ImapSettings, password: &str, wire: Arc<Wire>) -> Result<ImapSession> {
    let tcp = TcpStream::connect((settings.host.as_str(), settings.port))
        .await
        .map_err(|error| Error::Offline(format!("{}: {error}", settings.host)))?;
    // Nagle cost 40 ms per command.
    tcp.set_nodelay(true).map_err(other)?;
    let stream: Box<dyn Stream> = match settings.tls {
        true => tls(&settings.host, tcp).await?,
        false => Box::new(tcp),
    };
    let stream: Box<dyn Stream> = Box::new(Watched { inner: stream, wire, silent: None });
    let mut client = Client::new(stream);
    client
        .read_response()
        .await
        .map_err(|error| Error::Offline(error.to_string()))?
        .ok_or_else(|| other("the server closed the connection"))?;
    let signed_in = if settings.oauth {
        let token = format!("user={}\x01auth=Bearer {password}\x01\x01", settings.username);
        client.authenticate("XOAUTH2", XOAuth2(token)).await
    } else {
        client.login(&settings.username, password).await
    };
    signed_in.map_err(|(error, _)| match error {
        async_imap::error::Error::No(reason) if passing(&reason) => Error::Offline(said(&reason)),
        async_imap::error::Error::No(_) | async_imap::error::Error::Bad(_) if settings.oauth => {
            Error::Auth(Some(format!("{} did not accept the sign-in", settings.host)))
        }
        async_imap::error::Error::No(reason) | async_imap::error::Error::Bad(reason) => {
            Error::Auth(Some(said(&reason)))
        }
        error => other(error),
    })
}

// RFC 5530's refusals for now, not for the password: too many connections, the server busy or broken.
fn passing(reason: &str) -> bool {
    ["[LIMIT]", "[UNAVAILABLE]", "[INUSE]", "[SERVERBUG]"].iter().any(|code| reason.contains(code))
}

// async-imap hands over `code: None, info: Some("…")`; keep the server's words.
fn said(reason: &str) -> String {
    reason
        .split_once("info: Some(\"")
        .and_then(|(_, rest)| rest.rsplit_once("\")"))
        .map_or(reason, |(text, _)| text)
        .to_string()
}

fn role(name: &Name) -> Option<FolderRole> {
    name.attributes()
        .iter()
        .find_map(|attribute| match attribute {
            NameAttribute::All => Some(FolderRole::All),
            NameAttribute::Archive => Some(FolderRole::Archive),
            NameAttribute::Drafts => Some(FolderRole::Drafts),
            NameAttribute::Flagged => Some(FolderRole::Flagged),
            NameAttribute::Junk => Some(FolderRole::Junk),
            NameAttribute::Sent => Some(FolderRole::Sent),
            NameAttribute::Trash => Some(FolderRole::Trash),
            NameAttribute::Extension(flag) if flag.eq_ignore_ascii_case("\\Important") => Some(FolderRole::Important),
            _ => None,
        })
        .or_else(|| name.name().eq_ignore_ascii_case("INBOX").then_some(FolderRole::Inbox))
}

struct Entry {
    id: String,
    delimiter: Option<String>,
    role: Option<FolderRole>,
    unread: u32,
    total: u32,
}

const KNOWN_NAMES: [(FolderRole, &[&str]); 5] = [
    (FolderRole::Drafts, &["Drafts", "Draft"]),
    (FolderRole::Sent, &["Sent Messages", "Sent", "Sent Items", "Sent Mail"]),
    (FolderRole::Junk, &["Junk", "Spam", "Junk E-mail", "Junk Email", "Bulk Mail", "Bulk"]),
    (FolderRole::Trash, &["Deleted Messages", "Trash", "Deleted Items"]),
    (FolderRole::Archive, &["Archive"]),
];

fn guess_roles(entries: &mut [Entry]) {
    for (role, names) in KNOWN_NAMES {
        if entries.iter().any(|entry| entry.role == Some(role)) {
            continue;
        }
        let found = names.iter().find_map(|name| {
            entries.iter().position(|entry| entry.role.is_none() && entry.id.eq_ignore_ascii_case(name))
        });
        if let Some(index) = found {
            entries[index].role = Some(role);
        }
    }
}

fn role_name(role: FolderRole, gmail: bool) -> &'static str {
    match role {
        FolderRole::Junk if gmail => "Spam",
        FolderRole::Flagged if gmail => "Starred",
        FolderRole::Inbox => "Inbox",
        FolderRole::Drafts => "Drafts",
        FolderRole::Sent => "Sent",
        FolderRole::Junk => "Junk",
        FolderRole::Trash => "Trash",
        FolderRole::Archive => "Archive",
        FolderRole::All => "All Mail",
        FolderRole::Flagged => "Flagged",
        FolderRole::Important => "Important",
    }
}

const ORDER: [FolderRole; 9] = [Inbox, Drafts, Sent, Junk, Trash, Archive, All, Flagged, Important];
const GMAIL_ORDER: [FolderRole; 8] = [Inbox, Flagged, Important, Sent, Drafts, All, Junk, Trash];

fn sort(folders: &mut [Folder], order: &[FolderRole]) {
    let rank = |folder: &Folder| order.iter().position(|role| folder.role == Some(*role)).unwrap_or(usize::MAX);
    folders.sort_by_cached_key(|folder| (rank(folder), folder.name.to_lowercase()));
    folders.iter_mut().for_each(|folder| sort(&mut folder.children, order));
}

fn display_name(segment: &str) -> String {
    if segment.eq_ignore_ascii_case("INBOX") { "Inbox".into() } else { utf7_imap::decode_utf7_imap(segment.into()) }
}

fn insert(folders: &mut Vec<Folder>, segments: &[&str], parent: Option<&str>, entry: &Entry, gmail: bool) {
    let id = match (parent, &entry.delimiter) {
        (Some(parent), Some(delimiter)) => format!("{parent}{delimiter}{}", segments[0]),
        _ => segments[0].to_string(),
    };
    let index = folders.iter().position(|folder| folder.id == id).unwrap_or_else(|| {
        let name = display_name(segments[0]);
        folders.push(Folder { id: id.clone(), name, role: None, unread: 0, total: 0, children: Vec::new() });
        folders.len() - 1
    });
    match segments {
        [_] => {
            let folder = &mut folders[index];
            folder.role = entry.role;
            folder.unread = entry.unread;
            folder.total = entry.total;
            if let Some(role) = entry.role {
                folder.name = role_name(role, gmail).into();
            }
        }
        [_, rest @ ..] => insert(&mut folders[index].children, rest, Some(&id), entry, gmail),
        [] => {}
    }
}

fn tree(entries: &mut [Entry], gmail: bool) -> Vec<Folder> {
    guess_roles(entries);
    let mut folders = Vec::new();
    for entry in entries.iter() {
        let segments: Vec<&str> = match &entry.delimiter {
            Some(delimiter) => entry.id.split(delimiter.as_str()).collect(),
            None => vec![entry.id.as_str()],
        };
        insert(&mut folders, &segments, None, entry, gmail);
    }
    if gmail
        && let Some(index) = folders.iter().position(|folder| matches!(folder.id.as_str(), "[Gmail]" | "[Google Mail]"))
    {
        let container = folders.remove(index);
        folders.extend(container.children);
    }
    sort(&mut folders, if gmail { &GMAIL_ORDER } else { &ORDER });
    folders
}

fn uid(id: &str) -> Result<u32> {
    id.parse().map_err(|_| other(format!("{id} is not an IMAP message id")))
}

fn uid_set(ids: &[String]) -> Result<String> {
    Ok(ids.iter().map(|id| uid(id).map(|uid| uid.to_string())).collect::<Result<Vec<_>>>()?.join(","))
}

// A message whose headers don't come or don't parse still shows, from what the server told.
fn summary(fetch: &Fetch) -> Option<MessageSummary> {
    let uid = fetch.uid?;
    let header = MessageParser::default().parse_headers(fetch.header().unwrap_or_default());
    if header.is_none() {
        eprintln!("IMAP message {uid}: the headers did not come or could not be read; shown without them");
    }
    let header = header.as_ref();
    let from = header.and_then(|header| header.from()).and_then(|address| address.first());
    let addresses = header.into_iter().flat_map(|header| [header.to(), header.cc()]).flatten();
    Some(MessageSummary {
        id: uid.to_string(),
        from: from.and_then(|from| from.name().or(from.address())).unwrap_or_default().to_string(),
        from_address: from.and_then(|from| from.address()).unwrap_or_default().to_lowercase(),
        subject: header.and_then(|header| header.subject()).unwrap_or_default().to_string(),
        date: fetch
            .internal_date()
            .map(|date| date.timestamp())
            .or_else(|| header?.date().map(|date| date.to_timestamp()))
            .unwrap_or_default(),
        preview: String::new(),
        unread: !fetch.flags().any(|flag| flag == Flag::Seen),
        flagged: fetch.flags().any(|flag| flag == Flag::Flagged),
        categories: categories(fetch),
        // As most clients guess it: mixed parts are files beside the text.
        attachments: header.and_then(|header| header.content_type()).is_some_and(|kind| {
            kind.ctype().eq_ignore_ascii_case("multipart")
                && kind.subtype().is_some_and(|sub| sub.eq_ignore_ascii_case("mixed"))
        }),
        to: addresses
            .flat_map(|list| list.iter())
            .filter_map(|address| address.address())
            .map(str::to_lowercase)
            .collect(),
        thread: header.map(thread).unwrap_or_default(),
    })
}

fn categories(fetch: &Fetch) -> Vec<String> {
    fetch
        .flags()
        .filter_map(|flag| match flag {
            Flag::Custom(keyword) => sm_core::category(&keyword),
            _ => None,
        })
        .collect()
}

// Known messages take the new flags; the rest need their headers fetched.
fn refreshed(known: &HashMap<String, MessageSummary>, flags: &[Fetch]) -> (Vec<MessageSummary>, Vec<u32>) {
    let (mut kept, mut missing) = (Vec::new(), Vec::new());
    for fetch in flags {
        let Some(uid) = fetch.uid else { continue };
        match known.get(&uid.to_string()) {
            Some(message) => kept.push(MessageSummary {
                unread: !fetch.flags().any(|flag| flag == Flag::Seen),
                flagged: fetch.flags().any(|flag| flag == Flag::Flagged),
                categories: categories(fetch),
                ..message.clone()
            }),
            None => missing.push(uid),
        }
    }
    (kept, missing)
}

fn quote(mailbox: &str) -> String {
    format!("\"{}\"", mailbox.replace('\\', "\\\\").replace('"', "\\\""))
}

// Gmail calls the Inbox's label \Inbox; the others by their folder names.
fn labelled(label: &str, add: bool) -> String {
    let name = if label == "INBOX" { "\\Inbox".to_string() } else { quote(label) };
    format!("{}X-GM-LABELS ({name})", if add { '+' } else { '-' })
}

async fn statuses(session: &mut ImapSession, mailboxes: &[&str]) -> Result<HashMap<String, (u32, u32)>> {
    let mut counts = HashMap::new();
    // One write each: Exchange garbles many small ones and hangs up.
    for some in mailboxes.chunks(20) {
        let asked = some.iter().enumerate();
        let asked = asked.map(|(at, mailbox)| format!("S{at} STATUS {} (MESSAGES UNSEEN)", quote(mailbox)));
        session.run_command_untagged(asked.collect::<Vec<_>>().join("\r\n")).await.map_err(lost)?;
        count_answers(session, some.len(), &mut counts).await?;
    }
    Ok(counts)
}

async fn count_answers(
    session: &mut ImapSession,
    asked: usize,
    counts: &mut HashMap<String, (u32, u32)>,
) -> Result<()> {
    let mut done = 0;
    while done < asked {
        let response = session.read_response().await.map_err(|error| Error::Offline(error.to_string()))?;
        let response = response.ok_or_else(|| other("the server closed the connection"))?;
        match response.parsed() {
            Response::MailboxData(MailboxDatum::Status { mailbox, status }) => {
                let (mut unread, mut total) = (0, 0);
                for attribute in status {
                    match attribute {
                        StatusAttribute::Unseen(count) => unread = *count,
                        StatusAttribute::Messages(count) => total = *count,
                        _ => {}
                    }
                }
                counts.insert(mailbox.to_string(), (unread, total));
            }
            Response::Done { .. } => done += 1,
            _ => {}
        }
    }
    Ok(())
}

const MAX_INLINE: u32 = 5 * 1024 * 1024;

struct Leaf {
    path: Vec<u32>,
    mime: String,
    size: u64,
    // Content-ID of a picture small enough to inline.
    embed: Option<String>,
}

enum Plan {
    Whole,
    Parts(Option<(Vec<u32>, bool)>, Vec<Leaf>),
}

fn dotted(path: &[u32]) -> String {
    path.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
}

fn attachment(common: &BodyContentCommon) -> bool {
    common.disposition.as_ref().is_some_and(|disposition| disposition.ty.eq_ignore_ascii_case("attachment"))
}

fn walk(structure: &BodyStructure, path: &mut Vec<u32>, texts: &mut Vec<(Vec<u32>, bool)>, leaves: &mut Vec<Leaf>) {
    let (common, other) = match structure {
        BodyStructure::Multipart { bodies, .. } => {
            for (number, body) in (1..).zip(bodies) {
                path.push(number);
                walk(body, path, texts, leaves);
                path.pop();
            }
            return;
        }
        BodyStructure::Text { common, .. } if !attachment(common) && !calendar_mime(&common.ty.subtype) => {
            texts.push((path.clone(), common.ty.subtype.eq_ignore_ascii_case("html")));
            return;
        }
        BodyStructure::Text { common, other, .. }
        | BodyStructure::Basic { common, other, .. }
        | BodyStructure::Message { common, other, .. } => (common, other),
    };
    let base64 = matches!(other.transfer_encoding, ContentEncoding::Base64);
    let embed = other
        .id
        .as_ref()
        .filter(|_| common.ty.ty.eq_ignore_ascii_case("image") && !attachment(common))
        .filter(|_| base64 && other.octets <= MAX_INLINE)
        .map(|id| id.trim().trim_start_matches('<').trim_end_matches('>').to_string());
    leaves.push(Leaf {
        path: path.clone(),
        mime: format!("{}/{}", common.ty.ty, common.ty.subtype).to_lowercase(),
        size: if base64 { u64::from(other.octets) * 3 / 4 } else { u64::from(other.octets) },
        embed,
    });
}

fn calendar_mime(subtype: &str) -> bool {
    subtype.eq_ignore_ascii_case("calendar")
}

fn invitation_leaf(leaf: &Leaf) -> bool {
    matches!(leaf.mime.as_str(), "text/calendar" | "application/ics")
}

fn decoded(header: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let header = MessageParser::default().parse_headers(header);
    let encoding = header.as_ref().and_then(|header| header.content_transfer_encoding()).map(str::to_ascii_lowercase);
    match encoding.as_deref() {
        Some("base64") => base64_decode(data),
        Some("quoted-printable") => quoted_printable_decode(data),
        _ => Some(data.to_vec()),
    }
}

fn plan(structure: &BodyStructure) -> Plan {
    match structure {
        BodyStructure::Text { .. } => Plan::Whole,
        BodyStructure::Multipart { .. } => {
            let (mut texts, mut leaves) = (Vec::new(), Vec::new());
            walk(structure, &mut Vec::new(), &mut texts, &mut leaves);
            let text = texts.iter().find(|(_, html)| *html).or(texts.first()).cloned();
            Plan::Parts(text, leaves)
        }
        // shortcut: single-part attachment mail shows empty; list it as part 1 if seen.
        _ => Plan::Parts(None, Vec::new()),
    }
}

fn unnamed(mime: &str) -> String {
    match mime.split_once('/') {
        Some(("message", "rfc822")) => "message.eml".into(),
        Some(("image", kind)) => format!("image.{kind}"),
        Some(("text", "calendar") | ("application", "ics")) => "invite.ics".into(),
        _ => "attachment".into(),
    }
}

fn parse_part(part: &str) -> Result<Vec<u32>> {
    part.split('.')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| other(format!("{part} is not a message part")))
}

const SUMMARY: &str = "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE CONTENT-TYPE MESSAGE-ID IN-REPLY-TO REFERENCES)])";
const REPLY_HEADERS: &str = "BODY.PEEK[HEADER.FIELDS (FROM REPLY-TO TO CC MESSAGE-ID REFERENCES)]";

// A quoted string, or a literal for text beyond ASCII.
fn astring(text: &str) -> String {
    let text: String = text.chars().filter(|letter| !letter.is_control()).collect();
    match text.is_ascii() {
        true => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
        false => format!("{{{}+}}\r\n{text}", text.len()),
    }
}

fn criteria(query: &str) -> String {
    let query = sm_core::search::parse(query);
    let pairs = [("TEXT", &query.words), ("FROM", &query.from), ("TO", &query.to), ("SUBJECT", &query.subject)];
    let mut parts: Vec<String> =
        pairs.iter().flat_map(|(key, list)| list.iter().map(move |text| format!("{key} {}", astring(text)))).collect();
    parts.extend(query.unread.map(|unread| if unread { "UNSEEN" } else { "SEEN" }.to_string()));
    parts.extend(query.flagged.then(|| "FLAGGED".to_string()));
    parts.extend(query.after.map(|day| format!("SINCE {}", day.format("%-d-%b-%Y"))));
    parts.extend(query.before.map(|day| format!("BEFORE {}", day.format("%-d-%b-%Y"))));
    if parts.is_empty() {
        parts.push("ALL".into());
    }
    let joined = parts.join(" ");
    let charset = if joined.is_ascii() { "" } else { "CHARSET UTF-8 " };
    format!("{charset}{joined}")
}

// Gmail search syntax via X-GM-RAW.
fn gmail_criteria(query: &str) -> String {
    let query: String = query.chars().filter(|letter| !letter.is_control()).collect();
    match query.is_ascii() {
        true => format!("X-GM-RAW \"{}\"", query.replace('\\', "\\\\").replace('"', "\\\"")),
        false => format!("CHARSET UTF-8 X-GM-RAW {{{}+}}\r\n{query}", query.len()),
    }
}

fn newest(fetches: &[Fetch]) -> Vec<MessageSummary> {
    let mut messages: Vec<MessageSummary> = fetches.iter().filter_map(summary).collect();
    messages.sort_by_key(|message| std::cmp::Reverse(message.date));
    messages
}

async fn fetch_one(session: &mut ImapSession, wire: &Wire, host: &str, uid: u32, query: &str) -> Result<Fetch> {
    let fetching = async { session.uid_fetch(uid.to_string(), query).await?.try_collect::<Vec<Fetch>>().await };
    let fetches = wire.checked(host, timed(|| format!("{host} UID FETCH {uid} {query}"), fetching).await)?;
    fetches.into_iter().find(|fetch| fetch.uid == Some(uid)).ok_or_else(|| other(format!("message {uid} is gone")))
}

impl ImapBackend {
    pub fn new(settings: ImapSettings) -> Self {
        Self {
            settings,
            smtp: None,
            password: None,
            session: None,
            wire: Arc::default(),
            heard: Instant::now(),
            open: None,
            exists: 0,
            idle: None,
            moves: None,
            folders: None,
            validity: None,
            known: HashMap::new(),
            condstore: None,
            modseq: HashMap::new(),
        }
    }

    fn gmail(&self) -> bool {
        matches!(self.settings.host.as_str(), "imap.gmail.com" | "imap.googlemail.com")
    }

    // Same password or token as IMAP.
    pub fn with_smtp(self, smtp: Option<SmtpSettings>) -> Self {
        Self { smtp, ..self }
    }

    async fn session(&mut self) -> Result<&mut ImapSession> {
        if self.wire.ended() {
            self.session = None;
            self.open = None;
        }
        if let Some(session) = self.session.as_mut().filter(|_| self.heard.elapsed() > QUIET)
            && (!matches!(tokio::time::timeout(NOOP_WAIT, session.noop()).await, Ok(Ok(()))) || self.wire.ended())
        {
            self.session = None;
            self.open = None;
        }
        self.heard = Instant::now();
        if self.session.is_none() {
            let password = self.password.as_deref().ok_or(Error::Auth(None))?;
            let host = &self.settings.host;
            self.wire.ended.store(false, Ordering::Relaxed);
            self.wire.tail.lock().unwrap_or_else(PoisonError::into_inner).clear();
            let signing_in = connect(&self.settings, password, self.wire.clone());
            self.session = Some(timed(|| format!("{host} sign-in"), signing_in).await?);
        }
        Ok(self.session.as_mut().expect("connected above"))
    }

    // Every server has an Inbox, so no names means a confused session: ask again on a fresh one.
    async fn list(&mut self) -> Result<Vec<Folder>> {
        let folders = self.names().await?;
        if !folders.is_empty() {
            return Ok(folders);
        }
        eprintln!("IMAP {}: LIST answered no folders; asking again on a new connection", self.settings.host);
        self.session = None;
        self.open = None;
        self.names().await
    }

    async fn names(&mut self) -> Result<Vec<Folder>> {
        let wire = self.wire.clone();
        let icloud = self.settings.host.ends_with("mail.me.com");
        let gmail = self.gmail();
        let host = self.settings.host.clone();
        let root = self.settings.root.clone();
        let session = self.session().await?;
        let pattern = root.as_deref().map_or_else(|| "*".to_string(), |root| quote(&format!("{root}*")));
        let listing = async { session.list(Some(""), Some(&pattern)).await?.try_collect::<Vec<Name>>().await };
        let names = wire.checked(&host, timed(|| format!("{host} LIST"), listing).await)?;
        // Under a root: its folders by their names below it, the root itself the Inbox when it can be opened.
        let relative = |name: &Name| -> Option<String> {
            let Some(root) = &root else { return Some(name.name().to_string()) };
            if name.name() == root {
                return (!name.attributes().contains(&NameAttribute::NoSelect)).then(|| "INBOX".into());
            }
            name.name().strip_prefix(root.as_str())?.strip_prefix(name.delimiter()?).map(str::to_string)
        };
        let names: Vec<(&Name, String)> = names
            .iter()
            .filter(|name| !(icloud && name.name() == "Notes"))
            .filter_map(|name| Some((name, relative(name)?)))
            .collect();
        // Count only what Gmail's web UI counts; big labels are slow.
        let counted = |name: &Name| !gmail || matches!(role(name), None | Some(Inbox | Drafts | Junk));
        let selectable: Vec<&str> = names
            .iter()
            .filter(|(name, _)| !name.attributes().contains(&NameAttribute::NoSelect) && counted(name))
            .map(|(name, _)| name.name())
            .collect();
        let counts =
            timed(|| format!("{host} STATUS of {} folders", selectable.len()), statuses(session, &selectable)).await?;
        // STATUS may hide news of the open folder.
        self.open = None;
        let mut entries: Vec<Entry> = names
            .iter()
            .map(|(name, id)| {
                let (unread, total) = counts.get(name.name()).copied().unwrap_or_default();
                let inbox = id.eq_ignore_ascii_case("INBOX").then_some(FolderRole::Inbox);
                Entry {
                    id: id.clone(),
                    delimiter: name.delimiter().map(str::to_string),
                    role: role(name).or(inbox),
                    unread,
                    total,
                }
            })
            .collect();
        let mut folders = tree(&mut entries, gmail);
        if let Some(root) = &root {
            let delimiter = names.iter().find_map(|(name, _)| name.delimiter()).unwrap_or("/").to_string();
            let full = names.iter().map(|(name, id)| (id.clone(), name.name().to_string())).collect();
            rebase(&mut folders, &full, root, &delimiter);
        }
        self.folders = Some(folders.clone());
        Ok(folders)
    }

    async fn with_role(&mut self, role: FolderRole) -> Result<String> {
        let folders = match self.folders.take() {
            Some(folders) => folders,
            None => self.list().await?,
        };
        let found = with_role(&folders, role).map(|folder| folder.id.clone());
        self.folders = Some(folders);
        found.ok_or_else(|| other(format!("there is no {} folder", role_name(role, false))))
    }

    async fn open_folder(&mut self, folder: &str, write: bool) -> Result<&mut ImapSession> {
        // A new connection has nothing open, so connect before asking what is.
        self.session().await?;
        let ready = self.open.as_ref().is_some_and(|(open, writable)| open == folder && (*writable || !write));
        if !ready {
            self.open = None;
            let host = self.settings.host.clone();
            let session = self.session().await?;
            let opening = async {
                match write {
                    true => session.select(folder).await,
                    false => session.examine(folder).await,
                }
            };
            let mailbox = timed(|| format!("{host} {} {folder}", if write { "SELECT" } else { "EXAMINE" }), opening)
                .await
                .map_err(lost)?;
            // News of the folder open before.
            while session.unsolicited_responses.try_recv().is_ok() {}
            self.exists = mailbox.exists;
            self.validity = mailbox.uid_validity;
            self.open = Some((folder.to_string(), write));
        }
        self.session().await
    }

    // A folder kept open counts on news heard since; an empty answer there may be a wrong count, so it is
    // asked again afresh rather than shown as an empty folder.
    async fn latest(&mut self, folder: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let assumed = self.open.as_ref().is_some_and(|(open, _)| open == folder);
        let messages = self.listing(folder, limit).await?;
        if !messages.is_empty() || !assumed || limit == 0 {
            return Ok(messages);
        }
        self.open = None;
        self.known.remove(folder);
        self.modseq.remove(folder);
        self.listing(folder, limit).await
    }

    async fn listing(&mut self, folder: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let wire = self.wire.clone();
        let host = self.settings.host.clone();
        let before = self.exists;
        let (mut exists, mut calm) = match self.open.as_ref().is_some_and(|(open, _)| open == folder) {
            true => {
                let (exists, gone) = self.noop(folder).await?;
                (exists, !gone && exists == before)
            }
            false => (0, false),
        };
        // A kept count of 0 would empty the list: ask the server.
        if exists == 0 {
            self.open = None;
            self.open_folder(folder, false).await?;
            (exists, calm) = (self.exists, false);
        }
        if exists == 0 || limit == 0 {
            return Ok(Vec::new());
        }
        let validity = self.validity;
        let known = match self.known.remove(folder) {
            Some((seen, known)) if seen == validity => known,
            _ => HashMap::new(),
        };
        let first = exists.saturating_sub(limit - 1).max(1);
        let whole = known.len() == (exists - first + 1) as usize;
        let since = self.modseq.remove(folder).filter(|_| calm && whole);
        if calm && whole && self.condstore.is_none() {
            let session = self.session().await?;
            self.condstore = Some(session.capabilities().await.map_err(lost)?.has_str("CONDSTORE"));
        }
        let condstore = self.condstore == Some(true);
        let seen;
        let session = self.session().await?;
        let mut messages = match since.filter(|_| condstore) {
            // Nothing came or went while the folder stayed open: only what changed since is asked for.
            Some(since) => {
                let query = format!("(UID FLAGS) (CHANGEDSINCE {since})");
                let fetching = async { session.uid_fetch("1:*", &query).await?.try_collect::<Vec<Fetch>>().await };
                let changes =
                    wire.checked(&host, timed(|| format!("{host} UID FETCH changed since"), fetching).await)?;
                seen = Some(changes.iter().filter_map(|fetch| fetch.modseq).max().unwrap_or(since).max(since));
                let (changed, _) = refreshed(&known, &changes);
                let mut known = known;
                known.extend(changed.into_iter().map(|message| (message.id.clone(), message)));
                known.into_values().collect()
            }
            None => {
                let query = if condstore { "(UID FLAGS MODSEQ)" } else { "(UID FLAGS)" };
                let fetching =
                    async { session.fetch(format!("{first}:*"), query).await?.try_collect::<Vec<Fetch>>().await };
                let flags = timed(|| format!("{host} FETCH {} flags", exists - first + 1), fetching).await;
                let flags = wire.checked(&host, flags)?;
                seen = flags.iter().filter_map(|fetch| fetch.modseq).max();
                let (mut messages, missing) = refreshed(&known, &flags);
                if !missing.is_empty() {
                    let set = missing.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
                    let fetching = async { session.uid_fetch(&set, SUMMARY).await?.try_collect::<Vec<Fetch>>().await };
                    let fetches = timed(|| format!("{host} UID FETCH {} headers", missing.len()), fetching).await;
                    let fetches = wire.checked(&host, fetches)?;
                    messages.extend(fetches.iter().filter_map(summary));
                }
                messages
            }
        };
        if let Some(top) = seen {
            self.modseq.insert(folder.to_string(), top);
        }
        messages.sort_by_key(|message| std::cmp::Reverse(message.date));
        let known = messages.iter().map(|message| (message.id.clone(), message.clone())).collect();
        self.known.insert(folder.to_string(), (validity, known));
        Ok(messages)
    }

    // NOOP is cheaper than reopening; Gmail opens big labels slowly. Also whether mail went.
    async fn noop(&mut self, folder: &str) -> Result<(u32, bool)> {
        // A new connection, made under it, has the folder to open again and its count to read anew.
        self.session().await?;
        if self.open.is_none() {
            self.open_folder(folder, false).await?;
            return Ok((self.exists, true));
        }
        let (host, mut exists, mut gone) = (self.settings.host.clone(), self.exists, false);
        let wire = self.wire.clone();
        let session = self.session().await?;
        wire.checked(&host, timed(|| format!("{host} NOOP"), session.noop()).await)?;
        let full = session.unsolicited_responses.is_full();
        while let Ok(news) = session.unsolicited_responses.try_recv() {
            match news {
                UnsolicitedResponse::Exists(count) => exists = count,
                UnsolicitedResponse::Expunge(_) => (exists, gone) = (exists.saturating_sub(1), true),
                _ => {}
            }
        }
        // Updates were dropped; reopen for the count.
        if full {
            self.open = None;
            self.open_folder(folder, false).await?;
            return Ok((self.exists, true));
        }
        self.exists = exists;
        Ok((exists, gone))
    }

    // IDLE on the inbox, or just sleep without IDLE.
    async fn watch(&mut self, most: Duration) -> Result<bool> {
        if self.idle.is_none() {
            let session = self.session().await?;
            self.idle = Some(session.capabilities().await.map_err(lost)?.has_str("IDLE"));
        }
        if self.idle == Some(false) {
            tokio::time::sleep(most).await;
            return Ok(true);
        }
        let host = self.settings.host.clone();
        let inbox = match self.settings.root {
            Some(_) => self.with_role(FolderRole::Inbox).await?,
            None => "INBOX".into(),
        };
        self.open_folder(&inbox, false).await?;
        let mut idle = self.session.take().expect("opened above").idle();
        self.open = None;
        idle.init().await.map_err(lost)?;
        let (waiting, stop) = idle.wait_with_timeout(most);
        // "still here" resets the wait; bound the total.
        self.wire.idle.store(true, Ordering::Relaxed);
        let heard = timed(|| format!("{host} IDLE"), tokio::time::timeout(most, waiting)).await;
        self.wire.idle.store(false, Ordering::Relaxed);
        drop(stop);
        self.session = Some(idle.done().await.map_err(lost)?);
        // IDLE took the news, so the kept count is stale: the next look opens the Inbox afresh.
        self.open = match heard {
            Ok(Ok(IdleResponse::NewData(_))) => None,
            _ => Some((inbox, false)),
        };
        match heard {
            Ok(Ok(IdleResponse::NewData(_))) => Ok(true),
            Ok(Err(error)) => Err(other(error)),
            _ => Ok(false),
        }
    }

    async fn store(&mut self, folder: &str, set: &str, change: &str) -> Result<()> {
        let host = self.settings.host.clone();
        let session = self.open_folder(folder, true).await?;
        let storing = async { session.uid_store(set, change).await?.try_collect::<Vec<Fetch>>().await };
        timed(|| format!("{host} UID STORE {set} {change}"), storing).await.map_err(lost)?;
        Ok(())
    }

    async fn moves(&mut self) -> Result<(bool, bool)> {
        if self.moves.is_none() {
            let found = self.session().await?.capabilities().await.map_err(lost)?;
            self.moves = Some((found.has_str("MOVE"), found.has_str("UIDPLUS")));
        }
        Ok(self.moves.unwrap_or_default())
    }

    async fn erase(&mut self, folder: &str, set: &str) -> Result<()> {
        let wire = self.wire.clone();
        let (host, (_, uidplus)) = (self.settings.host.clone(), self.moves().await?);
        self.store(folder, set, "+FLAGS.SILENT (\\Deleted)").await?;
        // Without UIDPLUS, EXPUNGE takes every deleted message: keep others' out of it meanwhile.
        let others = match uidplus {
            true => String::new(),
            false => {
                let session = self.open_folder(folder, true).await?;
                let searching = session.uid_search(format!("DELETED NOT UID {set}"));
                let found = wire.checked(&host, timed(|| format!("{host} UID SEARCH DELETED"), searching).await)?;
                found.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
            }
        };
        if !others.is_empty() {
            self.store(folder, &others, "-FLAGS.SILENT (\\Deleted)").await?;
        }
        let session = self.open_folder(folder, true).await?;
        let expunging = async {
            match uidplus {
                true => session.uid_expunge(set).await?.try_collect::<Vec<u32>>().await,
                false => session.expunge().await?.try_collect::<Vec<u32>>().await,
            }
        };
        let expunged = timed(|| format!("{host} EXPUNGE {set}"), expunging).await.map_err(lost);
        let marked = match others.is_empty() {
            true => Ok(()),
            false => self.store(folder, &others, "+FLAGS.SILENT (\\Deleted)").await,
        };
        self.open = None;
        expunged.map(drop).and(marked)
    }

    async fn reshape(&mut self, change: &FolderChange) -> Result<()> {
        let wire = self.wire.clone();
        self.folders = None;
        if let FolderChange::Empty { id } = change {
            self.open_folder(id, true).await?;
            return match self.exists {
                0 => Ok(()),
                _ => self.erase(id, "1:*").await,
            };
        }
        let (host, base) = (self.settings.host.clone(), self.settings.root.clone());
        self.open = None;
        let session = self.session().await?;
        // LIST "" "" tells the hierarchy delimiter.
        let root = async { session.list(Some(""), Some("\"\"")).await?.try_collect::<Vec<Name>>().await };
        let root = wire.checked(&host, timed(|| format!("{host} LIST delimiter"), root).await)?;
        let delimiter = root.first().and_then(|name| name.delimiter()).unwrap_or("/").to_string();
        let named = |name: &str| match name.contains(delimiter.as_str()) || name.trim().is_empty() {
            true => Err(other(format!("A folder's name can't be empty or have {delimiter} in it."))),
            false => Ok(utf7_imap::encode_utf7_imap(name.trim().to_string())),
        };
        let under = |parent: Option<&str>, leaf: &str| match parent.or(base.as_deref()) {
            Some(parent) => format!("{parent}{delimiter}{leaf}"),
            None => leaf.to_string(),
        };
        let parent_of = |id: &str| id.rsplit_once(delimiter.as_str()).map(|(parent, _)| parent.to_string());
        let leaf_of = |id: &str| id.rsplit(delimiter.as_str()).next().unwrap_or(id).to_string();
        match change {
            FolderChange::Create { parent, name } => {
                let id = under(parent.as_deref(), &named(name)?);
                timed(|| format!("{host} CREATE"), session.create(&id)).await.map_err(lost)?;
                // Some servers list only subscribed folders to other apps.
                let _ = session.subscribe(&id).await;
            }
            FolderChange::Rename { id, name } => {
                let to = under(parent_of(id).as_deref(), &named(name)?);
                timed(|| format!("{host} RENAME"), session.rename(id, &to)).await.map_err(lost)?;
            }
            FolderChange::Move { id, parent } => {
                let to = under(parent.as_deref(), &leaf_of(id));
                timed(|| format!("{host} RENAME"), session.rename(id, &to)).await.map_err(lost)?;
            }
            FolderChange::Delete { id } => {
                let pattern = format!("{id}{delimiter}*");
                let inside =
                    async { session.list(Some(""), Some(&quote(&pattern))).await?.try_collect::<Vec<Name>>().await };
                let inside = wire.checked(&host, timed(|| format!("{host} LIST {pattern}"), inside).await)?;
                let mut ids: Vec<String> = inside.iter().map(|name| name.name().to_string()).collect();
                // Deepest first; servers refuse a folder that still has folders.
                ids.sort_by_key(|id| std::cmp::Reverse(id.len()));
                ids.push(id.clone());
                for id in ids {
                    let _ = session.unsubscribe(&id).await;
                    timed(|| format!("{host} DELETE"), session.delete(&id)).await.map_err(lost)?;
                }
            }
            FolderChange::Empty { .. } => {}
        }
        Ok(())
    }

    async fn relocate(&mut self, folder: &str, set: &str, to: &str) -> Result<()> {
        let (host, (moves, _)) = (self.settings.host.clone(), self.moves().await?);
        let session = self.open_folder(folder, true).await?;
        if !moves {
            timed(|| format!("{host} UID COPY {set}"), session.uid_copy(set, to)).await.map_err(lost)?;
            return self.erase(folder, set).await;
        }
        let moved = timed(|| format!("{host} UID MOVE {set}"), session.uid_mv(set, to)).await.map_err(lost);
        self.open = None;
        moved
    }

    async fn find(&mut self, folder: &str, query: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let wire = self.wire.clone();
        let host = self.settings.host.clone();
        let criteria = if self.gmail() { gmail_criteria(query) } else { criteria(query) };
        let session = self.open_folder(folder, false).await?;
        let searching = timed(|| format!("{host} UID SEARCH"), session.uid_search(criteria));
        let mut uids: Vec<u32> = wire.checked(&host, searching.await)?.into_iter().collect();
        uids.sort_unstable_by(|a, b| b.cmp(a));
        uids.truncate(limit as usize);
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set: Vec<String> = uids.iter().map(u32::to_string).collect();
        let fetching = async { session.uid_fetch(set.join(","), SUMMARY).await?.try_collect::<Vec<Fetch>>().await };
        let fetches =
            wire.checked(&host, timed(|| format!("{host} UID FETCH {} headers", set.len()), fetching).await)?;
        Ok(newest(&fetches))
    }

    async fn text(&mut self, folder: &str, uid: u32) -> Result<MessageBody> {
        let wire = self.wire.clone();
        let host = self.settings.host.clone();
        let session = self.open_folder(folder, false).await?;
        let structure = fetch_one(session, &wire, &host, uid, "BODYSTRUCTURE").await?;
        let (text, leaves) = match structure.bodystructure().map(plan).unwrap_or(Plan::Whole) {
            Plan::Whole => {
                return read(fetch_one(session, &wire, &host, uid, "BODY.PEEK[]").await?.body().unwrap_or_default());
            }
            Plan::Parts(text, leaves) => (text, leaves),
        };
        let html = text.as_ref().is_some_and(|(_, html)| *html);
        let mut query = vec![REPLY_HEADERS.to_string()];
        if let Some((path, _)) = &text {
            query.push(format!("BODY.PEEK[{0}.MIME] BODY.PEEK[{0}]", dotted(path)));
        }
        let invite = leaves.iter().position(invitation_leaf);
        for (at, leaf) in leaves.iter().enumerate() {
            if (html && leaf.embed.is_some()) || invite == Some(at) {
                query.push(format!("BODY.PEEK[{}]", dotted(&leaf.path)));
            }
            query.push(format!("BODY.PEEK[{}.MIME]", dotted(&leaf.path)));
        }
        let fetch = fetch_one(session, &wire, &host, uid, &format!("({})", query.join(" "))).await?;
        let section = |path: &[u32], mime: bool| {
            fetch.section(&SectionPath::Part(path.to_vec(), mime.then_some(MessageSection::Mime))).unwrap_or_default()
        };
        let mut body = match &text {
            Some((path, _)) => {
                let mut raw = section(path, true).to_vec();
                if !raw.ends_with(b"\n\n") && !raw.ends_with(b"\r\n\r\n") {
                    raw.extend_from_slice(b"\r\n");
                }
                raw.extend_from_slice(section(path, false));
                read(&raw)?
            }
            None => MessageBody::default(),
        };
        if let Some(leaf) = invite.map(|at| &leaves[at]) {
            let data = decoded(section(&leaf.path, true), section(&leaf.path, false));
            body.invitation = data.map(|data| String::from_utf8_lossy(&data).into_owned());
        }
        let parsed = MessageParser::default().parse_headers(fetch.header().unwrap_or_default());
        body.headers = parsed.as_ref().map(headers).unwrap_or_default();
        for leaf in leaves {
            let cid = leaf.embed.as_ref().map(|id| format!("cid:{id}"));
            if let (Some(cid), Some(page)) = (cid.filter(|_| html), body.html.as_mut())
                && page.contains(&cid)
            {
                let base64: String = section(&leaf.path, false)
                    .iter()
                    .filter(|byte| !byte.is_ascii_whitespace())
                    .map(|&byte| byte as char)
                    .collect();
                *page = page.replace(&cid, &format!("data:{};base64,{base64}", leaf.mime));
                continue;
            }
            let header = MessageParser::default().parse_headers(section(&leaf.path, true));
            let name = header.as_ref().and_then(|header| header.attachment_name()).map(str::to_string);
            body.attachments.push(Attachment {
                id: dotted(&leaf.path),
                name: name.unwrap_or_else(|| unnamed(&leaf.mime)),
                mime: leaf.mime,
                size: leaf.size,
            });
        }
        Ok(body)
    }

    async fn source(&mut self, folder: &str, uid: u32) -> Result<Vec<u8>> {
        let wire = self.wire.clone();
        let host = self.settings.host.clone();
        let session = self.open_folder(folder, false).await?;
        Ok(fetch_one(session, &wire, &host, uid, "BODY.PEEK[]").await?.body().unwrap_or_default().to_vec())
    }

    async fn part(&mut self, folder: &str, uid: u32, path: Vec<u32>) -> Result<Vec<u8>> {
        let wire = self.wire.clone();
        let (part, host) = (dotted(&path), self.settings.host.clone());
        let session = self.open_folder(folder, false).await?;
        let fetch =
            fetch_one(session, &wire, &host, uid, &format!("(BODY.PEEK[{part}.MIME] BODY.PEEK[{part}])")).await?;
        let header = fetch.section(&SectionPath::Part(path.clone(), Some(MessageSection::Mime))).unwrap_or_default();
        let data = fetch.section(&SectionPath::Part(path, None)).ok_or_else(|| other("the attachment is gone"))?;
        decoded(header, data).ok_or_else(|| other("the attachment could not be decoded"))
    }

    async fn keep_draft(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<String> {
        let wire = self.wire.clone();
        let (drafts, host) = (self.with_role(FolderRole::Drafts).await?, self.settings.host.clone());
        let (mime, id) = sm_smtp::compose(message, files);
        let session = self.open_folder(&drafts, false).await?;
        let appending = session.append(&drafts, Some("(\\Seen \\Draft)"), None, &mime);
        timed(|| format!("{host} APPEND draft {} bytes", mime.len()), appending).await.map_err(lost)?;
        // Some servers give no APPENDUID: find it by its Message-ID.
        self.open = None;
        let session = self.open_folder(&drafts, false).await?;
        let searching = session.uid_search(format!("HEADER Message-ID \"{id}\""));
        let found = wire.checked(&host, timed(|| format!("{host} UID SEARCH Message-ID"), searching).await)?;
        let saved = found.into_iter().max().ok_or_else(|| other("the draft was saved but could not be found"))?;
        if let Some(old) = message.draft.as_deref().and_then(|old| uid(old).ok()) {
            self.erase(&drafts, &old.to_string()).await?;
        }
        Ok(saved.to_string())
    }

    async fn keep_sent(&mut self, mime: &[u8], id: &str) -> Result<()> {
        let wire = self.wire.clone();
        let sent = self.with_role(FolderRole::Sent).await?;
        let host = self.settings.host.clone();
        let session = self.open_folder(&sent, false).await?;
        // Skip if the server already filed it (Gmail, maybe iCloud).
        let searching = session.uid_search(format!("HEADER Message-ID \"{id}\""));
        let found = wire.checked(&host, timed(|| format!("{host} UID SEARCH Message-ID"), searching).await)?;
        if found.is_empty() {
            let appending = session.append(&sent, Some("(\\Seen)"), None, mime);
            timed(|| format!("{host} APPEND {} bytes", mime.len()), appending).await.map_err(lost)?;
        }
        Ok(())
    }

    // shortcut: the library cannot read STATUS's SIZE, so each message's size is asked; use it once it can.
    async fn sizes(&mut self, folders: &[String]) -> Result<Storage> {
        let mut storage = Storage::default();
        let session = self.session().await?;
        if session.capabilities().await.map_err(lost)?.has_str("QUOTA") {
            // Some servers offer it and refuse; the sizes are still worth showing.
            match session.get_quota_root("INBOX").await.map_err(lost) {
                Ok((_, quotas)) => {
                    let kept = quotas.into_iter().flat_map(|quota| quota.resources);
                    let kept = kept.into_iter().find(|kept| kept.name == QuotaResourceName::Storage);
                    storage.used = kept.as_ref().map(|kept| kept.usage * 1024);
                    storage.limit = kept.map(|kept| kept.limit * 1024).filter(|limit| *limit > 0);
                }
                Err(Error::Other(_)) => {}
                Err(error) => return Err(error),
            }
        }
        for folder in folders {
            self.open_folder(folder, false).await?;
            if self.exists == 0 {
                storage.folders.push((folder.clone(), 0));
                continue;
            }
            let host = self.settings.host.clone();
            let session = self.session().await?;
            let sizes = async {
                let mut found = session.fetch("1:*", "RFC822.SIZE").await?;
                let mut sum = 0;
                while let Some(message) = found.try_next().await? {
                    sum += u64::from(message.size.unwrap_or(0));
                }
                Ok(sum)
            };
            let sum = timed(|| format!("{host} sizes in {folder}"), sizes).await.map_err(lost)?;
            storage.folders.push((folder.clone(), sum));
        }
        Ok(storage)
    }

    async fn sieve(&mut self) -> Result<Option<sieve::Sieve<Box<dyn Stream>>>> {
        // Gmail's filters go through its API instead; the login's script isn't a shared mailbox's.
        if self.settings.oauth || self.settings.root.is_some() {
            return Ok(None);
        }
        let (settings, password) = (self.settings.clone(), self.password.clone().ok_or(Error::Auth(None))?);
        sieve::connect(&settings, &password).await
    }

    async fn change_script(&mut self, change: impl FnOnce(&str) -> Result<String>) -> Result<()> {
        let mut sieve = self.sieve().await?.ok_or_else(|| other("this server keeps no rules"))?;
        let (name, script) = sieve.active().await?.unzip();
        let written = change(&script.unwrap_or_default())?;
        sieve.put(name.as_deref(), &written).await?;
        sieve.logout().await;
        Ok(())
    }

    async fn change_rules(&mut self, change: impl FnOnce(&mut Vec<Rule>)) -> Result<()> {
        let trash = self.with_role(Trash).await;
        let trash = self.after(trash).ok();
        self.change_script(|script| {
            let mut rules = sieve::rules_in(script);
            change(&mut rules);
            // fileinto takes the folder's name as UTF-8, not IMAP's UTF-7.
            let mailbox = |id: &str| utf7_imap::decode_utf7_imap(id.to_string());
            sieve::with_rules(script, &rules, mailbox, trash.as_deref())
        })
        .await
    }

    fn after<T>(&mut self, result: Result<T>) -> Result<T> {
        let result = match result {
            Ok(_) if self.wire.ended() => {
                eprintln!("IMAP {}: the connection ended under a command", self.settings.host);
                Err(Error::Offline(format!("{} closed the connection", self.settings.host)))
            }
            result => result,
        };
        if result.is_err() {
            self.session = None;
            self.open = None;
            self.folders = None;
        }
        result
    }
}

// A reused connection may have died unseen; a read is asked once more on a fresh one.
macro_rules! read {
    ($backend:ident, $job:expr) => {{
        let reused = $backend.session.is_some();
        let result = $job;
        match $backend.after(result) {
            Err(Error::Offline(why)) if reused => {
                eprintln!("IMAP {}: {why}; asking again on a new connection", $backend.settings.host);
                let result = $job;
                $backend.after(result)
            }
            result => result,
        }
    }};
}

impl MailBackend for ImapBackend {
    fn set_secret(&mut self, secret: String) {
        self.password = Some(secret);
        self.session = None;
        self.open = None;
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        read!(self, self.list().await)
    }

    async fn messages(&mut self, folder: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        read!(self, self.latest(folder, limit).await)
    }

    async fn body(&mut self, folder: &str, id: &str) -> Result<MessageBody> {
        let uid = uid(id)?;
        read!(self, self.text(folder, uid).await)
    }

    async fn search(&mut self, folder: &str, query: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        read!(self, self.find(folder, query, limit).await)
    }

    async fn import(&mut self, folder: &str, messages: &[Vec<u8>]) -> Result<()> {
        let host = self.settings.host.clone();
        let result = async {
            let session = self.open_folder(folder, false).await?;
            for mime in messages {
                let appending = session.append(folder, Some("(\\Seen)"), None, mime);
                timed(|| format!("{host} APPEND {} bytes", mime.len()), appending).await.map_err(lost)?;
            }
            Ok(())
        }
        .await;
        self.open = None;
        self.after(result)
    }

    async fn attachment(&mut self, folder: &str, id: &str, part: &str) -> Result<Vec<u8>> {
        let uid = uid(id)?;
        let part = (part != sm_core::SOURCE).then(|| parse_part(part)).transpose()?;
        read!(
            self,
            match &part {
                None => self.source(folder, uid).await,
                Some(part) => self.part(folder, uid, part.clone()).await,
            }
        )
    }

    async fn set_read(&mut self, folder: &str, id: &str, read: bool) -> Result<()> {
        let change = if read { "+FLAGS.SILENT (\\Seen)" } else { "-FLAGS.SILENT (\\Seen)" };
        let result = match uid(id) {
            Ok(uid) => self.store(folder, &uid.to_string(), change).await,
            Err(error) => Err(error),
        };
        self.after(result)
    }

    async fn set_flagged(&mut self, folder: &str, ids: &[String], flagged: bool) -> Result<()> {
        let change = if flagged { "+FLAGS.SILENT (\\Flagged)" } else { "-FLAGS.SILENT (\\Flagged)" };
        let result = match uid_set(ids) {
            Ok(set) => self.store(folder, &set, change).await,
            Err(error) => Err(error),
        };
        self.after(result)
    }

    async fn categorize(&mut self, folder: &str, ids: &[String], name: &str, add: bool) -> Result<()> {
        let Some(keyword) = sm_core::keyword(name) else {
            return Err(other(sm_core::t!("mail.categories.bad_name", name = name)));
        };
        let change = format!("{}FLAGS.SILENT ({keyword})", if add { '+' } else { '-' });
        let result = match uid_set(ids) {
            Ok(set) => self.store(folder, &set, &change).await,
            Err(error) => Err(error),
        };
        self.after(result)
    }

    async fn move_to(&mut self, folder: &str, ids: &[String], to: &str) -> Result<()> {
        let result = match uid_set(ids) {
            Ok(set) => self.relocate(folder, &set, to).await,
            Err(error) => Err(error),
        };
        self.after(result)
    }

    async fn delete(&mut self, folder: &str, ids: &[String]) -> Result<()> {
        let result = match uid_set(ids) {
            Ok(set) => self.erase(folder, &set).await,
            Err(error) => Err(error),
        };
        self.after(result)
    }

    async fn label(&mut self, folder: &str, ids: &[String], label: &str, add: bool) -> Result<()> {
        let result = match (self.gmail(), uid_set(ids)) {
            (false, _) => Err(other("only Gmail has labels")),
            (true, Ok(set)) => self.store(folder, &set, &labelled(label, add)).await,
            (true, Err(error)) => Err(error),
        };
        // Taking the label of the open folder takes the mail out of it.
        self.open = None;
        self.after(result)
    }

    async fn save_draft(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<String> {
        let result = self.keep_draft(message, files).await;
        self.after(result)
    }

    async fn change_folder(&mut self, change: &FolderChange) -> Result<()> {
        let result = self.reshape(change).await;
        self.after(result)
    }

    async fn delete_draft(&mut self, id: &str) -> Result<()> {
        let result = match self.with_role(FolderRole::Drafts).await {
            Ok(drafts) => self.erase(&drafts, &uid(id)?.to_string()).await,
            Err(error) => Err(error),
        };
        self.after(result)
    }

    async fn send(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<Option<String>> {
        let host = &self.settings.host;
        let smtp = self.smtp.clone().ok_or_else(|| {
            other(format!("No SMTP server is known for {host}: add smtp = {{ host = \"…\", port = 465 }} to the account in accounts.toml"))
        })?;
        let secret = self.password.clone().ok_or(Error::Auth(None))?;
        let username = smtp.username.clone().unwrap_or_else(|| self.settings.username.clone());
        let mut files = files.to_vec();
        if let Some(original) = message.original.as_ref().filter(|original| original.respond == Respond::Forward) {
            let uid = uid(&original.id)?;
            for kept in &original.attachments {
                let data = self.part(&original.folder, uid, parse_part(&kept.id)?).await;
                let data = self.after(data)?;
                files.push(NewAttachment { name: kept.name.clone(), mime: kept.mime.clone(), data });
            }
        }
        let (mime, id) = sm_smtp::compose(message, &files);
        let sending = sm_smtp::send(&smtp, &username, &secret, self.settings.oauth, message, &mime);
        timed(|| format!("{} SMTP {} bytes", smtp.host, mime.len()), sending).await?;
        if let Some(original) = &message.original
            && let Ok(uid) = uid(&original.id)
        {
            let flag = if original.respond == Respond::Forward { "$Forwarded" } else { "\\Answered" };
            // Sent is what counts; a lost mark is only logged.
            if let Err(error) = self.store(&original.folder, &uid.to_string(), &format!("+FLAGS.SILENT ({flag})")).await
            {
                eprintln!("{} could not be marked {flag}: {error}", original.id);
            }
        }
        // Gmail files what it sends in Sent itself.
        if self.gmail() {
            return Ok(None);
        }
        let kept = self.keep_sent(&mime, &id).await;
        Ok(self.after(kept).err().map(|error| format!("The message was sent, but no copy was saved in Sent: {error}")))
    }

    async fn changes(&mut self, most: Duration) -> Result<bool> {
        let result = self.watch(most).await;
        self.after(result)
    }

    // Sieve where the server has ManageSieve; else the app runs the rules.
    async fn rules(&mut self) -> Result<Option<Vec<Rule>>> {
        let Some(mut sieve) = self.sieve().await? else { return Ok(None) };
        let script = sieve.active().await?;
        sieve.logout().await;
        Ok(Some(script.map(|(_, script)| sieve::rules_in(&script)).unwrap_or_default()))
    }

    async fn shared_mailboxes(&mut self) -> Result<Vec<SharedMailbox>> {
        let (wire, host) = (self.wire.clone(), self.settings.host.clone());
        let session = self.session().await?;
        let listing = async { session.list(Some(""), Some("*")).await?.try_collect::<Vec<Name>>().await };
        let names = wire.checked(&host, timed(|| format!("{host} LIST"), listing).await)?;
        let names: Vec<(String, Option<String>)> =
            names.iter().map(|name| (name.name().to_string(), name.delimiter().map(str::to_string))).collect();
        Ok(shared_roots(&names))
    }

    async fn storage(&mut self, folders: &[String]) -> Result<Storage> {
        read!(self, self.sizes(folders).await)
    }

    async fn auto_reply(&mut self) -> Result<AutoReply> {
        let mut sieve = self.sieve().await?.ok_or_else(|| other("this server takes no automatic replies"))?;
        let script = sieve.active().await?;
        sieve.logout().await;
        Ok(script.map(|(_, script)| sieve::auto_reply_in(&script)).unwrap_or_default())
    }

    async fn set_auto_reply(&mut self, reply: &AutoReply) -> Result<AutoReply> {
        self.change_script(|script| sieve::with_auto_reply(script, reply)).await?;
        Ok(reply.clone())
    }

    async fn save_rule(&mut self, before: Option<&Rule>, rule: &Rule) -> Result<()> {
        self.change_rules(|rules| match before.and_then(|before| before.id.parse::<usize>().ok()) {
            Some(at) if at < rules.len() => rules[at] = rule.clone(),
            _ => rules.push(rule.clone()),
        })
        .await
    }

    async fn swap_rules(&mut self, first: &Rule, second: &Rule) -> Result<()> {
        self.change_rules(|rules| {
            if let (Ok(first), Ok(second)) = (first.id.parse::<usize>(), second.id.parse::<usize>())
                && first.max(second) < rules.len()
            {
                rules.swap(first, second);
            }
        })
        .await
    }

    async fn delete_rule(&mut self, rule: &Rule) -> Result<()> {
        self.change_rules(|rules| {
            if let Ok(at) = rule.id.parse::<usize>()
                && at < rules.len()
            {
                rules.remove(at);
            }
        })
        .await
    }
}

fn with_role(folders: &[Folder], role: FolderRole) -> Option<&Folder> {
    folders.iter().find_map(|folder| match folder.role == Some(role) {
        true => Some(folder),
        false => with_role(&folder.children, role),
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn a_silent_server_ends_the_read_unless_idling() {
        let wire = std::sync::Arc::new(super::Wire::default());
        let (_server, client) = tokio::io::duplex(64);
        let mut watched = super::Watched { inner: Box::new(client), wire: wire.clone(), silent: None };
        let mut byte = [0; 1];
        let read = tokio::time::timeout(super::SILENCE * 3, watched.read(&mut byte)).await;
        assert_eq!(read.unwrap().unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(wire.ended());
        wire.idle.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(tokio::time::timeout(super::SILENCE * 2, watched.read(&mut byte)).await.is_err());
    }

    #[test]
    fn finds_others_mailboxes_under_the_usual_folders() {
        let names = [
            ("INBOX", "/"),
            ("Other Users/anna", "/"),
            ("Other Users/anna/Sent", "/"),
            ("shared/support@example.com/INBOX", "/"),
            ("user.bob.Drafts", "."),
            ("Projects/Other Users", "/"),
        ]
        .map(|(name, delimiter)| (name.to_string(), Some(delimiter.to_string())));
        let found = super::shared_roots(&names);
        let places: Vec<&str> = found.iter().map(|mailbox| mailbox.place.as_str()).collect();
        assert_eq!(places, ["Other Users/anna", "shared/support@example.com", "user.bob"]);
        assert_eq!((found[1].name.as_str(), found[1].address.as_str()), ("support@example.com", "support@example.com"));
        assert_eq!(found[0].address, "");
    }

    #[test]
    fn shared_folders_keep_the_servers_names() {
        let folder = |id: &str, children| super::Folder {
            id: id.into(),
            name: String::new(),
            role: None,
            unread: 0,
            total: 0,
            children,
        };
        let mut folders = vec![folder("INBOX", vec![folder("INBOX/Old", Vec::new())])];
        let names = std::collections::HashMap::from([("INBOX".to_string(), "Other Users/anna".to_string())]);
        super::rebase(&mut folders, &names, "Other Users/anna", "/");
        assert_eq!(folders[0].id, "Other Users/anna");
        assert_eq!(folders[0].children[0].id, "Other Users/anna/INBOX/Old");
    }

    #[test]
    fn finds_the_invitation_beside_the_text() {
        let raw = "From: Ann <ann@example.com>\r\nSubject: Planning\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nCome along.\r\n\
--b\r\nContent-Type: text/calendar; method=REQUEST; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n\
QkVHSU46VkNBTEVOREFSDQpNRVRIT0Q6UkVRVUVTVA0KRU5EOlZDQUxFTkRBUg0K\r\n--b--\r\n";
        let body = read(raw.as_bytes()).unwrap();
        assert_eq!(body.text.trim(), "Come along.");
        assert_eq!(body.invitation.as_deref(), Some("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n"));
    }

    use super::*;

    #[test]
    fn keeps_the_servers_words_of_a_refusal() {
        assert_eq!(said(r#"code: None, info: Some("Authentication failed")"#), "Authentication failed");
        assert_eq!(said("Invalid credentials"), "Invalid credentials");
    }

    #[test]
    fn names_gmail_labels() {
        assert_eq!(labelled("INBOX", false), "-X-GM-LABELS (\\Inbox)");
        assert_eq!(labelled("Travel/2026", true), "+X-GM-LABELS (\"Travel/2026\")");
    }

    fn entry(id: &str, role: Option<FolderRole>) -> Entry {
        Entry { id: id.into(), delimiter: Some("/".into()), role, unread: 1, total: 2 }
    }

    fn outline(folders: &[Folder], depth: usize, lines: &mut Vec<String>) {
        for folder in folders {
            lines.push(format!("{}{} [{}]", " ".repeat(depth), folder.name, folder.id));
            outline(&folder.children, depth + 1, lines);
        }
    }

    #[test]
    fn guesses_yahoo_folders_without_flags() {
        let mut entries = ["INBOX", "Draft", "Bulk Mail"].map(|id| entry(id, None));
        guess_roles(&mut entries);
        assert_eq!(entries.map(|entry| entry.role), [None, Some(FolderRole::Drafts), Some(FolderRole::Junk)]);
    }

    #[test]
    fn puts_special_folders_first_and_sorts_the_rest() {
        let mut entries = [
            "Sent Items",
            "Archive",
            "Remoxio",
            "Remoxio/Info",
            "Remoxio/Support",
            "Remoxio/Store",
            "Junk E-mail",
            "Sent",
            "Sent Messages",
            "Junk",
            "Deleted Messages",
            "Drafts",
            "INBOX",
            "Entw&APw-rfe",
            "Travel/2026",
        ]
        .map(|id| {
            let role = match id {
                "INBOX" => Some(FolderRole::Inbox),
                "Sent Messages" => Some(FolderRole::Sent),
                "Deleted Messages" => Some(FolderRole::Trash),
                _ => None,
            };
            entry(id, role)
        });
        let folders = tree(&mut entries, false);
        let mut lines = Vec::new();
        outline(&folders, 0, &mut lines);
        assert_eq!(
            lines,
            [
                "Inbox [INBOX]",
                "Drafts [Drafts]",
                "Sent [Sent Messages]",
                "Junk [Junk]",
                "Trash [Deleted Messages]",
                "Archive [Archive]",
                "Entwürfe [Entw&APw-rfe]",
                "Junk E-mail [Junk E-mail]",
                "Remoxio [Remoxio]",
                " Info [Remoxio/Info]",
                " Store [Remoxio/Store]",
                " Support [Remoxio/Support]",
                "Sent [Sent]",
                "Sent Items [Sent Items]",
                "Travel [Travel]",
                " 2026 [Travel/2026]",
            ]
        );
        assert_eq!((folders[1].role, folders[1].unread, folders[1].total), (Some(FolderRole::Drafts), 1, 2));
        assert_eq!((folders[9].role, folders[11].unread), (None, 0));
    }

    #[test]
    fn hands_gmail_its_own_search_words() {
        assert_eq!(
            criteria(r#"from:ada "big plan" is:unread before:2026-12-01 has:attachment"#),
            r#"TEXT "big plan" FROM "ada" UNSEEN BEFORE 1-Dec-2026"#
        );
        assert_eq!(criteria("Café"), "CHARSET UTF-8 TEXT {5+}\r\nCafé");
        assert_eq!(criteria("has:attachment"), "ALL");
        assert_eq!(gmail_criteria(r#"from:ada "big \ plan""#), r#"X-GM-RAW "from:ada \"big \\ plan\"""#);
        assert_eq!(gmail_criteria("Café"), "CHARSET UTF-8 X-GM-RAW {5+}\r\nCafé");
    }

    #[test]
    fn lays_out_gmail_like_its_web_page() {
        let mut entries = [
            ("INBOX", Some(Inbox)),
            ("[Gmail]", None),
            ("[Gmail]/All Mail", Some(All)),
            ("[Gmail]/Drafts", Some(Drafts)),
            ("[Gmail]/Important", Some(Important)),
            ("[Gmail]/Elk&APw-ld&APY-tt levelek", Some(Sent)),
            ("[Gmail]/Spam", Some(Junk)),
            ("[Gmail]/Starred", Some(Flagged)),
            ("[Gmail]/Trash", Some(Trash)),
            ("Work/Clients", None),
            ("Receipts", None),
        ]
        .map(|(id, role)| entry(id, role));
        let mut lines = Vec::new();
        outline(&tree(&mut entries, true), 0, &mut lines);
        assert_eq!(
            lines,
            [
                "Inbox [INBOX]",
                "Starred [[Gmail]/Starred]",
                "Important [[Gmail]/Important]",
                "Sent [[Gmail]/Elk&APw-ld&APY-tt levelek]",
                "Drafts [[Gmail]/Drafts]",
                "All Mail [[Gmail]/All Mail]",
                "Spam [[Gmail]/Spam]",
                "Trash [[Gmail]/Trash]",
                "Receipts [Receipts]",
                "Work [Work]",
                " Clients [Work/Clients]",
            ]
        );
    }

    #[tokio::test]
    async fn signs_in_again_when_a_quiet_connection_went_dead() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            // The first connection stops answering after sign-in, like one lost in sleep.
            for first in [true, false] {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    writer.write_all(b"* OK ready\r\n").await.unwrap();
                    let mut signed_in = false;
                    while let Ok(Some(line)) = lines.next_line().await {
                        if first && signed_in {
                            continue;
                        }
                        let tag = line.split(' ').next().unwrap_or_default();
                        signed_in = true;
                        writer.write_all(format!("{tag} OK done\r\n").as_bytes()).await.unwrap();
                    }
                });
            }
        });
        let settings =
            ImapSettings { host: "127.0.0.1".into(), port, tls: false, username: "u".into(), oauth: false, root: None };
        let mut backend = ImapBackend::new(settings);
        backend.set_secret("p".into());
        backend.session().await.unwrap();
        backend.heard = Instant::now() - QUIET * 2;
        let answered = async { backend.session().await?.noop().await.map_err(lost) };
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5), answered).await, Ok(Ok(()))));
    }
}
