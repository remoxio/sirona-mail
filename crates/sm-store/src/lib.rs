use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, params};
use sm_core::{
    Attachment, Attendee, Calendar, CalendarEvent, Contact, Folder, FolderRole, Headers, Mailbox, MessageBody,
    MessageSummary, Note, Repeat, Reply,
};

pub use rusqlite::Error;
pub type Result<T> = std::result::Result<T, Error>;

const SCHEMA: &str = "
CREATE TABLE account (id INTEGER PRIMARY KEY, address TEXT NOT NULL UNIQUE);
CREATE TABLE sync_state (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    scope TEXT NOT NULL,
    synced_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, scope)
);
CREATE TABLE folder (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    parent TEXT,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    role TEXT,
    unread INTEGER NOT NULL,
    total INTEGER NOT NULL,
    PRIMARY KEY (account_id, id)
);
CREATE TABLE message (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    uid INTEGER NOT NULL,
    sender TEXT NOT NULL,
    subject TEXT NOT NULL,
    date INTEGER NOT NULL,
    preview TEXT NOT NULL,
    unread INTEGER NOT NULL,
    PRIMARY KEY (account_id, folder, uid)
);
CREATE TABLE message_body (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    uid INTEGER NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (account_id, folder, uid)
);
CREATE TABLE calendar (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    color INTEGER,
    PRIMARY KEY (account_id, id)
);
CREATE TABLE event (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    calendar TEXT NOT NULL,
    title TEXT NOT NULL,
    location TEXT NOT NULL,
    starts_at INTEGER NOT NULL,
    ends_at INTEGER NOT NULL,
    all_day INTEGER NOT NULL
);
CREATE INDEX event_by_start ON event (account_id, starts_at);
CREATE TABLE contact (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    organization TEXT NOT NULL,
    emails TEXT NOT NULL,
    phones TEXT NOT NULL,
    PRIMARY KEY (account_id, id)
);
";

// Ids as text; IMAP UIDs in decimal.
const MESSAGE_IDS: &str = "BEGIN;
CREATE TABLE message_text_id (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    id TEXT NOT NULL,
    sender TEXT NOT NULL,
    subject TEXT NOT NULL,
    date INTEGER NOT NULL,
    preview TEXT NOT NULL,
    unread INTEGER NOT NULL,
    PRIMARY KEY (account_id, folder, id)
);
INSERT INTO message_text_id SELECT account_id, folder, CAST(uid AS TEXT), sender, subject, date, preview, unread
    FROM message ORDER BY rowid;
DROP TABLE message;
ALTER TABLE message_text_id RENAME TO message;
CREATE TABLE message_body_text_id (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    id TEXT NOT NULL,
    text TEXT NOT NULL,
    html TEXT,
    PRIMARY KEY (account_id, folder, id)
);
INSERT INTO message_body_text_id SELECT account_id, folder, CAST(uid AS TEXT), text, html FROM message_body;
DROP TABLE message_body;
ALTER TABLE message_body_text_id RENAME TO message_body;
PRAGMA user_version = 3;
COMMIT;";

// Drop bodies cached before attachment lists existed.
const ATTACHMENTS: &str = "BEGIN;
DELETE FROM message_body;
CREATE TABLE attachment (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    message_id TEXT NOT NULL,
    id TEXT NOT NULL,
    name TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    PRIMARY KEY (account_id, folder, message_id, id)
);
PRAGMA user_version = 4;
COMMIT;";

// Bodies kept before this are fetched again for their reply headers.
const HEADERS: &str = "BEGIN;
ALTER TABLE message_body ADD COLUMN headers TEXT;
PRAGMA user_version = 5;
COMMIT;";

const FLAGS: &str = "BEGIN;
ALTER TABLE message ADD COLUMN flagged INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 6;
COMMIT;";

const WAITING: &str = "BEGIN;
CREATE TABLE waiting (
    number INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    folder TEXT NOT NULL,
    ids TEXT NOT NULL,
    value TEXT NOT NULL
);
PRAGMA user_version = 7;
COMMIT;";

// Events are a cache: those kept before their details are fetched again.
const EVENT_DETAILS: &str = "BEGIN;
DROP TABLE event;
CREATE TABLE event (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    calendar TEXT NOT NULL,
    title TEXT NOT NULL,
    location TEXT NOT NULL,
    starts_at INTEGER NOT NULL,
    ends_at INTEGER NOT NULL,
    all_day INTEGER NOT NULL,
    repeats INTEGER NOT NULL,
    notes TEXT NOT NULL,
    people TEXT NOT NULL,
    join_link TEXT
);
CREATE INDEX event_by_start ON event (account_id, starts_at);
DELETE FROM sync_state WHERE scope LIKE 'events:%';
PRAGMA user_version = 8;
COMMIT;";

// Events kept without their version could not be saved over; they are fetched again.
const EVENT_VERSIONS: &str = "BEGIN;
ALTER TABLE calendar ADD COLUMN writable INTEGER NOT NULL DEFAULT 1;
ALTER TABLE event ADD COLUMN version TEXT NOT NULL DEFAULT '';
DELETE FROM event;
DELETE FROM sync_state WHERE scope LIKE 'events:%';
PRAGMA user_version = 9;
COMMIT;";

// `repeats` turns from yes or no into a rule's place in REPEATS; events are fetched again.
const EVENT_RULES: &str = "BEGIN;
DELETE FROM event;
DELETE FROM sync_state WHERE scope LIKE 'events:%';
PRAGMA user_version = 10;
COMMIT;";

// Events are fetched again to bring their reminders.
const EVENT_REMINDERS: &str = "BEGIN;
ALTER TABLE event ADD COLUMN reminder INTEGER;
DELETE FROM event;
DELETE FROM sync_state WHERE scope LIKE 'events:%';
PRAGMA user_version = 11;
COMMIT;";

// Kept for offline use; the next fetch of a list fills these in.
const LIST_DETAILS: &str = "BEGIN;
ALTER TABLE message ADD COLUMN attachments INTEGER NOT NULL DEFAULT 0;
ALTER TABLE message ADD COLUMN recipients TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 13;
COMMIT;";

// Bodies are fetched again to bring their invitations.
const INVITATIONS: &str = "BEGIN;
ALTER TABLE message_body ADD COLUMN invitation TEXT;
DELETE FROM attachment;
DELETE FROM message_body;
PRAGMA user_version = 12;
COMMIT;";

const THREADS: &str = "BEGIN;
ALTER TABLE message ADD COLUMN thread TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 14;
COMMIT;";

const CONTACT_VERSIONS: &str = "BEGIN;
ALTER TABLE contact ADD COLUMN version TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 15;
COMMIT;";

const BOOKS: &str = "BEGIN;
ALTER TABLE contact ADD COLUMN book TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 20;
COMMIT;";

// A group's people, a line each: name, tab, address.
const GROUPS: &str = "BEGIN;
ALTER TABLE contact ADD COLUMN members TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 19;
COMMIT;";

// The next fetch of the contacts fills them in.
const PHOTOS: &str = "BEGIN;
ALTER TABLE contact ADD COLUMN photo BLOB NOT NULL DEFAULT x'';
PRAGMA user_version = 18;
COMMIT;";

// Tab-separated; the next fetch of a list fills them in.
const CATEGORIES: &str = "BEGIN;
ALTER TABLE message ADD COLUMN categories TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 17;
COMMIT;";

const SENDER_ADDRESSES: &str = "BEGIN;
ALTER TABLE message ADD COLUMN from_address TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 16;
COMMIT;";

// How often a series repeats and its last day; events are fetched again to bring them.
const EVENT_RULE_ENDS: &str = "BEGIN;
ALTER TABLE event ADD COLUMN every INTEGER NOT NULL DEFAULT 1;
ALTER TABLE event ADD COLUMN until TEXT;
DELETE FROM event;
DELETE FROM sync_state WHERE scope LIKE 'events:%';
PRAGMA user_version = 21;
COMMIT;";

const TASKS: &str = "BEGIN;
CREATE TABLE task_list (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL
);
CREATE TABLE task (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    list TEXT NOT NULL,
    title TEXT NOT NULL,
    notes TEXT NOT NULL,
    due TEXT,
    done INTEGER NOT NULL,
    version TEXT NOT NULL
);
PRAGMA user_version = 22;
COMMIT;";

// The next fetch of the contacts fills them in.
const BIRTHDAYS: &str = "BEGIN;
ALTER TABLE contact ADD COLUMN birthday TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 23;
COMMIT;";

const NOTES: &str = "BEGIN;
CREATE TABLE note (
    account_id INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    text TEXT NOT NULL,
    modified INTEGER NOT NULL,
    version TEXT NOT NULL
);
PRAGMA user_version = 24;
COMMIT;";

// Mails kept without the pictures inside them are fetched again.
const INLINE_PICTURES: &str = "BEGIN;
DELETE FROM attachment WHERE EXISTS (SELECT 1 FROM message_body AS body WHERE body.account_id = attachment.account_id
    AND body.folder = attachment.folder AND body.id = attachment.message_id AND body.html LIKE '%cid:%');
DELETE FROM message_body WHERE html LIKE '%cid:%';
PRAGMA user_version = 25;
COMMIT;";

// Outlook's mails (their ids are long) are fetched again for the addresses as written.
const WRITTEN: &str = "BEGIN;
DELETE FROM attachment WHERE length(message_id) > 60;
DELETE FROM message_body WHERE length(id) > 60;
PRAGMA user_version = 26;
COMMIT;";

const REPEATS: [Repeat; 7] =
    [Repeat::Never, Repeat::Daily, Repeat::Weekdays, Repeat::Weekly, Repeat::Monthly, Repeat::Yearly, Repeat::Other];

const REPLIES: [(Reply, &str); 4] = [
    (Reply::Waiting, "waiting"),
    (Reply::Accepted, "accepted"),
    (Reply::Tentative, "tentative"),
    (Reply::Declined, "declined"),
];

// One tab-separated line per entry: kind, then a name and an address or one value.
fn clean(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

fn mailbox_line(kind: &str, mailbox: &Mailbox) -> String {
    format!("{kind}\t{}\t{}", clean(&mailbox.name), clean(&mailbox.address))
}

fn entries(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    text.lines().map(|line| {
        let mut fields = line.split('\t');
        let mut field = || fields.next().unwrap_or_default();
        (field(), field(), field())
    })
}

fn encode_people(event: &CalendarEvent) -> String {
    let organizer = event.organizer.iter().map(|mailbox| mailbox_line("organizer", mailbox));
    let reply = |reply| REPLIES.iter().find(|(known, _)| *known == reply).map_or("waiting", |(_, name)| name);
    let attendees = event.attendees.iter().map(|attendee| mailbox_line(reply(attendee.reply), &attendee.mailbox));
    organizer.chain(attendees).collect::<Vec<_>>().join("\n")
}

fn decode_people(text: &str, event: &mut CalendarEvent) {
    for (kind, name, address) in entries(text) {
        let mailbox = Mailbox { name: name.into(), address: address.into() };
        match REPLIES.iter().find(|(_, name)| *name == kind) {
            Some(&(reply, _)) => event.attendees.push(Attendee { mailbox, reply }),
            None if kind == "organizer" => event.organizer = Some(mailbox),
            None => {}
        }
    }
}

// A change the server has yet to hear of, oldest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub number: i64,
    pub kind: String,
    pub folder: String,
    pub ids: Vec<String>,
    pub value: String,
}

fn encode(headers: &Headers) -> String {
    let lists = [
        ("from", &headers.from),
        ("reply-to", &headers.reply_to),
        ("to", &headers.to),
        ("cc", &headers.cc),
        ("written-to", &headers.written_to),
        ("written-cc", &headers.written_cc),
    ];
    let mut lines: Vec<String> =
        lists.iter().flat_map(|(kind, list)| list.iter().map(move |mailbox| mailbox_line(kind, mailbox))).collect();
    lines.push(format!("id\t{}", clean(&headers.message_id)));
    lines.extend(headers.references.iter().map(|id| format!("ref\t{}", clean(id))));
    if !headers.receipt_to.is_empty() {
        lines.push(format!("receipt\t{}", clean(&headers.receipt_to)));
    }
    if !headers.unsubscribe.is_empty() {
        lines.push(format!("unsub\t{}\t{}", clean(&headers.unsubscribe), if headers.one_click { "1" } else { "" }));
    }
    lines.join("\n")
}

fn decode(text: &str) -> Headers {
    let mut headers = Headers::default();
    for (kind, first, second) in entries(text) {
        let mailbox = || Mailbox { name: first.into(), address: second.into() };
        match kind {
            "from" => headers.from.push(mailbox()),
            "reply-to" => headers.reply_to.push(mailbox()),
            "to" => headers.to.push(mailbox()),
            "cc" => headers.cc.push(mailbox()),
            "written-to" => headers.written_to.push(mailbox()),
            "written-cc" => headers.written_cc.push(mailbox()),
            "id" => headers.message_id = first.into(),
            "ref" => headers.references.push(first.into()),
            "unsub" => (headers.unsubscribe, headers.one_click) = (first.into(), second == "1"),
            "receipt" => headers.receipt_to = first.into(),
            _ => {}
        }
    }
    headers
}

const ROLES: [(FolderRole, &str); 9] = [
    (FolderRole::Inbox, "inbox"),
    (FolderRole::Drafts, "drafts"),
    (FolderRole::Sent, "sent"),
    (FolderRole::Archive, "archive"),
    (FolderRole::Junk, "junk"),
    (FolderRole::Trash, "trash"),
    (FolderRole::All, "all"),
    (FolderRole::Flagged, "flagged"),
    (FolderRole::Important, "important"),
];

fn role_text(role: Option<FolderRole>) -> Option<&'static str> {
    ROLES.iter().find(|(known, _)| Some(*known) == role).map(|(_, text)| *text)
}

fn role_from(text: Option<String>) -> Option<FolderRole> {
    ROLES.iter().find(|(_, known)| Some(*known) == text.as_deref()).map(|(role, _)| *role)
}

fn lines(text: String) -> Vec<String> {
    text.lines().filter(|line| !line.is_empty()).map(str::to_string).collect()
}

fn account(connection: &Connection, address: &str) -> Result<i64> {
    connection.execute("INSERT OR IGNORE INTO account (address) VALUES (?1)", [address])?;
    connection.query_row("SELECT id FROM account WHERE address = ?1", [address], |row| row.get(0))
}

fn synced(connection: &Connection, account: i64, scope: &str) -> Result<bool> {
    let query = "SELECT 1 FROM sync_state WHERE account_id = ?1 AND scope = ?2";
    Ok(connection.query_row(query, params![account, scope], |_| Ok(())).optional()?.is_some())
}

const MESSAGE_COLUMNS: &str = "message.id, sender, subject, date, preview, unread, flagged, attachments, recipients, thread, from_address, categories";

fn summary(row: &rusqlite::Row) -> Result<MessageSummary> {
    Ok(MessageSummary {
        id: row.get(0)?,
        from: row.get(1)?,
        subject: row.get(2)?,
        date: row.get(3)?,
        preview: row.get(4)?,
        unread: row.get(5)?,
        flagged: row.get(6)?,
        attachments: row.get(7)?,
        to: row.get::<_, String>(8)?.split_whitespace().map(str::to_string).collect(),
        thread: row.get(9)?,
        from_address: row.get(10)?,
        categories: row.get::<_, String>(11)?.split('\t').filter(|name| !name.is_empty()).map(str::to_string).collect(),
    })
}

fn mark(connection: &Connection, account: i64, scope: &str) -> Result<()> {
    let query = "INSERT OR REPLACE INTO sync_state (account_id, scope, synced_at) VALUES (?1, ?2, unixepoch())";
    connection.execute(query, params![account, scope]).map(drop)
}

fn flatten<'a>(folders: &'a [Folder], parent: Option<&'a str>, rows: &mut Vec<(Option<&'a str>, &'a Folder)>) {
    for folder in folders {
        rows.push((parent, folder));
        flatten(&folder.children, Some(&folder.id), rows);
    }
}

fn attach(parent: Option<&str>, rows: &[(Option<String>, Folder)]) -> Vec<Folder> {
    rows.iter()
        .filter(|(owner, _)| owner.as_deref() == parent)
        .map(|(_, folder)| Folder { children: attach(Some(&folder.id), rows), ..folder.clone() })
        .collect()
}

pub struct Store {
    connection: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        Self::with(connection)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(connection: Connection) -> Result<Self> {
        connection.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < 1 {
            connection.execute_batch(&format!("BEGIN; {SCHEMA} PRAGMA user_version = 1; COMMIT;"))?;
        }
        if version < 2 {
            connection.execute_batch(
                "BEGIN; DELETE FROM message_body; ALTER TABLE message_body ADD COLUMN html TEXT;
                 PRAGMA user_version = 2; COMMIT;",
            )?;
        }
        if version < 3 {
            connection.execute_batch(MESSAGE_IDS)?;
        }
        if version < 4 {
            connection.execute_batch(ATTACHMENTS)?;
        }
        if version < 5 {
            connection.execute_batch(HEADERS)?;
        }
        if version < 6 {
            connection.execute_batch(FLAGS)?;
        }
        if version < 7 {
            connection.execute_batch(WAITING)?;
        }
        if version < 8 {
            connection.execute_batch(EVENT_DETAILS)?;
        }
        if version < 9 {
            connection.execute_batch(EVENT_VERSIONS)?;
        }
        if version < 10 {
            connection.execute_batch(EVENT_RULES)?;
        }
        if version < 11 {
            connection.execute_batch(EVENT_REMINDERS)?;
        }
        if version < 12 {
            connection.execute_batch(INVITATIONS)?;
        }
        if version < 13 {
            connection.execute_batch(LIST_DETAILS)?;
        }
        if version < 14 {
            connection.execute_batch(THREADS)?;
        }
        if version < 15 {
            connection.execute_batch(CONTACT_VERSIONS)?;
        }
        if version < 16 {
            connection.execute_batch(SENDER_ADDRESSES)?;
        }
        if version < 17 {
            connection.execute_batch(CATEGORIES)?;
        }
        if version < 18 {
            connection.execute_batch(PHOTOS)?;
        }
        if version < 19 {
            connection.execute_batch(GROUPS)?;
        }
        if version < 20 {
            connection.execute_batch(BOOKS)?;
        }
        if version < 21 {
            connection.execute_batch(EVENT_RULE_ENDS)?;
        }
        if version < 22 {
            connection.execute_batch(TASKS)?;
        }
        if version < 23 {
            connection.execute_batch(BIRTHDAYS)?;
        }
        if version < 24 {
            connection.execute_batch(NOTES)?;
        }
        if version < 25 {
            connection.execute_batch(INLINE_PICTURES)?;
        }
        if version < 26 {
            connection.execute_batch(WRITTEN)?;
        }
        Ok(Self { connection: Mutex::new(connection) })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Everything hangs off the account row.
    pub fn forget(&self, address: &str) -> Result<()> {
        self.lock().execute("DELETE FROM account WHERE address = ?1", [address]).map(drop)
    }

    pub fn backup(&self, to: &Path) -> Result<()> {
        self.lock().execute("VACUUM INTO ?1", [to.to_string_lossy()]).map(drop)
    }

    pub fn folders(&self, address: &str) -> Result<Option<Vec<Folder>>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        if !synced(&connection, account, "folders")? {
            return Ok(None);
        }
        let query = "SELECT id, parent, name, role, unread, total FROM folder WHERE account_id = ?1 ORDER BY position";
        let rows = connection
            .prepare(query)?
            .query_map([account], |row| {
                let folder = Folder {
                    id: row.get(0)?,
                    name: row.get(2)?,
                    role: role_from(row.get(3)?),
                    unread: row.get(4)?,
                    total: row.get(5)?,
                    children: Vec::new(),
                };
                Ok((row.get(1)?, folder))
            })?
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(attach(None, &rows)))
    }

    pub fn set_folders(&self, address: &str, folders: &[Folder]) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM folder WHERE account_id = ?1", [account])?;
        let mut rows = Vec::new();
        flatten(folders, None, &mut rows);
        {
            let mut insert = transaction.prepare(
                "INSERT INTO folder (account_id, id, parent, position, name, role, unread, total)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for (position, (parent, folder)) in (0_i64..).zip(&rows) {
                let role = role_text(folder.role);
                insert.execute(params![
                    account,
                    folder.id,
                    parent,
                    position,
                    folder.name,
                    role,
                    folder.unread,
                    folder.total
                ])?;
            }
        }
        mark(&transaction, account, "folders")?;
        transaction.commit()
    }

    pub fn messages(&self, address: &str, folder: &str) -> Result<Option<Vec<MessageSummary>>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        if !synced(&connection, account, &format!("messages:{folder}"))? {
            return Ok(None);
        }
        let query = format!(
            "SELECT {MESSAGE_COLUMNS} FROM message WHERE account_id = ?1 AND folder = ?2 ORDER BY date DESC, rowid"
        );
        let messages =
            connection.prepare(&query)?.query_map(params![account, folder], summary)?.collect::<Result<Vec<_>>>()?;
        Ok(Some(messages))
    }

    // The mail kept here in `folders` that `query` matches, newest first, the opened bodies too.
    // shortcut: scans the folders' kept messages (10,000 take under 0.1 s); an FTS5 index when far more are kept.
    pub fn search(
        &self,
        address: &str,
        folders: &[String],
        query: &sm_core::search::Query,
    ) -> Result<sm_core::wide_search::Found> {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS}, coalesce(message_body.text, '') FROM message
             LEFT JOIN message_body USING (account_id, folder, id)
             WHERE account_id = ?1 AND folder = ?2"
        );
        let mut found = Vec::new();
        for folder in folders {
            // Locked by folder: the window reads the store too.
            let connection = self.lock();
            let account = account(&connection, address)?;
            let mut statement = connection.prepare_cached(&sql)?;
            let mut rows = statement.query(params![account, folder])?;
            let mut list = Vec::new();
            while let Some(row) = rows.next()? {
                let message = summary(row)?;
                if query.matches_in(&message, row.get_ref(12)?.as_str()?) {
                    list.push(message);
                }
            }
            if !list.is_empty() {
                list.sort_by_key(|message| std::cmp::Reverse(message.date));
                found.push((folder.clone(), list));
            }
        }
        Ok(found)
    }

    pub fn set_messages(&self, address: &str, folder: &str, messages: &[MessageSummary]) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        {
            // A server can hand out a removed message's id again (a folder deleted and made anew).
            let reused =
                "EXISTS (SELECT 1 FROM message WHERE account_id = ?1 AND folder = ?2 AND id = ?3 AND date != ?4)";
            let mut body = transaction.prepare(&format!(
                "DELETE FROM message_body WHERE account_id = ?1 AND folder = ?2 AND id = ?3 AND {reused}"
            ))?;
            let mut attachment = transaction.prepare(&format!(
                "DELETE FROM attachment WHERE account_id = ?1 AND folder = ?2 AND message_id = ?3 AND {reused}"
            ))?;
            for message in messages {
                body.execute(params![account, folder, message.id, message.date])?;
                attachment.execute(params![account, folder, message.id, message.date])?;
            }
        }
        transaction.execute("DELETE FROM message WHERE account_id = ?1 AND folder = ?2", params![account, folder])?;
        {
            let mut insert = transaction.prepare(
                "INSERT OR REPLACE INTO message (account_id, folder, id, sender, subject, date, preview, unread, flagged, attachments, recipients, thread, from_address, categories)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?;
            for message in messages {
                insert.execute(params![
                    account,
                    folder,
                    message.id,
                    message.from,
                    message.subject,
                    message.date,
                    message.preview,
                    message.unread,
                    message.flagged,
                    message.attachments,
                    message.to.join(" "),
                    message.thread,
                    message.from_address,
                    message.categories.join("\t")
                ])?;
            }
        }
        transaction.execute(
            "DELETE FROM message_body WHERE account_id = ?1 AND folder = ?2
             AND id NOT IN (SELECT id FROM message WHERE account_id = ?1 AND folder = ?2)",
            params![account, folder],
        )?;
        transaction.execute(
            "DELETE FROM attachment WHERE account_id = ?1 AND folder = ?2
             AND message_id NOT IN (SELECT id FROM message WHERE account_id = ?1 AND folder = ?2)",
            params![account, folder],
        )?;
        mark(&transaction, account, &format!("messages:{folder}"))?;
        transaction.commit()
    }

    pub fn set_read(&self, address: &str, folder: &str, id: &str, read: bool) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        let query = "UPDATE message SET unread = ?4 WHERE account_id = ?1 AND folder = ?2 AND id = ?3 AND unread != ?4";
        if transaction.execute(query, params![account, folder, id, !read])? > 0 {
            let change = if read { -1 } else { 1 };
            let query = "UPDATE folder SET unread = MAX(unread + ?3, 0) WHERE account_id = ?1 AND id = ?2";
            transaction.execute(query, params![account, folder, change])?;
        }
        transaction.commit()
    }

    pub fn set_flagged(&self, address: &str, folder: &str, ids: &[String], flagged: bool) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        for id in ids {
            let query = "UPDATE message SET flagged = ?4 WHERE account_id = ?1 AND folder = ?2 AND id = ?3";
            transaction.execute(query, params![account, folder, id, flagged])?;
        }
        transaction.commit()
    }

    pub fn wait(&self, address: &str, kind: &str, folder: &str, ids: &[String], value: &str) -> Result<()> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        let query = "INSERT INTO waiting (account_id, kind, folder, ids, value) VALUES (?1, ?2, ?3, ?4, ?5)";
        connection.execute(query, params![account, kind, folder, ids.join("\n"), value]).map(drop)
    }

    pub fn waiting(&self, address: &str) -> Result<Vec<Waiting>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        let query = "SELECT number, kind, folder, ids, value FROM waiting WHERE account_id = ?1 ORDER BY number";
        let mut query = connection.prepare(query)?;
        let rows = query.query_map([account], |row| {
            let ids: String = row.get(3)?;
            Ok(Waiting {
                number: row.get(0)?,
                kind: row.get(1)?,
                folder: row.get(2)?,
                ids: ids.split('\n').map(str::to_string).collect(),
                value: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn sent(&self, number: i64) -> Result<()> {
        self.lock().execute("DELETE FROM waiting WHERE number = ?1", [number]).map(drop)
    }

    // Moved or deleted, so a stored list shown before the server's has them gone too.
    pub fn forget_messages(&self, address: &str, folder: &str, ids: &[String]) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        for id in ids {
            for table in ["message", "message_body"] {
                let query = format!("DELETE FROM {table} WHERE account_id = ?1 AND folder = ?2 AND id = ?3");
                transaction.execute(&query, params![account, folder, id])?;
            }
            let query = "DELETE FROM attachment WHERE account_id = ?1 AND folder = ?2 AND message_id = ?3";
            transaction.execute(query, params![account, folder, id])?;
        }
        transaction.commit()
    }

    pub fn body(&self, address: &str, folder: &str, id: &str) -> Result<Option<MessageBody>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        let query = "SELECT text, html, headers, invitation FROM message_body WHERE account_id = ?1 AND folder = ?2 AND id = ?3";
        let found = connection
            .query_row(query, params![account, folder, id], |row| {
                let headers: Option<String> = row.get(2)?;
                let body = MessageBody {
                    text: row.get(0)?,
                    html: row.get(1)?,
                    invitation: row.get(3)?,
                    ..MessageBody::default()
                };
                Ok(headers.map(|headers| MessageBody { headers: decode(&headers), ..body }))
            })
            .optional()?;
        let Some(mut body) = found.flatten() else { return Ok(None) };
        let query = "SELECT id, name, mime, size FROM attachment
                     WHERE account_id = ?1 AND folder = ?2 AND message_id = ?3 ORDER BY rowid";
        body.attachments = connection
            .prepare(query)?
            .query_map(params![account, folder, id], |row| {
                Ok(Attachment {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    mime: row.get(2)?,
                    size: row.get::<_, i64>(3)? as u64,
                })
            })?
            .collect::<Result<_>>()?;
        Ok(Some(body))
    }

    // Everyone in the From, To and Cc of the mail read here, most often seen first.
    pub fn people(&self) -> Result<Vec<Mailbox>> {
        let connection = self.lock();
        let mut seen: HashMap<String, (Mailbox, usize)> = HashMap::new();
        let mut query = connection.prepare("SELECT headers FROM message_body WHERE headers IS NOT NULL")?;
        for headers in query.query_map([], |row| row.get::<_, String>(0))? {
            let headers = decode(&headers?);
            for mailbox in headers.from.into_iter().chain(headers.to).chain(headers.cc) {
                let entry = seen.entry(mailbox.address.to_lowercase()).or_insert_with(|| (mailbox.clone(), 0));
                if entry.0.name.is_empty() {
                    entry.0.name = mailbox.name;
                }
                entry.1 += 1;
            }
        }
        let mut people: Vec<(Mailbox, usize)> = seen.into_values().collect();
        people.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.address.cmp(&b.0.address)));
        Ok(people.into_iter().map(|(mailbox, _)| mailbox).collect())
    }

    pub fn set_body(&self, address: &str, folder: &str, id: &str, body: &MessageBody) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        let query = "INSERT OR REPLACE INTO message_body (account_id, folder, id, text, html, headers, invitation)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let headers = encode(&body.headers);
        transaction.execute(query, params![account, folder, id, body.text, body.html, headers, body.invitation])?;
        let query = "DELETE FROM attachment WHERE account_id = ?1 AND folder = ?2 AND message_id = ?3";
        transaction.execute(query, params![account, folder, id])?;
        {
            let mut insert = transaction.prepare(
                "INSERT OR REPLACE INTO attachment (account_id, folder, message_id, id, name, mime, size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for attachment in &body.attachments {
                let row = (&attachment.id, &attachment.name, &attachment.mime, attachment.size as i64);
                insert.execute(params![account, folder, id, row.0, row.1, row.2, row.3])?;
            }
        }
        transaction.commit()
    }

    pub fn calendar(&self, address: &str, start: i64, end: i64) -> Result<Option<(Vec<Calendar>, Vec<CalendarEvent>)>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        if !synced(&connection, account, &format!("events:{start}:{end}"))? {
            return Ok(None);
        }
        let calendars = connection
            .prepare("SELECT id, name, color, writable FROM calendar WHERE account_id = ?1 ORDER BY position")?
            .query_map([account], |row| {
                Ok(Calendar { id: row.get(0)?, name: row.get(1)?, color: row.get(2)?, writable: row.get(3)? })
            })?
            .collect::<Result<Vec<_>>>()?;
        let query =
            "SELECT id, calendar, title, location, starts_at, ends_at, all_day, repeats, notes, people, join_link, version, reminder,
                    every, until
                     FROM event
                     WHERE account_id = ?1 AND starts_at < ?3 AND max(ends_at, starts_at + 1) > ?2 ORDER BY starts_at";
        let events = connection
            .prepare(query)?
            .query_map(params![account, start, end], |row| {
                let mut event = CalendarEvent {
                    id: row.get(0)?,
                    calendar: row.get(1)?,
                    title: row.get(2)?,
                    location: row.get(3)?,
                    start: row.get(4)?,
                    end: row.get(5)?,
                    all_day: row.get(6)?,
                    repeat: REPEATS.get(row.get::<_, i64>(7)? as usize).copied().unwrap_or(Repeat::Other),
                    notes: row.get(8)?,
                    join: row.get(10)?,
                    version: row.get(11)?,
                    reminder: row.get(12)?,
                    every: row.get(13)?,
                    until: row.get::<_, Option<String>>(14)?.and_then(|day| day.parse().ok()),
                    ..CalendarEvent::default()
                };
                decode_people(&row.get::<_, String>(9)?, &mut event);
                Ok(event)
            })?
            .collect::<Result<Vec<_>>>()?;
        Ok(Some((calendars, events)))
    }

    pub fn set_calendar(
        &self,
        address: &str,
        start: i64,
        end: i64,
        calendars: &[Calendar],
        events: &[CalendarEvent],
    ) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM calendar WHERE account_id = ?1", [account])?;
        for (position, calendar) in (0_i64..).zip(calendars) {
            transaction.execute(
                "INSERT INTO calendar (account_id, id, position, name, color, writable) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![account, calendar.id, position, calendar.name, calendar.color, calendar.writable],
            )?;
        }
        transaction.execute(
            "DELETE FROM event WHERE account_id = ?1
             AND (calendar NOT IN (SELECT id FROM calendar WHERE account_id = ?1)
                  OR (starts_at < ?3 AND max(ends_at, starts_at + 1) > ?2))",
            params![account, start, end],
        )?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO event (account_id, id, calendar, title, location, starts_at, ends_at, all_day, repeats,
                                    notes, people, join_link, version, reminder, every, until)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )?;
            for event in events {
                insert.execute(params![
                    account,
                    event.id,
                    event.calendar,
                    event.title,
                    event.location,
                    event.start,
                    event.end,
                    event.all_day,
                    REPEATS.iter().position(|repeat| *repeat == event.repeat).map(|at| at as i64),
                    event.notes,
                    encode_people(event),
                    event.join,
                    event.version,
                    event.reminder,
                    event.every,
                    event.until.map(|day| day.to_string())
                ])?;
            }
        }
        mark(&transaction, account, &format!("events:{start}:{end}"))?;
        transaction.commit()
    }

    pub fn tasks(&self, address: &str) -> Result<Option<sm_core::Tasks>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        if !synced(&connection, account, "tasks")? {
            return Ok(None);
        }
        let lists = connection
            .prepare("SELECT id, name FROM task_list WHERE account_id = ?1 ORDER BY position")?
            .query_map([account], |row| Ok(sm_core::TaskList { id: row.get(0)?, name: row.get(1)? }))?
            .collect::<Result<Vec<_>>>()?;
        let query =
            "SELECT id, list, title, notes, due, done, version FROM task WHERE account_id = ?1 ORDER BY position";
        let tasks = connection
            .prepare(query)?
            .query_map([account], |row| {
                Ok(sm_core::Task {
                    id: row.get(0)?,
                    list: row.get(1)?,
                    title: row.get(2)?,
                    notes: row.get(3)?,
                    due: row.get(4)?,
                    done: row.get(5)?,
                    version: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>>>()?;
        Ok(Some((lists, tasks)))
    }

    pub fn set_tasks(&self, address: &str, (lists, tasks): &sm_core::Tasks) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM task_list WHERE account_id = ?1", [account])?;
        transaction.execute("DELETE FROM task WHERE account_id = ?1", [account])?;
        for (position, list) in (0_i64..).zip(lists) {
            transaction.execute(
                "INSERT INTO task_list (account_id, id, position, name) VALUES (?1, ?2, ?3, ?4)",
                params![account, list.id, position, list.name],
            )?;
        }
        {
            let mut insert = transaction.prepare(
                "INSERT INTO task (account_id, id, position, list, title, notes, due, done, version)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for (position, task) in (0_i64..).zip(tasks) {
                insert.execute(params![
                    account,
                    task.id,
                    position,
                    task.list,
                    task.title,
                    task.notes,
                    task.due,
                    task.done,
                    task.version
                ])?;
            }
        }
        mark(&transaction, account, "tasks")?;
        transaction.commit()
    }

    pub fn notes(&self, address: &str) -> Result<Option<Vec<Note>>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        if !synced(&connection, account, "notes")? {
            return Ok(None);
        }
        let notes = connection
            .prepare("SELECT id, text, modified, version FROM note WHERE account_id = ?1 ORDER BY position")?
            .query_map([account], |row| {
                Ok(Note { id: row.get(0)?, text: row.get(1)?, modified: row.get(2)?, version: row.get(3)? })
            })?
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(notes))
    }

    pub fn set_notes(&self, address: &str, notes: &[Note]) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM note WHERE account_id = ?1", [account])?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO note (account_id, id, position, text, modified, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (position, note) in (0_i64..).zip(notes) {
                insert.execute(params![account, note.id, position, note.text, note.modified, note.version])?;
            }
        }
        mark(&transaction, account, "notes")?;
        transaction.commit()
    }

    pub fn contacts(&self, address: &str) -> Result<Option<Vec<Contact>>> {
        let connection = self.lock();
        let account = account(&connection, address)?;
        if !synced(&connection, account, "contacts")? {
            return Ok(None);
        }
        let query = "SELECT id, name, organization, emails, phones, version, photo, members, book, birthday FROM contact WHERE account_id = ?1 ORDER BY position";
        let contacts = connection
            .prepare(query)?
            .query_map([account], |row| {
                Ok(Contact {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    organization: row.get(2)?,
                    emails: lines(row.get(3)?),
                    phones: lines(row.get(4)?),
                    version: row.get(5)?,
                    photo: row.get(6)?,
                    members: lines(row.get(7)?)
                        .iter()
                        .filter_map(|line| line.split_once('\t'))
                        .map(|(name, address)| Mailbox { name: name.into(), address: address.into() })
                        .collect(),
                    book: row.get(8)?,
                    birthday: row.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(contacts))
    }

    pub fn set_contacts(&self, address: &str, contacts: &[Contact]) -> Result<()> {
        let mut connection = self.lock();
        let account = account(&connection, address)?;
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM contact WHERE account_id = ?1", [account])?;
        {
            let mut insert = transaction.prepare(
                "INSERT OR REPLACE INTO contact (account_id, id, position, name, organization, emails, phones, version, photo, members, book, birthday)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            for (position, contact) in (0_i64..).zip(contacts) {
                insert.execute(params![
                    account,
                    contact.id,
                    position,
                    contact.name,
                    contact.organization,
                    contact.emails.join("\n"),
                    contact.phones.join("\n"),
                    contact.version,
                    contact.photo,
                    contact
                        .members
                        .iter()
                        .map(|member| format!("{}\t{}", member.name, member.address))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    contact.book,
                    contact.birthday
                ])?;
            }
        }
        mark(&transaction, account, "contacts")?;
        transaction.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, role: Option<FolderRole>, children: Vec<Folder>) -> Folder {
        Folder { id: id.into(), name: id.to_uppercase(), role, unread: 3, total: 7, children }
    }

    fn message(id: &str, date: i64) -> MessageSummary {
        MessageSummary {
            id: id.into(),
            from: "Ada".into(),
            subject: format!("#{id}"),
            date,
            preview: String::new(),
            unread: true,
            flagged: false,
            attachments: id == "2",
            to: vec!["me@x".into(), "bob@x".into()],
            thread: format!("<{id}@x>"),
            from_address: "ada@x".into(),
            categories: if id == "2" { vec!["Work".into(), "To Do".into()] } else { Vec::new() },
        }
    }

    fn event(title: &str, start: i64, end: i64) -> CalendarEvent {
        CalendarEvent { calendar: "home".into(), title: title.into(), start, end, ..CalendarEvent::default() }
    }

    #[test]
    fn keeps_cached_messages_through_upgrades() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(&format!(
                "{SCHEMA} ALTER TABLE message_body ADD COLUMN html TEXT; PRAGMA user_version = 2;
                 INSERT INTO account (id, address) VALUES (1, 'a@x');
                 INSERT INTO message VALUES (1, 'INBOX', 42, 'Ada', 'Hi', 100, '', 1);
                 INSERT INTO message_body VALUES (1, 'INBOX', 42, 'text', NULL);
                 INSERT INTO sync_state VALUES (1, 'messages:INBOX', 0);"
            ))
            .unwrap();
        let store = Store::with(connection).unwrap();
        assert_eq!(store.messages("a@x", "INBOX").unwrap().unwrap()[0].id, "42");
        assert_eq!(store.body("a@x", "INBOX", "42").unwrap(), None, "fetched again to list its attachments");
    }

    #[test]
    fn fetches_mails_without_their_pictures_again() {
        let store = Store::in_memory().unwrap();
        store.set_messages("a@x", "INBOX", &[message("1", 100), message("2", 200)]).unwrap();
        let file = Attachment { id: "0".into(), name: "a.png".into(), mime: "image/png".into(), size: 1 };
        let body = |html: &str| MessageBody {
            html: Some(html.into()),
            attachments: vec![file.clone()],
            ..MessageBody::plain("text")
        };
        store.set_body("a@x", "INBOX", "1", &body("<img src='cid:a'>")).unwrap();
        store.set_body("a@x", "INBOX", "2", &body("<p>hi</p>")).unwrap();
        let connection = store.connection.into_inner().unwrap();
        connection.pragma_update(None, "user_version", 24).unwrap();
        let store = Store::with(connection).unwrap();
        assert_eq!(store.body("a@x", "INBOX", "1").unwrap(), None);
        assert_eq!(store.body("a@x", "INBOX", "2").unwrap(), Some(body("<p>hi</p>")));
        let left: i64 = store.lock().query_row("SELECT COUNT(*) FROM attachment", [], |row| row.get(0)).unwrap();
        assert_eq!(left, 1);
    }

    #[test]
    fn keeps_folders_messages_and_bodies_per_account() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.folders("a@x").unwrap(), None);
        let tree = vec![
            folder("INBOX", Some(FolderRole::Inbox), vec![folder("INBOX/Projects", None, vec![])]),
            folder("Remoxio", None, vec![folder("Remoxio/Info", None, vec![]), folder("Remoxio/Store", None, vec![])]),
        ];
        store.set_folders("a@x", &tree).unwrap();
        assert_eq!(store.folders("a@x").unwrap(), Some(tree));
        assert_eq!(store.folders("b@x").unwrap(), None);

        assert_eq!(store.messages("a@x", "INBOX").unwrap(), None);
        store.set_messages("a@x", "INBOX", &[message("1", 100), message("2", 300), message("3", 200)]).unwrap();
        store.set_body("a@x", "INBOX", "1", &MessageBody::plain("first")).unwrap();
        let pdf = Attachment { id: "2".into(), name: "Plan.pdf".into(), mime: "application/pdf".into(), size: 4000 };
        let eml = Attachment { id: "3".into(), name: "a.eml".into(), mime: "message/rfc822".into(), size: 9 };
        let headers = Headers {
            from: vec![Mailbox { name: "Ada Weber".into(), address: "ada@example.com".into() }],
            cc: vec![Mailbox { name: String::new(), address: "bob@example.com".into() }],
            message_id: "m2@example.com".into(),
            references: vec!["m0@example.com".into(), "m1@example.com".into()],
            unsubscribe: "<mailto:off@example.com>, <https://example.com/off?u=1>".into(),
            one_click: true,
            ..Headers::default()
        };
        let html = MessageBody {
            text: "second".into(),
            html: Some("<p>second</p>".into()),
            attachments: vec![pdf, eml],
            headers,
            invitation: Some("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n".into()),
        };
        store.set_body("a@x", "INBOX", "2", &MessageBody::plain("stale")).unwrap();
        store.set_body("a@x", "INBOX", "2", &html).unwrap();
        let addresses: Vec<String> = store.people().unwrap().into_iter().map(|mailbox| mailbox.address).collect();
        assert_eq!(addresses, ["ada@example.com", "bob@example.com"]);
        let ids = |store: &Store| -> Vec<String> {
            store.messages("a@x", "INBOX").unwrap().unwrap().into_iter().map(|message| message.id).collect()
        };
        assert_eq!(ids(&store), ["2", "3", "1"]);
        store.set_messages("a@x", "INBOX", &[message("2", 300), message("4", 400)]).unwrap();
        assert_eq!(ids(&store), ["4", "2"]);
        store.set_flagged("a@x", "INBOX", &["4".into()], true).unwrap();
        let flagged = store.messages("a@x", "INBOX").unwrap().unwrap().iter().map(|m| m.flagged).collect::<Vec<_>>();
        assert_eq!(flagged, [true, false]);
        assert_eq!(store.body("a@x", "INBOX", "1").unwrap(), None);
        assert_eq!(store.body("a@x", "INBOX", "2").unwrap(), Some(html.clone()));
        store
            .set_body("a@x", "INBOX", "2", &MessageBody { attachments: html.attachments[1..].to_vec(), ..html.clone() })
            .unwrap();
        assert_eq!(store.body("a@x", "INBOX", "2").unwrap().unwrap().attachments, &html.attachments[1..]);
        store.set_messages("a@x", "INBOX", &[message("2", 999), message("4", 400)]).unwrap();
        assert_eq!(store.body("a@x", "INBOX", "2").unwrap(), None, "an id handed out again is another message");
        store.set_messages("a@x", "INBOX", &[message("4", 400)]).unwrap();
        let count = |table: &str| -> i64 {
            store.lock().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0)).unwrap()
        };
        assert_eq!((count("message_body"), count("attachment")), (0, 0));
        store.set_messages("a@x", "INBOX", &[message("2", 300), message("4", 400)]).unwrap();
        store.set_body("a@x", "INBOX", "2", &html).unwrap();
        store.forget_messages("a@x", "INBOX", &["2".into()]).unwrap();
        assert_eq!(ids(&store), ["4"]);
        assert_eq!((count("message_body"), count("attachment")), (0, 0));
        store.set_messages("a@x", "INBOX", &[message("2", 300), message("4", 400)]).unwrap();
        assert_eq!(store.messages("a@x", "Sent").unwrap(), None);

        let unread = |store: &Store| {
            let messages = store.messages("a@x", "INBOX").unwrap().unwrap();
            let inbox = store.folders("a@x").unwrap().unwrap()[0].unread;
            (messages.iter().map(|message| message.unread).collect::<Vec<_>>(), inbox)
        };
        store.set_read("a@x", "INBOX", "2", true).unwrap();
        store.set_read("a@x", "INBOX", "2", true).unwrap();
        assert_eq!(unread(&store), (vec![true, false], 2));
        store.set_read("a@x", "INBOX", "2", false).unwrap();
        assert_eq!(unread(&store), (vec![true, true], 3));
    }

    #[test]
    fn forgets_an_account_with_all_it_kept() {
        let store = Store::in_memory().unwrap();
        let tree = vec![folder("INBOX", Some(FolderRole::Inbox), vec![])];
        store.set_folders("gone@x", &tree).unwrap();
        store.set_folders("kept@x", &tree).unwrap();
        store.forget("gone@x").unwrap();
        assert_eq!(store.folders("gone@x").unwrap(), None);
        assert_eq!(store.folders("kept@x").unwrap(), Some(tree));
    }

    #[test]
    fn keeps_changes_for_the_server_in_order_per_account() {
        let store = Store::in_memory().unwrap();
        let ids = ["7".to_string(), "9".to_string()];
        store.wait("a@x", "move", "INBOX", &ids, "Archive").unwrap();
        store.wait("b@x", "flag", "INBOX", &ids[..1], "1").unwrap();
        store.wait("a@x", "read", "Archive", &ids[1..], "0").unwrap();
        let waiting = store.waiting("a@x").unwrap();
        let kinds: Vec<(&str, &[String], &str)> =
            waiting.iter().map(|change| (change.kind.as_str(), &change.ids[..], change.value.as_str())).collect();
        assert_eq!(kinds, [("move", &ids[..], "Archive"), ("read", &ids[1..], "0")]);
        store.sent(waiting[0].number).unwrap();
        assert_eq!(store.waiting("a@x").unwrap(), waiting[1..]);
        store.forget("b@x").unwrap();
        assert_eq!(store.waiting("b@x").unwrap(), []);
    }

    #[test]
    fn searches_the_mail_kept_here() {
        let store = Store::in_memory().unwrap();
        let mail = |id: &str, subject: &str| MessageSummary {
            id: id.into(),
            subject: subject.into(),
            from: "Ada".into(),
            ..MessageSummary::default()
        };
        store.set_messages("a@x", "INBOX", &[mail("1", "Invoice"), mail("2", "Lunch")]).unwrap();
        store.set_messages("a@x", "Archive", &[mail("3", "Old invoice")]).unwrap();
        let body = MessageBody { text: "the PO number is 4711".into(), ..MessageBody::default() };
        store.set_body("a@x", "INBOX", "2", &body).unwrap();
        let ids = |folders: &[String], query: &str| -> Vec<String> {
            let found = store.search("a@x", folders, &sm_core::search::parse(query)).unwrap();
            let ids = |(folder, list): (String, Vec<MessageSummary>)| {
                list.into_iter().map(move |message| format!("{folder}/{}", message.id))
            };
            found.into_iter().flat_map(ids).collect()
        };
        let both = ["INBOX".to_string(), "Archive".into()];
        assert_eq!(ids(&both, "invoice"), ["INBOX/1", "Archive/3"]);
        assert_eq!(ids(&["INBOX".into()], "invoice"), ["INBOX/1"]);
        assert_eq!(ids(&both, "4711 from:ada"), ["INBOX/2"]);
        assert!(ids(&both, "from:bob").is_empty());
    }

    #[test]
    fn keeps_tasks_for_offline() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.tasks("a@x").unwrap(), None);
        let lists = vec![sm_core::TaskList { id: "w".into(), name: "Work".into() }];
        let tasks = vec![sm_core::Task {
            id: "t".into(),
            list: "w".into(),
            title: "Invoice".into(),
            notes: "PO number".into(),
            due: Some("2026-12-29".into()),
            done: true,
            version: "\"1\"".into(),
        }];
        store.set_tasks("a@x", &(lists.clone(), tasks.clone())).unwrap();
        assert_eq!(store.tasks("a@x").unwrap(), Some((lists, tasks)));
    }

    #[test]
    fn keeps_notes_for_offline() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.notes("a@x").unwrap(), None);
        let notes =
            vec![Note { id: "n".into(), text: "Shopping\nmilk".into(), modified: 1_798_390_873, version: "k".into() }];
        store.set_notes("a@x", &notes).unwrap();
        assert_eq!(store.notes("a@x").unwrap(), Some(notes));
    }

    #[test]
    fn replaces_events_of_the_synced_week_only() {
        let store = Store::in_memory().unwrap();
        let calendars = [Calendar { id: "home".into(), name: "Home".into(), color: Some(0x34AADC), writable: false }];
        store.set_calendar("a@x", 0, 100, &calendars, &[event("old", 10, 20), event("span", 90, 110)]).unwrap();
        store.set_calendar("a@x", 100, 200, &calendars, &[event("span", 90, 110), event("next", 150, 160)]).unwrap();
        store.set_calendar("a@x", 0, 100, &calendars, &[event("new", 30, 40), event("span", 90, 110)]).unwrap();
        let titles = |start, end| -> Vec<String> {
            let (_, events) = store.calendar("a@x", start, end).unwrap().unwrap();
            events.into_iter().map(|event| event.title).collect()
        };
        assert_eq!(titles(0, 100), ["new", "span"]);
        assert_eq!(titles(100, 200), ["span", "next"]);
        assert_eq!(store.calendar("a@x", 200, 300).unwrap(), None);
        assert_eq!(store.calendar("a@x", 0, 100).unwrap().unwrap().0, calendars);

        let person = |name: &str, address: &str| Mailbox { name: name.into(), address: address.into() };
        let detailed = CalendarEvent {
            id: "https://dav/home/r.ics".into(),
            repeat: Repeat::Weekdays,
            every: 2,
            until: "2027-01-31".parse().ok(),
            notes: "Bring\tthe slides\nand coffee".into(),
            organizer: Some(person("Ada\tW", "ada@x")),
            attendees: vec![
                Attendee { mailbox: person("Bob", "bob@x"), reply: Reply::Tentative },
                Attendee { mailbox: person("", "cy@x"), reply: Reply::Waiting },
            ],
            join: Some("https://meet.google.com/abc".into()),
            version: "\"7\"".into(),
            ..event("review", 300, 310)
        };
        store.set_calendar("a@x", 300, 400, &calendars, std::slice::from_ref(&detailed)).unwrap();
        let (_, kept) = store.calendar("a@x", 300, 400).unwrap().unwrap();
        let organizer = Some(person("Ada W", "ada@x"));
        assert_eq!(kept, [CalendarEvent { organizer, ..detailed }]);

        assert_eq!(store.contacts("a@x").unwrap(), None);
        let nina = Contact {
            id: "n".into(),
            name: "Nina".into(),
            organization: String::new(),
            emails: vec!["n@x".into(), "nina@y".into()],
            phones: Vec::new(),
            version: "\"e1\"".into(),
            photo: vec![0xFF, 0xD8, 0xFF],
            members: vec![Mailbox { name: "Bob".into(), address: "bob@x".into() }],
            book: "Work".into(),
            birthday: "--04-12".into(),
        };
        store.set_contacts("a@x", std::slice::from_ref(&nina)).unwrap();
        assert_eq!(store.contacts("a@x").unwrap(), Some(vec![nina]));
    }
}
