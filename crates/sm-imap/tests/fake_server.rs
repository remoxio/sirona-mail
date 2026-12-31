use std::sync::{Arc, Mutex};
use std::time::Duration;

use sm_core::{Attachment, Error, Folder, FolderChange, MailBackend, Mailbox, MessageSummary, Outgoing};
use sm_imap::{ImapBackend, ImapSettings};
use sm_smtp::{Security, SmtpSettings};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const SELECTABLE: usize = 5;
const PDF_HEADER: &str = "Content-Type: application/pdf\r\nContent-Transfer-Encoding: base64\r\n\
    Content-Disposition: attachment; filename*=UTF-8''%C3%A1rlista.pdf\r\n\r\n";

fn literal(text: &str) -> String {
    format!("{{{}}}\r\n{text}", text.len())
}

fn respond(tag: &str, command: &str) -> String {
    let ok = format!("{tag} OK done\r\n");
    // Ada's comes to me, with a file.
    let ada = "Ada Weber <ada@example.com>\r\nTo: Me <ME@example.com>\r\nContent-Type: multipart/mixed; boundary=b1\r\n\
               Message-ID: <m7@example.com>\r\nIn-Reply-To: <m2@example.com>\r\nReferences: <m1@example.com> <m2@example.com>";
    let headers = |from: &str, subject: &str, date: &str| {
        literal(&format!("From: {from}\r\nSubject: {subject}\r\nDate: {date}\r\n\r\n"))
    };
    let alternative = r#"(("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "QUOTED-PRINTABLE" 22 1 NIL NIL NIL NIL)("TEXT" "HTML" ("CHARSET" "utf-8") NIL NIL "7BIT" 40 1 NIL NIL NIL NIL) "ALTERNATIVE" ("BOUNDARY" "b2") NIL NIL NIL)"#;
    let logo = r#"("IMAGE" "PNG" ("NAME" "logo.png") "<logo@x>" NIL "BASE64" 16 NIL ("INLINE" ("FILENAME" "logo.png")) NIL NIL)"#;
    let related = format!(r#"({alternative}{logo} "RELATED" ("BOUNDARY" "b3") NIL NIL NIL)"#);
    let pdf = r#"("APPLICATION" "PDF" ("NAME" "a.pdf") NIL NIL "BASE64" 4000 NIL ("ATTACHMENT" ("FILENAME" "a.pdf")) NIL NIL)"#;
    match command {
        login if login.starts_with("LOGIN \"crowded\"") => {
            format!("{tag} NO [LIMIT] Maximum number of connections from user+IP exceeded\r\n")
        }
        login if login.starts_with("LOGIN") && login.ends_with("\"pass\"") => ok,
        login if login.starts_with("LOGIN") => format!("{tag} NO [AUTHENTICATIONFAILED] wrong\r\n"),
        "LIST \"\" *" => {
            [
                r#"* LIST (\HasNoChildren) "/" "INBOX""#,
                r#"* LIST (\HasNoChildren) "/" "Notes""#,
                r#"* LIST (\HasNoChildren) "/" "Drafts""#,
                r#"* LIST (\HasNoChildren \Sent) "/" "Sent Messages""#,
                r#"* LIST (\Noselect \HasChildren) "/" "Remoxio""#,
                r#"* LIST (\HasNoChildren) "/" "Remoxio/Info""#,
            ]
            .map(|line| format!("{line}\r\n"))
            .concat()
                + &ok
        }
        "LIST \"\" \"Remoxio/*\"" => format!("* LIST (\\HasNoChildren) \"/\" \"Remoxio/Info\"\r\n{ok}"),
        "LIST \"\" \"\"" => format!("* LIST (\\Noselect) \"/\" \"\"\r\n{ok}"),
        change
            if ["CREATE ", "RENAME ", "DELETE ", "SUBSCRIBE ", "UNSUBSCRIBE "]
                .iter()
                .any(|verb| change.starts_with(verb)) =>
        {
            ok
        }
        status if status.starts_with("STATUS") => {
            let mailbox = status.split('"').nth(1).unwrap_or_default();
            let (messages, unseen) = match mailbox {
                "INBOX" => (2, 1),
                "Drafts" => (5, 0),
                "Remoxio/Info" => (4, 1),
                _ => (1, 0),
            };
            format!("* STATUS \"{mailbox}\" (MESSAGES {messages} UNSEEN {unseen})\r\n{ok}")
        }
        "EXAMINE \"INBOX\"" => format!("* 2 EXISTS\r\n* OK [UIDVALIDITY 1] ok\r\n{tag} OK [READ-ONLY] done\r\n"),
        "SELECT \"INBOX\"" => format!("* 2 EXISTS\r\n* OK [UIDVALIDITY 1] ok\r\n{tag} OK [READ-WRITE] done\r\n"),
        "EXAMINE \"Sent Messages\"" => format!("* 1 EXISTS\r\n{tag} OK [READ-ONLY] done\r\n"),
        search if search.starts_with("UID SEARCH HEADER Message-ID \"<") => format!("* SEARCH\r\n{ok}"),
        "UID STORE 7 +FLAGS.SILENT (\\Seen)" | "UID STORE 7 -FLAGS.SILENT (\\Seen)" => ok,
        store if store.starts_with("UID STORE ") && store.contains("(\\Deleted)") => ok,
        "UID STORE 7 +FLAGS.SILENT ($label4)" | "UID STORE 7 -FLAGS.SILENT (Invoices)" => ok,
        // Another app's deleted mail, which must outlive ours.
        search if search.starts_with("UID SEARCH DELETED NOT UID ") => format!("* SEARCH 3\r\n{ok}"),
        change if ["UID COPY ", "UID MOVE ", "UID EXPUNGE ", "EXPUNGE"].iter().any(|verb| change.starts_with(verb)) => {
            ok
        }
        "SELECT \"Drafts\"" | "EXAMINE \"Drafts\"" | "SELECT \"Junk\"" => format!("* 3 EXISTS\r\n{tag} OK done\r\n"),
        // Two came, one went.
        "NOOP" => format!("* 4 EXISTS\r\n* 1 EXPUNGE\r\n{ok}"),
        "CAPABILITY" => format!("* CAPABILITY IMAP4rev1 IDLE\r\n{ok}"),
        "CAPABILITY full" => format!("* CAPABILITY IMAP4rev1 QUOTA\r\n{ok}"),
        "GETQUOTAROOT \"INBOX\"" => {
            format!("* QUOTAROOT \"INBOX\" \"\"\r\n* QUOTA \"\" (STORAGE 512 1024)\r\n{ok}")
        }
        "FETCH 1:* RFC822.SIZE" => format!("* 1 FETCH (RFC822.SIZE 300)\r\n* 2 FETCH (RFC822.SIZE 45)\r\n{ok}"),
        "CAPABILITY mover" => format!("* CAPABILITY IMAP4rev1 IDLE MOVE UIDPLUS\r\n{ok}"),
        "FETCH 2:* (UID FLAGS INTERNALDATE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE CONTENT-TYPE MESSAGE-ID IN-REPLY-TO REFERENCES)])" =>
        {
            format!(
                "* 2 FETCH (UID 7 FLAGS () INTERNALDATE \"01-Dec-2026 10:00:00 +0100\" BODY[HEADER.FIELDS (FROM TO CC SUBJECT DATE CONTENT-TYPE MESSAGE-ID IN-REPLY-TO REFERENCES)] {})\r\n{ok}",
                headers(ada, "=?UTF-8?Q?Caf=C3=A9?=", "Tue, 01 Dec 2026 10:00:00 +0100"),
            )
        }
        "UID SEARCH TEXT \"nothing\"" => format!("* SEARCH\r\n{ok}"),
        "FETCH 1:* (UID FLAGS)" => format!("* 1 FETCH (UID 8 FLAGS (\\Seen))\r\n* 2 FETCH (UID 7 FLAGS ())\r\n{ok}"),
        "FETCH 2:* (UID FLAGS)" => format!("* 2 FETCH (UID 7 FLAGS (\\Seen))\r\n{ok}"),
        "UID SEARCH CHARSET UTF-8 TEXT {5+}\r\nCafé TEXT \"see\"" => format!("* SEARCH 7 8\r\n{ok}"),
        fetch
            if fetch.starts_with("FETCH 1:*")
                || fetch.starts_with("UID FETCH 8,7 (UID FLAGS")
                || fetch.starts_with("UID FETCH 7 (UID FLAGS INTERNALDATE") =>
        {
            format!(
                "* 1 FETCH (UID 8 FLAGS (\\Seen) INTERNALDATE \"30-Nov-2026 09:00:00 +0100\" BODY[HEADER.FIELDS (FROM TO CC SUBJECT DATE CONTENT-TYPE MESSAGE-ID IN-REPLY-TO REFERENCES)] {})\r\n\
             * 2 FETCH (UID 7 FLAGS () INTERNALDATE \"01-Dec-2026 10:00:00 +0100\" BODY[HEADER.FIELDS (FROM TO CC SUBJECT DATE CONTENT-TYPE MESSAGE-ID IN-REPLY-TO REFERENCES)] {})\r\n{ok}",
                headers("Build Server <ci@example.com>", "Build passed", "Mon, 30 Nov 2026 09:00:00 +0100"),
                headers(ada, "=?UTF-8?Q?Caf=C3=A9?=", "Tue, 01 Dec 2026 10:00:00 +0100"),
            )
        }
        "UID FETCH 7 BODYSTRUCTURE" => format!(
            "* 2 FETCH (UID 7 BODYSTRUCTURE ({related}{pdf} \"MIXED\" (\"BOUNDARY\" \"b1\") NIL NIL NIL))\r\n{ok}"
        ),
        "UID FETCH 7 (BODY.PEEK[HEADER.FIELDS (FROM REPLY-TO TO CC MESSAGE-ID REFERENCES)] BODY.PEEK[1.1.2.MIME] BODY.PEEK[1.1.2] BODY.PEEK[1.2] BODY.PEEK[1.2.MIME] BODY.PEEK[2.MIME])" =>
        {
            format!(
                "* 2 FETCH (UID 7 BODY[HEADER.FIELDS (FROM REPLY-TO TO CC MESSAGE-ID REFERENCES)] {} BODY[1.1.2.MIME] {} BODY[1.1.2] {} BODY[1.2] {} BODY[1.2.MIME] {} BODY[2.MIME] {})\r\n{ok}",
                literal(
                    "From: Ada Weber <ada@example.com>\r\nCc: bob@example.com\r\nMessage-ID: <m7@example.com>\r\nReferences: <m1@example.com> <m2@example.com>\r\n\r\n"
                ),
                literal(
                    "Content-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n"
                ),
                literal("<p>Caf=C3=A9 at <b>10</b>, see you<img src=3D\"cid:logo@x\"></p>\r\n"),
                literal("iVBORw0K\r\nGgo=\r\n"),
                literal("Content-Type: image/png; name=logo.png\r\nContent-ID: <logo@x>\r\n\r\n"),
                literal(PDF_HEADER),
            )
        }
        "UID FETCH 7 (BODY.PEEK[2.MIME] BODY.PEEK[2])" => format!(
            "* 2 FETCH (UID 7 BODY[2.MIME] {} BODY[2] {})\r\n{ok}",
            literal(PDF_HEADER),
            literal("JVBE\r\nRi0=\r\n"),
        ),
        "UID FETCH 8 BODYSTRUCTURE" => format!(
            "* 1 FETCH (UID 8 BODYSTRUCTURE (\"TEXT\" \"PLAIN\" (\"CHARSET\" \"us-ascii\") NIL NIL \"7BIT\" 12 1 NIL NIL NIL NIL))\r\n{ok}"
        ),
        "UID FETCH 8 BODY.PEEK[]" => {
            format!("* 1 FETCH (UID 8 BODY[] {})\r\n{ok}", literal("Subject: Build passed\r\n\r\nAll green.\r\n"))
        }
        _ => format!("{tag} BAD unexpected\r\n"),
    }
}

async fn serve(stream: TcpStream, log: Arc<Mutex<Vec<String>>>) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer.write_all(b"* OK fake ready\r\n").await.unwrap();
    let (mut held, mut statuses, mut authenticating) = (String::new(), 0, None);
    let (mut idles, mut idling) = (0, String::new());
    let (mut mover, mut full, mut selected, mut modseq) = (false, false, String::new(), false);
    let (mut stale, mut examined) = (false, 0);
    let (mut unlisted, mut hangup, mut refusing) = (false, false, false);
    while let Ok(Some(mut line)) = lines.next_line().await {
        while line.ends_with("+}")
            && let Ok(Some(rest)) = lines.next_line().await
        {
            line = format!("{line}\r\n{rest}");
        }
        log.lock().unwrap().push(line.clone());
        if let Some(tag) = authenticating.take() {
            let reply = match line.as_str() {
                "dXNlcj10ZXN0AWF1dGg9QmVhcmVyIHRvawEB" => format!("{tag} OK signed in\r\n"),
                _ => format!("{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n"),
            };
            writer.write_all(reply.as_bytes()).await.unwrap();
            continue;
        }
        let (tag, command) = line.split_once(' ').unwrap_or_default();
        if let Some(size) = command
            .strip_prefix("APPEND \"")
            .and_then(|rest| rest.rsplit_once(" {"))
            .and_then(|(_, rest)| rest.strip_suffix('}'))
        {
            writer.write_all(b"+ go on\r\n").await.unwrap();
            let (size, mut read): (usize, usize) = (size.parse().unwrap(), 0);
            while read < size
                && let Ok(Some(line)) = lines.next_line().await
            {
                read += line.len() + 2;
                log.lock().unwrap().push(line);
            }
            // Trailing CRLF leaves an empty line.
            if read == size {
                lines.next_line().await.unwrap();
            }
            writer.write_all(format!("{tag} OK appended\r\n").as_bytes()).await.unwrap();
            continue;
        }
        // First IDLE gets EXISTS; the second only "still here".
        if command == "IDLE" {
            idles += 1;
            let news = if idles == 1 { "* 3 EXISTS\r\n" } else { "* OK Still here\r\n" };
            writer.write_all(format!("+ idling\r\n{news}").as_bytes()).await.unwrap();
            idling = tag.to_string();
            continue;
        }
        if line == "DONE" {
            writer.write_all(format!("{idling} OK IDLE done\r\n").as_bytes()).await.unwrap();
            continue;
        }
        if command == "AUTHENTICATE XOAUTH2" {
            authenticating = Some(tag.to_string());
            writer.write_all(b"+ \r\n").await.unwrap();
            continue;
        }
        mover |= command.starts_with("LOGIN \"mover\"");
        full |= command.starts_with("LOGIN \"full\"");
        modseq |= command.starts_with("LOGIN \"modseq\"");
        stale |= command.starts_with("LOGIN \"stale\"");
        examined += usize::from(stale && command == "EXAMINE \"INBOX\"");
        unlisted |= command.starts_with("LOGIN \"unlisted\"");
        hangup |= command.starts_with("LOGIN \"hangup\"");
        refusing |= command.starts_with("LOGIN \"refusing\"");
        // The server hangs up in the middle of the first fetch.
        let fetches = log.lock().unwrap().iter().filter(|line| line.contains(" FETCH ")).count();
        if hangup && fetches == 1 && command.contains("FETCH ") {
            break;
        }
        // Counted across connections, so a fresh one answers.
        let lists = log.lock().unwrap().iter().filter(|line| line.ends_with("LIST \"\" *")).count();
        if command.starts_with("SELECT ") || command.starts_with("EXAMINE ") {
            selected = command.split_once(' ').map(|(_, mailbox)| mailbox.to_string()).unwrap_or_default();
        }
        let reply = match command {
            "CAPABILITY" if full => respond(tag, "CAPABILITY full"),
            "CAPABILITY" if mover => respond(tag, "CAPABILITY mover"),
            // Mail went away unseen: the count first kept is too high, a fresh look tells the truth.
            "EXAMINE \"INBOX\"" if stale && examined == 1 => {
                format!("* 9 EXISTS\r\n* OK [UIDVALIDITY 1] ok\r\n{tag} OK done\r\n")
            }
            // A confused session answers LIST with nothing once.
            fetch if refusing && fetch.starts_with("FETCH ") => format!("{tag} NO [UNAVAILABLE] try later\r\n"),
            "LIST \"\" *" if unlisted && lists == 1 => format!("{tag} OK done\r\n"),
            "NOOP" | "FETCH 9:* (UID FLAGS)" if stale => format!("{tag} OK done\r\n"),
            // And headers the client can't read: the mail still shows.
            fetch if stale && fetch.starts_with("UID FETCH 7 (UID FLAGS INTERNALDATE") => {
                format!("* 2 FETCH (UID 7 FLAGS (\\Seen))\r\n{tag} OK done\r\n")
            }
            // A CONDSTORE server where nothing comes or goes, and 7 is read elsewhere.
            "CAPABILITY" if modseq => format!("* CAPABILITY IMAP4rev1 CONDSTORE\r\n{tag} OK done\r\n"),
            "NOOP" if modseq => format!("{tag} OK done\r\n"),
            "FETCH 1:* (UID FLAGS MODSEQ)" => format!(
                "* 1 FETCH (UID 8 FLAGS (\\Seen) MODSEQ (5))\r\n* 2 FETCH (UID 7 FLAGS () MODSEQ (9))\r\n{tag} OK done\r\n"
            ),
            "UID FETCH 1:* (UID FLAGS) (CHANGEDSINCE 9)" => {
                format!("* 2 FETCH (UID 7 FLAGS (\\Seen) MODSEQ (12))\r\n{tag} OK done\r\n")
            }
            search if search.starts_with("UID SEARCH HEADER") && selected == "\"Drafts\"" => {
                format!("* SEARCH 12\r\n{tag} OK done\r\n")
            }
            _ => respond(tag, command),
        };
        if command.starts_with("STATUS") {
            statuses += 1;
            held += &reply;
            if statuses == SELECTABLE {
                writer.write_all(held.as_bytes()).await.unwrap();
            }
        } else {
            writer.write_all(reply.as_bytes()).await.unwrap();
        }
    }
}

async fn fake_server() -> (ImapBackend, Arc<Mutex<Vec<String>>>) {
    fake_server_as("test").await
}

async fn fake_server_as(username: &str) -> (ImapBackend, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let server_log = log.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(stream, server_log.clone()));
        }
    });
    let settings = ImapSettings {
        host: "127.0.0.1".into(),
        port,
        tls: false,
        username: username.into(),
        oauth: false,
        root: None,
    };
    let mut backend = ImapBackend::new(settings);
    backend.set_secret("pass".into());
    (backend, log)
}

fn changes(log: &Mutex<Vec<String>>) -> Vec<String> {
    let log = log.lock().unwrap();
    log.iter()
        .filter_map(|line| line.split_once(' ').map(|(_, command)| command))
        .filter(|command| {
            ["UID ", "EXPUNGE", "APPEND", "SELECT", "EXAMINE"].iter().any(|verb| command.starts_with(verb))
        })
        .map(|command| match command.starts_with("UID SEARCH HEADER") || command.starts_with("APPEND") {
            true => command.split(" (").next().unwrap_or_default().split(" \"<").next().unwrap_or_default().to_string(),
            false => command.to_string(),
        })
        .collect()
}

#[tokio::test]
async fn asks_only_for_what_changed_on_a_condstore_server() {
    let (mut backend, log) = fake_server_as("modseq").await;
    let unread = |messages: Vec<MessageSummary>| messages.iter().map(|m| (m.id.clone(), m.unread)).collect::<Vec<_>>();
    let first = unread(backend.messages("INBOX", 200).await.unwrap());
    assert_eq!(first, [("7".to_string(), true), ("8".to_string(), false)]);
    assert_eq!(unread(backend.messages("INBOX", 200).await.unwrap()), first);
    let third = unread(backend.messages("INBOX", 200).await.unwrap());
    assert_eq!(third, [("7".to_string(), false), ("8".to_string(), false)]);
    let log = log.lock().unwrap();
    let asked: Vec<&str> = log
        .iter()
        .filter_map(|line| line.split_once(' ').map(|(_, command)| command))
        .filter(|command| command.contains("FETCH") && !command.contains("BODY.PEEK"))
        .collect();
    assert_eq!(
        asked,
        ["FETCH 1:* (UID FLAGS)", "FETCH 1:* (UID FLAGS MODSEQ)", "UID FETCH 1:* (UID FLAGS) (CHANGEDSINCE 9)"]
    );
}

#[tokio::test]
async fn without_uidplus_keeps_others_deleted_mail_out_of_expunge() {
    let (mut backend, log) = fake_server().await;
    backend.move_to("INBOX", &["7".into()], "Archive").await.unwrap();
    let draft = Outgoing { subject: "Plan".into(), draft: Some("5".into()), ..Outgoing::default() };
    assert_eq!(backend.save_draft(&draft, &[]).await.unwrap(), "12");
    backend.change_folder(&FolderChange::Empty { id: "Junk".into() }).await.unwrap();
    let erased = |set: &str| {
        [
            format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)"),
            format!("UID SEARCH DELETED NOT UID {set}"),
            "UID STORE 3 -FLAGS.SILENT (\\Deleted)".into(),
            "EXPUNGE".into(),
            "UID STORE 3 +FLAGS.SILENT (\\Deleted)".into(),
        ]
    };
    let mut expected = vec!["SELECT \"INBOX\"".to_string(), "UID COPY 7 \"Archive\"".into()];
    expected.extend(erased("7"));
    expected.extend(["EXAMINE \"Drafts\"".into(), "APPEND \"Drafts\"".into(), "EXAMINE \"Drafts\"".into()]);
    expected.extend(["UID SEARCH HEADER Message-ID".into()]);
    expected.extend(["SELECT \"Drafts\"".into()]);
    expected.extend(erased("5"));
    expected.extend(["SELECT \"Junk\"".into()]);
    expected.extend(erased("1:*"));
    assert_eq!(changes(&log), expected);
}

#[tokio::test]
async fn moves_and_deletes_by_uid_where_the_server_can() {
    let (mut backend, log) = fake_server_as("mover").await;
    backend.move_to("INBOX", &["7".into()], "Archive").await.unwrap();
    backend.delete("INBOX", &["7".into(), "8".into()]).await.unwrap();
    assert_eq!(
        changes(&log),
        [
            "SELECT \"INBOX\"",
            "UID MOVE 7 \"Archive\"",
            "SELECT \"INBOX\"",
            "UID STORE 7,8 +FLAGS.SILENT (\\Deleted)",
            "UID EXPUNGE 7,8",
        ]
    );
}

#[tokio::test]
async fn makes_renames_moves_and_deletes_folders_by_the_delimiter() {
    let (mut backend, log) = fake_server().await;
    let changes = [
        FolderChange::Create { parent: Some("Remoxio".into()), name: "Képek".into() },
        FolderChange::Rename { id: "Remoxio/Info".into(), name: "News".into() },
        FolderChange::Move { id: "Remoxio/Info".into(), parent: None },
        FolderChange::Delete { id: "Remoxio".into() },
    ];
    for change in &changes {
        backend.change_folder(change).await.unwrap();
    }
    let bad = FolderChange::Create { parent: None, name: "a/b".into() };
    assert!(backend.change_folder(&bad).await.is_err());
    let sent: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .filter_map(|line| line.split_once(' ').map(|(_, command)| command.to_string()))
        .filter(|command| ["CREATE", "RENAME", "DELETE"].iter().any(|verb| command.starts_with(verb)))
        .collect();
    assert_eq!(
        sent,
        [
            "CREATE \"Remoxio/K&AOk-pek\"",
            "RENAME \"Remoxio/Info\" \"Remoxio/News\"",
            "RENAME \"Remoxio/Info\" \"Info\"",
            "DELETE \"Remoxio/Info\"",
            "DELETE \"Remoxio\"",
        ]
    );
}

// Accepts anything after login.
async fn smtp(stream: TcpStream) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer.write_all(b"220 fake\r\n").await.unwrap();
    while let Ok(Some(line)) = lines.next_line().await {
        let reply: &[u8] = match line.split(' ').next().unwrap_or_default() {
            "EHLO" => b"250-fake\r\n250 AUTH PLAIN\r\n",
            "AUTH" => b"235 ok\r\n",
            "DATA" => {
                writer.write_all(b"354 go on\r\n").await.unwrap();
                while lines.next_line().await.unwrap().is_some_and(|line| line != ".") {}
                b"250 queued\r\n"
            }
            "QUIT" => return writer.write_all(b"221 bye\r\n").await.unwrap(),
            _ => b"250 ok\r\n",
        };
        writer.write_all(reply).await.unwrap();
    }
}

fn outline(folders: &[Folder], depth: usize, lines: &mut Vec<String>) {
    for folder in folders {
        lines.push(format!("{}{} {}/{}", " ".repeat(depth), folder.name, folder.unread, folder.total));
        outline(&folder.children, depth + 1, lines);
    }
}

#[tokio::test]
async fn asks_for_counts_at_once_and_downloads_only_text() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let server_log = log.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(stream, server_log.clone()));
        }
    });
    let settings =
        ImapSettings { host: "127.0.0.1".into(), port, tls: false, username: "test".into(), oauth: false, root: None };
    let mut backend = ImapBackend::new(settings.clone());
    backend.set_secret("pass".into());

    let folders = tokio::time::timeout(Duration::from_secs(10), backend.folders())
        .await
        .expect("the counts were asked for one at a time")
        .unwrap();
    let mut lines = Vec::new();
    outline(&folders, 0, &mut lines);
    assert_eq!(lines, ["Inbox 1/2", "Drafts 0/5", "Sent 0/1", "Notes 0/1", "Remoxio 0/0", " Info 1/4"]);

    let messages = backend.messages("INBOX", 200).await.unwrap();
    let summary: Vec<_> =
        messages.iter().map(|m| (m.id.as_str(), m.from.as_str(), m.subject.as_str(), m.unread)).collect();
    assert_eq!(summary, [("7", "Ada Weber", "Café", true), ("8", "Build Server", "Build passed", false)]);
    assert_eq!((messages[0].attachments, messages[0].to.as_slice()), (true, ["me@example.com".to_string()].as_slice()));
    assert!(!messages[1].attachments && messages[1].to.is_empty());
    assert_eq!((messages[0].thread.as_str(), messages[1].thread.as_str()), ("m1@example.com", ""));

    let html = backend.body("INBOX", "7").await.unwrap();
    assert_eq!(html.text.trim(), "Café at 10, see you");
    assert_eq!(
        html.html.as_deref().map(str::trim),
        Some(r#"<p>Café at <b>10</b>, see you<img src="data:image/png;base64,iVBORw0KGgo="></p>"#)
    );
    let pdf = Attachment { id: "2".into(), name: "árlista.pdf".into(), mime: "application/pdf".into(), size: 3000 };
    assert_eq!(html.attachments, [pdf]);
    let ada = Mailbox { name: "Ada Weber".into(), address: "ada@example.com".into() };
    assert_eq!((html.headers.from, html.headers.cc[0].address.as_str()), (vec![ada], "bob@example.com"));
    assert_eq!(html.headers.message_id, "m7@example.com");
    assert_eq!(html.headers.references, ["m1@example.com", "m2@example.com"]);
    assert_eq!(backend.attachment("INBOX", "7", "2").await.unwrap(), b"%PDF-");
    assert!(backend.attachment("INBOX", "7", "2 BODY[]").await.is_err());
    let plain = backend.body("INBOX", "8").await.unwrap();
    assert_eq!((plain.text.trim(), plain.html.as_deref()), ("All green.", None));
    assert_eq!(backend.search("INBOX", " Café  see ", 200).await.unwrap(), messages);
    assert_eq!(backend.search("INBOX", "nothing", 200).await.unwrap(), []);
    backend.set_read("INBOX", "7", true).await.unwrap();
    backend.set_read("INBOX", "7", false).await.unwrap();
    assert_eq!(backend.body("INBOX", "8").await.unwrap(), plain);
    let again = backend.messages("INBOX", 2).await.unwrap();
    assert_eq!(again.iter().map(|m| (m.id.as_str(), m.unread)).collect::<Vec<_>>(), [("7", false)]);
    assert_eq!(again[0].subject, "Café");

    let mut watcher = ImapBackend::new(settings.clone());
    watcher.set_secret("pass".into());
    assert_eq!(watcher.changes(Duration::from_secs(5)).await, Ok(true));
    assert_eq!(watcher.changes(Duration::from_millis(300)).await, Ok(false));

    let message = Outgoing {
        from: Mailbox { name: "Test".into(), address: "test@example.com".into() },
        to: vec![Mailbox { name: String::new(), address: "ada@example.com".into() }],
        subject: "Copy kept".into(),
        text: "Filed in Sent by the client.".into(),
        ..Outgoing::default()
    };
    assert!(backend.send(&message, &[]).await.unwrap_err().to_string().contains("add smtp = "));
    let mail = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_port = mail.local_addr().unwrap().port();
    tokio::spawn(async move { smtp(mail.accept().await.unwrap().0).await });
    let outgoing = SmtpSettings { host: "127.0.0.1".into(), port: smtp_port, security: Security::None, username: None };
    let mut sender = ImapBackend::new(settings.clone()).with_smtp(Some(outgoing));
    sender.set_secret("pass".into());
    assert_eq!(sender.send(&message, &[]).await, Ok(None));

    let mut signed = ImapBackend::new(ImapSettings { oauth: true, ..settings });
    signed.set_secret("expired".into());
    assert_eq!(signed.folders().await, Err(Error::Auth(Some("127.0.0.1 did not accept the sign-in".into()))));
    signed.set_secret("tok".into());
    assert_eq!(signed.folders().await.unwrap(), folders);

    let log = log.lock().unwrap();
    let sent = |prefix: &str| {
        log.iter().filter(|line| line.split_once(' ').is_some_and(|(_, command)| command.starts_with(prefix))).count()
    };
    // The Inbox opens again after IDLE brought news.
    assert_eq!((sent("EXAMINE"), sent("SELECT"), sent("UID STORE")), (4, 1, 2));
    assert_eq!((sent("NOOP"), sent("CAPABILITY"), sent("IDLE")), (1, 1, 2));
    assert_eq!(log.iter().filter(|line| *line == "DONE").count(), 2);
    assert_eq!(sent("APPEND \"Sent Messages\" (\\Seen)"), 1);
    assert!(log.iter().any(|line| line == "Filed in Sent by the client."));
    assert_eq!(sent("UID FETCH 7 BODY.PEEK[]"), 0);
    // A refresh asks for flags; headers only of mail not seen before.
    assert_eq!((sent("FETCH 2:* (UID FLAGS)"), sent("FETCH 2:* (UID FLAGS INTERNALDATE")), (1, 0));
    assert!(log.iter().all(|line| !line.contains("BODY.PEEK[HEADER]")));
}

#[tokio::test]
async fn puts_categories_on_as_keywords() {
    let (mut backend, log) = fake_server().await;
    backend.categorize("INBOX", &["7".into()], "To Do", true).await.unwrap();
    backend.categorize("INBOX", &["7".into()], "Invoices", false).await.unwrap();
    assert!(backend.categorize("INBOX", &["7".into()], "Two words", true).await.is_err());
    let stored: Vec<String> = changes(&log).into_iter().filter(|change| change.starts_with("UID STORE")).collect();
    assert_eq!(stored, ["UID STORE 7 +FLAGS.SILENT ($label4)", "UID STORE 7 -FLAGS.SILENT (Invoices)"]);
}

#[tokio::test]
async fn a_wrong_kept_count_does_not_empty_the_list() {
    let (mut backend, log) = fake_server_as("stale").await;
    assert!(backend.messages("INBOX", 1).await.unwrap().is_empty());
    let listed = backend.messages("INBOX", 1).await.unwrap();
    assert_eq!(listed.iter().map(|message| (message.id.as_str(), message.unread)).collect::<Vec<_>>(), [("7", false)]);
    let opened = log.lock().unwrap().iter().filter(|line| line.ends_with("EXAMINE \"INBOX\"")).count();
    assert_eq!(opened, 2);
}

#[tokio::test]
async fn an_empty_folder_list_is_asked_again() {
    let (mut backend, log) = fake_server_as("unlisted").await;
    assert!(backend.folders().await.unwrap().iter().any(|folder| folder.id == "INBOX"));
    let signed_in = log.lock().unwrap().iter().filter(|line| line.contains("LOGIN \"unlisted\"")).count();
    assert_eq!(signed_in, 2);
}

#[tokio::test]
async fn a_hang_up_is_not_taken_for_an_empty_folder() {
    let (mut backend, log) = fake_server_as("hangup").await;
    backend.folders().await.unwrap();
    assert!(!backend.messages("INBOX", 10).await.unwrap().is_empty());
    let signed_in = log.lock().unwrap().iter().filter(|line| line.contains("LOGIN \"hangup\"")).count();
    assert_eq!(signed_in, 2);
}

#[tokio::test]
async fn a_refused_fetch_is_not_taken_for_an_empty_folder() {
    let (mut backend, _) = fake_server_as("refusing").await;
    let refused = backend.messages("INBOX", 10).await;
    assert!(matches!(&refused, Err(Error::Offline(why)) if why.contains("NO [UNAVAILABLE]")), "{refused:?}");
}

#[tokio::test]
async fn too_many_connections_is_not_a_wrong_password() {
    let (mut backend, _) = fake_server_as("crowded").await;
    let refused = backend.folders().await;
    assert!(matches!(&refused, Err(Error::Offline(why)) if why.contains("Maximum number")), "{refused:?}");
}

#[tokio::test]
async fn imports_each_message_into_the_folder() {
    let (mut backend, log) = fake_server().await;
    let messages = vec![b"Subject: one\r\n\r\nhi\r\n".to_vec(), b"Subject: two\r\n\r\nbye\r\n".to_vec()];
    backend.import("Drafts", &messages).await.unwrap();
    assert_eq!(changes(&log), ["EXAMINE \"Drafts\"", "APPEND \"Drafts\"", "APPEND \"Drafts\""]);
}

#[tokio::test]
async fn tells_the_quota_and_the_folders_sizes() {
    let (mut backend, _) = fake_server_as("full").await;
    let storage = backend.storage(&["INBOX".to_string()]).await.unwrap();
    assert_eq!((storage.used, storage.limit), (Some(512 * 1024), Some(1024 * 1024)));
    assert_eq!(storage.folders, [("INBOX".to_string(), 345)]);
}
