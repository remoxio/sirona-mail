// POP3 (RFC 1939): one Inbox on the server; read and flag marks kept beside the profile.
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sm_core::{
    Error, Folder, FolderChange, FolderRole, MailBackend, MessageBody, MessageSummary, NewAttachment, Outgoing, Result,
    Storage, mime, other,
};
use sm_imap::Stream;
use sm_smtp::SmtpSettings;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

pub const INBOX: &str = "INBOX";
const WAIT: Duration = Duration::from_secs(30);
// POP3 cannot tell of new mail; it is looked for this often.
const POLL: Duration = Duration::from_secs(120);
// Lines of the body TOP brings for a row's preview.
const PREVIEW_LINES: u32 = 30;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Pop3Settings {
    pub host: String,
    pub port: u16,
    #[serde(default = "on")]
    pub tls: bool,
    pub username: String,
}

fn on() -> bool {
    true
}

// What the server cannot keep.
#[derive(Default, Deserialize, Serialize)]
struct Marks {
    read: BTreeSet<String>,
    flagged: BTreeSet<String>,
}

pub struct Pop3Backend {
    settings: Pop3Settings,
    smtp: Option<SmtpSettings>,
    password: Option<String>,
    marks_file: Option<PathBuf>,
    marks: Marks,
    // By UIDL: rows read with TOP, and whole messages once opened.
    heads: HashMap<String, MessageSummary>,
    whole: HashMap<String, Vec<u8>>,
    // What the last look for new mail found.
    known: Option<BTreeSet<String>>,
}

struct Session {
    reader: BufReader<Box<dyn Stream>>,
}

impl Session {
    async fn open(settings: &Pop3Settings, password: &str) -> Result<Self> {
        let host = settings.host.as_str();
        let tcp = tokio::time::timeout(WAIT, TcpStream::connect((host, settings.port)))
            .await
            .map_err(|_| Error::Offline(format!("{host} did not answer")))?
            .map_err(|error| Error::Offline(format!("{host}: {error}")))?;
        let stream: Box<dyn Stream> = match settings.tls {
            true => sm_imap::tls(host, tcp).await?,
            false => Box::new(tcp),
        };
        let mut session = Session { reader: BufReader::new(stream) };
        session.line().await?;
        session.command(&format!("USER {}", settings.username)).await.map_err(signed_out)?;
        session.command(&format!("PASS {password}")).await.map_err(signed_out)?;
        Ok(session)
    }

    async fn line(&mut self) -> Result<String> {
        let mut line = String::new();
        let read = tokio::time::timeout(WAIT, self.reader.read_line(&mut line)).await;
        match read {
            Ok(Ok(0)) | Err(_) => Err(Error::Offline("the POP3 server stopped answering".into())),
            Ok(Err(error)) => Err(Error::Offline(error.to_string())),
            Ok(Ok(_)) => match line.strip_prefix("+OK") {
                Some(rest) => Ok(rest.trim().to_string()),
                None => Err(other(line.trim().trim_start_matches("-ERR").trim().to_string())),
            },
        }
    }

    async fn command(&mut self, command: &str) -> Result<String> {
        let stream = self.reader.get_mut();
        stream
            .write_all(format!("{command}\r\n").as_bytes())
            .await
            .map_err(|error| Error::Offline(error.to_string()))?;
        self.line().await
    }

    // A multi-line answer, dot-unstuffed, without its closing ".".
    async fn lines(&mut self, command: &str) -> Result<Vec<u8>> {
        self.command(command).await?;
        let mut out = Vec::new();
        loop {
            let mut line = Vec::new();
            let read = tokio::time::timeout(WAIT, self.reader.read_until(b'\n', &mut line)).await;
            match read {
                Ok(Ok(0)) | Err(_) => return Err(Error::Offline("the POP3 server stopped answering".into())),
                Ok(Err(error)) => return Err(Error::Offline(error.to_string())),
                Ok(Ok(_)) => {}
            }
            if line == b".\r\n" || line == b".\n" {
                return Ok(out);
            }
            out.extend_from_slice(line.strip_prefix(b".").filter(|_| line.starts_with(b"..")).unwrap_or(&line));
        }
    }

    // Message numbers by UIDL.
    async fn numbers(&mut self) -> Result<Vec<(u32, String)>> {
        let listing = self.lines("UIDL").await?;
        Ok(String::from_utf8_lossy(&listing)
            .lines()
            .filter_map(|line| {
                let (number, uid) = line.trim().split_once(' ')?;
                Some((number.parse().ok()?, uid.to_string()))
            })
            .collect())
    }

    async fn number(&mut self, uid: &str) -> Result<u32> {
        let found = self.numbers().await?.into_iter().find(|(_, known)| known == uid);
        found.map(|(number, _)| number).ok_or_else(|| other("the message is no longer on the server"))
    }

    // QUIT is what makes DELE stick.
    async fn quit(mut self) -> Result<()> {
        self.command("QUIT").await.map(|_| ())
    }
}

fn signed_out(error: Error) -> Error {
    match error {
        Error::Other(reason) => Error::Auth(Some(reason)),
        error => error,
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

impl Pop3Backend {
    // `marks_file` keeps read and flag marks between runs.
    pub fn new(settings: Pop3Settings, smtp: Option<SmtpSettings>, marks_file: Option<PathBuf>) -> Self {
        let marks = marks_file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            settings,
            smtp,
            password: None,
            marks_file,
            marks,
            heads: HashMap::new(),
            whole: HashMap::new(),
            known: None,
        }
    }

    async fn session(&self) -> Result<Session> {
        let password = self.password.as_deref().ok_or(Error::Auth(None))?;
        Session::open(&self.settings, password).await
    }

    async fn save_marks(&self) -> Result<()> {
        let Some(file) = &self.marks_file else { return Ok(()) };
        let bytes = serde_json::to_vec(&self.marks).map_err(other)?;
        tokio::fs::write(file, bytes).await.map_err(|error| other(format!("{}: {error}", file.display())))
    }

    fn marked(&self, mut row: MessageSummary) -> MessageSummary {
        row.unread = !self.marks.read.contains(&row.id);
        row.flagged = self.marks.flagged.contains(&row.id);
        row
    }

    async fn raw(&mut self, uid: &str) -> Result<Vec<u8>> {
        if let Some(raw) = self.whole.get(uid) {
            return Ok(raw.clone());
        }
        let mut session = self.session().await?;
        let number = session.number(uid).await?;
        let raw = session.lines(&format!("RETR {number}")).await?;
        session.quit().await?;
        self.whole.insert(uid.to_string(), raw.clone());
        Ok(raw)
    }

    fn inbox_only(folder: &str) -> Result<()> {
        match folder == INBOX {
            true => Ok(()),
            false => Err(other("a POP3 account has only its Inbox")),
        }
    }
}

impl MailBackend for Pop3Backend {
    fn set_secret(&mut self, secret: String) {
        self.password = Some(secret);
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        let unread = self.heads.keys().filter(|uid| !self.marks.read.contains(*uid)).count() as u32;
        let total = self.heads.len() as u32;
        let inbox = Folder {
            id: INBOX.into(),
            name: "Inbox".into(),
            role: Some(FolderRole::Inbox),
            unread,
            total,
            children: Vec::new(),
        };
        Ok(vec![inbox])
    }

    // shortcut: rows live in memory, so each run reads every new message's top once; fine for the few hundred POP3 keeps.
    async fn messages(&mut self, folder: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        Self::inbox_only(folder)?;
        let mut session = self.session().await?;
        let mut numbers = session.numbers().await?;
        numbers.sort_unstable_by_key(|(number, _)| std::cmp::Reverse(*number));
        numbers.truncate(limit as usize);
        for (number, uid) in &numbers {
            if self.heads.contains_key(uid) {
                continue;
            }
            // TOP is optional in POP3.
            let top = match session.lines(&format!("TOP {number} {PREVIEW_LINES}")).await {
                Ok(top) => top,
                Err(_) => session.lines(&format!("RETR {number}")).await?,
            };
            let row = mime::summary(uid, &top, now()).ok_or_else(|| other("a message could not be read"))?;
            self.heads.insert(uid.clone(), row);
        }
        session.quit().await?;
        self.heads.retain(|uid, _| numbers.iter().any(|(_, kept)| kept == uid));
        let mut rows: Vec<MessageSummary> = self.heads.values().cloned().map(|row| self.marked(row)).collect();
        rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.date));
        Ok(rows)
    }

    async fn body(&mut self, folder: &str, id: &str) -> Result<MessageBody> {
        Self::inbox_only(folder)?;
        mime::read_whole(&self.raw(id).await?)
    }

    async fn set_read(&mut self, _: &str, id: &str, read: bool) -> Result<()> {
        match read {
            true => self.marks.read.insert(id.to_string()),
            false => self.marks.read.remove(id),
        };
        self.save_marks().await
    }

    async fn set_flagged(&mut self, _: &str, ids: &[String], flagged: bool) -> Result<()> {
        for id in ids {
            match flagged {
                true => self.marks.flagged.insert(id.clone()),
                false => self.marks.flagged.remove(id),
            };
        }
        self.save_marks().await
    }

    async fn move_to(&mut self, _: &str, _: &[String], _: &str) -> Result<()> {
        Err(other("a POP3 account has only its Inbox; mail can be deleted, not moved"))
    }

    async fn delete(&mut self, folder: &str, ids: &[String]) -> Result<()> {
        Self::inbox_only(folder)?;
        let mut session = self.session().await?;
        let numbers = session.numbers().await?;
        for (number, uid) in numbers.iter().filter(|(_, uid)| ids.contains(uid)) {
            session.command(&format!("DELE {number}")).await?;
            self.heads.remove(uid);
            self.whole.remove(uid);
        }
        session.quit().await
    }

    async fn attachment(&mut self, folder: &str, id: &str, part: &str) -> Result<Vec<u8>> {
        Self::inbox_only(folder)?;
        let raw = self.raw(id).await?;
        match part == sm_core::SOURCE {
            true => Ok(raw),
            false => mime::attachment(&raw, part).ok_or_else(|| other("the attachment is gone")),
        }
    }

    // shortcut: POP3 keeps no drafts; the composer's autosave is taken and dropped.
    async fn storage(&mut self, _: &[String]) -> Result<Storage> {
        let mut session = self.session().await?;
        // "+OK count bytes"
        let told = session.command("STAT").await?;
        session.quit().await?;
        let size = told.split_whitespace().nth(1).and_then(|size| size.parse().ok()).unwrap_or(0);
        Ok(Storage { used: Some(size), limit: None, folders: vec![(INBOX.into(), size)] })
    }

    async fn save_draft(&mut self, _: &Outgoing, _: &[NewAttachment]) -> Result<String> {
        Ok("unsaved".into())
    }

    async fn delete_draft(&mut self, _: &str) -> Result<()> {
        Ok(())
    }

    async fn change_folder(&mut self, _: &FolderChange) -> Result<()> {
        Err(other("a POP3 account has only its Inbox"))
    }

    // No Sent copy: POP3 has nowhere to keep it.
    async fn send(&mut self, message: &Outgoing, files: &[NewAttachment]) -> Result<Option<String>> {
        let host = &self.settings.host;
        let smtp = self.smtp.clone().ok_or_else(|| other(format!("No SMTP server is set for {host}.")))?;
        let secret = self.password.clone().ok_or(Error::Auth(None))?;
        let username = smtp.username.clone().unwrap_or_else(|| self.settings.username.clone());
        let (mime, _) = sm_smtp::compose(message, files);
        sm_smtp::send(&smtp, &username, &secret, false, message, &mime).await?;
        Ok(None)
    }

    async fn search(&mut self, folder: &str, query: &str, _: u32) -> Result<Vec<MessageSummary>> {
        Self::inbox_only(folder)?;
        let query = sm_core::search::parse(query);
        let rows = self.heads.values().filter(|row| query.matches(row)).cloned().map(|row| self.marked(row));
        let mut rows: Vec<MessageSummary> = rows.collect();
        rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.date));
        Ok(rows)
    }

    async fn changes(&mut self, most: Duration) -> Result<bool> {
        if self.known.is_some() {
            tokio::time::sleep(POLL.min(most)).await;
        }
        let mut session = self.session().await?;
        let now: BTreeSet<String> = session.numbers().await?.into_iter().map(|(_, uid)| uid).collect();
        session.quit().await?;
        let changed = self.known.as_ref().is_some_and(|known| *known != now);
        self.known = Some(now);
        Ok(changed)
    }
}
