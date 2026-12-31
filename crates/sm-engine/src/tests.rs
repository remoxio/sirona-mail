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
        searches: locked.clone(),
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

    async fn storage(&mut self, _: &[String]) -> sm_core::Result<sm_core::Storage> {
        Ok(sm_core::Storage::default())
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

    async fn save_event(&mut self, _: Option<&CalendarEvent>, event: &CalendarEvent, _: bool) -> sm_core::Result<()> {
        match event.version.as_str() {
            _ if !event.attendees.is_empty() || event.organizer.is_some() => Err(sm_core::other("guests")),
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

    async fn save_task(&mut self, _: Option<&Task>, _: &Task) -> sm_core::Result<()> {
        match self.secret.as_deref() {
            Some("offline") => Err(Error::Offline("no network".into())),
            _ => Ok(()),
        }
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
    engine.send(account, Command::Categorize("INBOX".into(), vec!["7".into()], "Work".into(), true));
    assert_eq!(events.blocking_recv(), Some((account, Event::Changed)));
    assert!(kinds(&store).is_empty());
}

#[test]
fn keeps_task_changes_while_offline_on_the_calendars_worker() {
    let (mut engine, mut events) = Engine::new(Some(Store::in_memory().unwrap()), test_vault()).unwrap();
    let account = engine.add(backends(Some("offline")), Some("a@x".into()));
    assert!(matches!(events.blocking_recv(), Some((_, Event::SecretNeeded(_)))));
    let store = engine.store().unwrap();
    let list = sm_core::TaskList { id: "l".into(), name: "Tasks".into() };
    let task = Task { id: "1".into(), list: "l".into(), title: "Call Ann".into(), ..Task::default() };
    store.set_tasks("a@x", &(vec![list], vec![task.clone()])).unwrap();
    let done = Task { done: true, ..task.clone() };
    engine.send(account, Command::SaveTask(Some(task), done.clone()));
    assert_eq!(events.blocking_recv(), Some((account, Event::TaskChanged(Ok(())))));
    assert_eq!(store.tasks("a@x").unwrap().unwrap().1, [done]);
    let kinds = |store: &Store| store.waiting("a@x").unwrap().into_iter().map(|kept| kept.kind).collect::<Vec<_>>();
    assert_eq!(kinds(&store), ["task"]);
    engine.sign_in(account, "right".into());
    engine.send(account, Command::Notes);
    assert_eq!(events.blocking_recv(), Some((account, Event::Changed)));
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
    // A folder that fails leaves the others' results.
    let places = vec!["Spam".to_string(), "INBOX".into()];
    engine.send(account, Command::Search(places.clone(), "plan".into()));
    let found = vec![("INBOX".to_string(), vec![MessageSummary { id: "7".into(), ..MessageSummary::default() }])];
    assert_eq!(events.blocking_recv(), Some((account, Event::Found("plan".into(), found))));
    assert_eq!(events.blocking_recv(), Some((account, Event::Searched(places, "plan".into()))));
    let spam = vec!["Spam".to_string()];
    engine.send(account, Command::Search(spam.clone(), "plan".into()));
    assert_eq!(events.blocking_recv(), Some((account, Event::Searched(spam, "plan".into()))));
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
    let Some((_, Event::Calendar(10, 20, calendars, found))) = events.blocking_recv() else { panic!("no calendar") };
    assert_eq!((calendars.len(), found.len(), found[0].title.as_str(), found[0].end), (1, 1, "home", 20));
    engine.send(account, Command::Contacts);
    assert_eq!(events.blocking_recv(), Some((account, Event::SecretNeeded(Some("contacts refused".into())))));
}

#[test]
fn leaves_mail_alone_when_mail_is_off() {
    let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
    let account = engine.start(backends(Some("right")), None, None, None, None, false);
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
        r#"Outlook needs imap, pop3, jmap or ews settings, or oauth with provider = "microsoft""#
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
        ("400 Bad Request", r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#),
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
    let account = engine.start(backends(None), None, None, None, Some(login), true);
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

#[test]
fn exports_a_calendar_to_a_file_and_imports_it_back() {
    let file = vault::tests::scratch("engine-ics").join("home.ics");
    let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
    let account = engine.add(backends(Some("stuck")), None);
    engine.send(account, Command::ExportEvents("home".into(), file.clone()));
    assert_eq!(events.blocking_recv(), Some((account, Event::CalendarFile(Ok("1 event was saved.".into())))));
    assert!(std::fs::read_to_string(&file).unwrap().contains("SUMMARY:home"));
    engine.send(account, Command::ImportEvents("home".into(), file.clone()));
    let known = Event::CalendarFile(Ok("The event is already in the calendar.".into()));
    assert_eq!(events.blocking_recv(), Some((account, known)));
    // The test server takes no guests, as real ones would invite them.
    let guest = "ORGANIZER:mailto:ada@example.com\r\nATTENDEE:mailto:bob@example.com\r\nEND:VEVENT";
    let text = std::fs::read_to_string(&file).unwrap().replace("SUMMARY:home", "SUMMARY:Trip");
    std::fs::write(&file, text.replace("END:VEVENT", guest)).unwrap();
    engine.send(account, Command::ImportEvents("home".into(), file));
    assert_eq!(events.blocking_recv(), Some((account, Event::CalendarFile(Ok("1 event was added.".into())))));
}

#[test]
fn tells_when_contacts_cannot_be_exported() {
    let file = vault::tests::scratch("engine-vcf").join("contacts.vcf");
    let (mut engine, mut events) = Engine::new(None, test_vault()).unwrap();
    let account = engine.add(backends(Some("stuck")), None);
    engine.send(account, Command::ExportContacts(file.clone()));
    let refused = Event::ContactsFile(Err("sign-in failed: contacts refused".into()));
    assert_eq!(events.blocking_recv(), Some((account, refused)));
    assert!(!file.exists());
}

#[test]
fn tells_when_the_mail_server_cannot_be_reached() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let text = format!(
        "[[account]]\nname = \"W\"\naddress = \"w@x.test\"\ncolor = 1\nicon = \"mail\"\n\
         imap = {{ host = \"127.0.0.1\", port = {closed}, tls = false, username = \"w\" }}\n"
    );
    let account = parse_accounts(&text).unwrap().remove(0);
    let (engine, _events) = Engine::new(None, test_vault()).unwrap();
    let checked = engine.runtime.block_on(engine.check_account(account, "secret".into())).unwrap();
    assert!(checked.unwrap_err().starts_with("The mail server could not be reached"));
}

#[test]
fn searches_what_is_kept_first_and_asks_the_server_only_the_last_query() {
    let store = Store::in_memory().unwrap();
    let kept = MessageSummary { id: "1".into(), subject: "The plan".into(), ..MessageSummary::default() };
    store.set_messages("a@x", "INBOX", std::slice::from_ref(&kept)).unwrap();
    let (mut engine, mut events) = Engine::new(Some(store), test_vault()).unwrap();
    let account = engine.add(backends(Some("right")), Some("a@x".into()));
    while !matches!(events.blocking_recv(), Some((_, Event::Folders(_)))) {}
    let inbox = vec!["INBOX".to_string()];
    engine.send(account, Command::Search(inbox.clone(), "pla".into()));
    std::thread::sleep(Duration::from_millis(50));
    engine.send(account, Command::Search(inbox.clone(), "plan".into()));
    let found = |query: &str, message: MessageSummary| {
        Some((account, Event::Found(query.into(), vec![("INBOX".into(), vec![message])])))
    };
    assert_eq!(events.blocking_recv(), found("pla", kept.clone()));
    assert_eq!(events.blocking_recv(), found("plan", kept));
    assert_eq!(events.blocking_recv(), found("plan", MessageSummary { id: "7".into(), ..MessageSummary::default() }));
    assert_eq!(events.blocking_recv(), Some((account, Event::Searched(inbox, "plan".into()))));
}
