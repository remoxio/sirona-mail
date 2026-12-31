// Every backend function against a real server, for one run by hand:
//   SIRONA_LIVE_HOST=localhost SIRONA_LIVE_USER=a@x SIRONA_LIVE_PASS=… SIRONA_LIVE_PEER=b@x SIRONA_LIVE_PEER_PASS=… \
//   SSL_CERT_FILE=ca.pem cargo test -p sm-engine --test live -- --ignored --nocapture
// Ports as grommunio's test setup publishes them, unless SIRONA_LIVE_<IMAP|SMTP|HTTPS>_PORT say otherwise.
// SIRONA_LIVE_SERVER=exchange: Microsoft's Exchange, no DAV; SMTP on 587 is STARTTLS; Autodiscover from the user's domain.
use std::time::Duration;

use sm_core::*;
use sm_dav::{DavBackend, DavSettings};
use sm_ews::{EwsBackend, EwsSettings};
use sm_imap::{ImapBackend, ImapSettings};
use sm_smtp::{Security, SmtpSettings};

struct Live {
    host: String,
    user: String,
    pass: String,
    peer: String,
    peer_pass: String,
    imap: u16,
    smtp: u16,
    https: u16,
    exchange: bool,
}

fn live() -> Live {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let port =
        |name: &str, default: u16| std::env::var(name).ok().and_then(|port| port.parse().ok()).unwrap_or(default);
    Live {
        host: var("SIRONA_LIVE_HOST"),
        user: var("SIRONA_LIVE_USER"),
        pass: var("SIRONA_LIVE_PASS"),
        peer: var("SIRONA_LIVE_PEER"),
        peer_pass: var("SIRONA_LIVE_PEER_PASS"),
        imap: port("SIRONA_LIVE_IMAP_PORT", 18993),
        smtp: port("SIRONA_LIVE_SMTP_PORT", 18465),
        https: port("SIRONA_LIVE_HTTPS_PORT", 18443),
        exchange: std::env::var("SIRONA_LIVE_SERVER").is_ok_and(|server| server == "exchange"),
    }
}

// What passed and what did not, all steps run.
#[derive(Default)]
struct Report(Vec<(String, std::result::Result<String, String>)>);

impl Report {
    fn note<T: std::fmt::Debug>(&mut self, step: &str, result: Result<T>) -> Option<T> {
        let shown = match &result {
            Ok(value) => Ok(format!("{value:?}").chars().take(120).collect()),
            Err(error) => Err(error.to_string()),
        };
        println!("{} {step}: {}", if shown.is_ok() { "PASS" } else { "FAIL" }, shown.clone().unwrap_or_else(|e| e));
        self.0.push((step.to_string(), shown));
        result.ok()
    }

    fn check(&mut self, step: &str, ok: bool, detail: impl std::fmt::Display) {
        let result = if ok { Ok(detail.to_string()) } else { Err(Error::Other(format!("not as expected: {detail}"))) };
        self.note(step, result);
    }
}

fn mailbox(address: &str) -> Mailbox {
    Mailbox { name: String::new(), address: address.to_string() }
}

fn stamp() -> String {
    format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs())
}

fn find(folders: &[Folder], role: FolderRole) -> Option<&Folder> {
    folders
        .iter()
        .find_map(|folder| (folder.role == Some(role)).then_some(folder).or_else(|| find(&folder.children, role)))
}

fn named<'a>(folders: &'a [Folder], name: &str) -> Option<&'a Folder> {
    folders.iter().find_map(|folder| (folder.name == name).then_some(folder).or_else(|| named(&folder.children, name)))
}

// Mail the server delivers takes a moment.
async fn arrives<B: MailBackend>(backend: &mut B, folder: &str, subject: &str) -> Result<MessageSummary> {
    for _ in 0..30 {
        let messages = backend.messages(folder, 50).await?;
        if let Some(found) = messages.into_iter().find(|message| message.subject == subject) {
            return Ok(found);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(Error::Other(format!("“{subject}” did not arrive in {folder}")))
}

async fn mail<B: MailBackend>(report: &mut Report, kind: &str, backend: &mut B, me: &str) {
    let step = |name: &str| format!("{kind} {name}");
    let Some(folders) = report.note(&step("folders"), backend.folders().await) else { return };
    let inbox = find(&folders, FolderRole::Inbox).map(|folder| folder.id.clone()).unwrap_or_else(|| "INBOX".into());
    let trash = find(&folders, FolderRole::Trash).map(|folder| folder.id.clone());
    report.check(
        &step("well-known folders"),
        trash.is_some() && find(&folders, FolderRole::Sent).is_some(),
        format!("trash {trash:?}"),
    );

    let subject = format!("{kind} live {}", stamp());
    let outgoing = Outgoing {
        from: mailbox(me),
        to: vec![mailbox(me)],
        subject: subject.clone(),
        text: "Plain text, first line.\nSecond line: árvíztűrő tükörfúrógép.".into(),
        html: Some("<p><b>Bold</b> and <i>italic</i></p>".into()),
        ..Outgoing::default()
    };
    let file = NewAttachment { name: "notes.txt".into(), mime: "text/plain".into(), data: b"attached bytes".to_vec() };
    report.note(&step("send"), backend.send(&outgoing, std::slice::from_ref(&file)).await);
    let Some(message) = report.note(&step("delivered"), arrives(backend, &inbox, &subject).await) else { return };
    report.check(
        &step("summary"),
        message.unread && message.attachments,
        format!("unread {} attachments {}", message.unread, message.attachments),
    );
    if let Some(body) = report.note(&step("body"), backend.body(&inbox, &message.id).await) {
        // IMAP fetches only the part it shows, and Exchange keeps only the HTML: then the text is the HTML's.
        let text_ok = body.text.contains("árvíztűrő") || body.text.trim() == "Bold and italic";
        report.check(&step("body text"), text_ok, body.text.lines().next().unwrap_or_default());
        report.check(
            &step("body html"),
            body.html.as_deref().is_some_and(|html| html.contains("<b>Bold</b>")),
            "html part",
        );
        if let Some(part) = body.attachments.iter().find(|part| part.name == "notes.txt") {
            let data = report.note(&step("attachment"), backend.attachment(&inbox, &message.id, &part.id).await);
            // Exchange's IMAP ends every part with a CRLF, kept in an unencoded one.
            let exchange_imap = |data: &[u8]| kind == "IMAP" && data == b"attached bytes\r\n";
            report.check(
                &step("attachment bytes"),
                data.as_deref().is_some_and(|data| data == b"attached bytes" || exchange_imap(data)),
                format!("{} bytes: {:?}", part.size, data.as_deref().map(String::from_utf8_lossy)),
            );
        } else {
            report.check(&step("attachment listed"), false, format!("{:?}", body.attachments));
        }
    }
    report.note(&step("mark read"), backend.set_read(&inbox, &message.id, true).await);
    report.note(&step("flag"), backend.set_flagged(&inbox, std::slice::from_ref(&message.id), true).await);
    if let Some(now) = report.note(&step("list again"), backend.messages(&inbox, 50).await) {
        let now = now.into_iter().find(|found| found.id == message.id);
        report.check(
            &step("read and flagged kept"),
            now.as_ref().is_some_and(|m| !m.unread && m.flagged),
            format!("{now:?}").chars().take(80).collect::<String>(),
        );
    }
    let found = report.note(&step("search"), backend.search(&inbox, &subject, 20).await);
    report.check(
        &step("search finds it"),
        found.is_some_and(|found| found.iter().any(|m| m.subject == subject)),
        &subject,
    );
    let everywhere = wide_search::folders(&folders);
    let (mut answers, mut found) = (0, false);
    let mut take = |some: wide_search::Found| {
        answers += 1;
        found |= some.iter().any(|(folder, list)| *folder == inbox && list.iter().any(|m| m.subject == subject));
        true
    };
    let started = std::time::Instant::now();
    report.note(&step("search all folders"), backend.search_folders(&everywhere, &subject, 20, &mut take).await);
    let detail = format!("{} folders, {answers} answers, {:?}", everywhere.len(), started.elapsed());
    report.check(&step("search all folders finds it"), found, detail);
    report.note(&step("categorize"), backend.categorize(&inbox, std::slice::from_ref(&message.id), "Live", true).await);

    let draft = Outgoing { subject: format!("{subject} draft"), ..outgoing.clone() };
    if let Some(id) = report.note(&step("save draft"), backend.save_draft(&draft, &[]).await) {
        let again = Outgoing { draft: Some(id), text: "changed".into(), ..draft.clone() };
        if let Some(id) = report.note(&step("save draft again"), backend.save_draft(&again, &[]).await) {
            report.note(&step("delete draft"), backend.delete_draft(&id).await);
        }
    }

    let name = format!("Live {}", stamp());
    report.note(
        &step("create folder"),
        backend.change_folder(&FolderChange::Create { parent: None, name: name.clone() }).await,
    );
    let listed = backend.folders().await.unwrap_or_default();
    let Some(made) = named(&listed, &name).map(|folder| folder.id.clone()) else {
        return report.check(&step("folder made"), false, &name);
    };
    let renamed = format!("{name} renamed");
    report.note(
        &step("rename folder"),
        backend.change_folder(&FolderChange::Rename { id: made.clone(), name: renamed.clone() }).await,
    );
    let listed = backend.folders().await.unwrap_or_default();
    let made = named(&listed, &renamed).map(|folder| folder.id.clone()).unwrap_or(made);
    report.note(&step("move mail"), backend.move_to(&inbox, std::slice::from_ref(&message.id), &made).await);
    let moved = report.note(&step("moved mail listed"), arrives(backend, &made, &subject).await);
    let raw = format!(
        "From: {me}\r\nTo: {me}\r\nSubject: {subject} imported\r\nDate: Tue, 22 Dec 2026 10:00:00 +0100\r\nMessage-ID: <{}@live>\r\n\r\nImported.\r\n",
        stamp()
    );
    report.note(&step("import"), backend.import(&made, &[raw.into_bytes()]).await);
    report.note(&step("imported listed"), arrives(backend, &made, &format!("{subject} imported")).await);
    if let Some(moved) = moved {
        report.note(&step("delete for good"), backend.delete(&made, &[moved.id]).await);
    }
    report.note(&step("empty folder"), backend.change_folder(&FolderChange::Empty { id: made.clone() }).await);
    report.note(&step("delete folder"), backend.change_folder(&FolderChange::Delete { id: made }).await);
    match report.note(&step("rules"), backend.rules().await) {
        // Not to Deleted Items, which Exchange reads back as a delete.
        Some(Some(_)) => {
            let sent = find(&folders, FolderRole::Sent).map(|folder| folder.id.clone()).unwrap_or_default();
            rules(report, kind, backend, sent).await
        }
        _ => println!("SKIP {kind} rules: the app runs its own"),
    }
    let filled: Vec<String> = [Some(inbox.clone()), trash.clone()].into_iter().flatten().collect();
    if let Some(storage) = report.note(&step("storage"), backend.storage(&filled).await) {
        report.check(&step("folder sizes"), storage.folders.iter().any(|(_, size)| *size > 0), format!("{storage:?}"));
    }
    let known = report.note(&step("addresses"), backend.identities().await).unwrap_or_default();
    match known.first().and_then(|first| Some((first.address.clone(), first.signature.clone()?))) {
        None => println!("SKIP {kind} signature: the server keeps none"),
        Some((address, before)) => {
            println!("     {kind} signature was {before:?}");
            let html = "<div>Ada <b>Test</b> &amp; Co</div>";
            report.note(&step("signature"), backend.set_signature(&address, html).await);
            let now = backend.identities().await;
            let kept = now
                .as_ref()
                .is_ok_and(|now| now[0].signature.as_ref().is_some_and(|now| now.contains("<b>Test</b> &amp; Co")));
            report.check(&step("signature read back"), kept, format!("{now:?}"));
            report.note(&step("signature as before"), backend.set_signature(&address, &before).await);
        }
    }
    match report.note(&step("categories"), backend.categories().await).flatten() {
        None => println!("SKIP {kind} categories: the server keeps no list"),
        Some(before) => {
            let named = |color| Category { name: name.clone(), color: Some(color) };
            for (what, color) in [("new category", 3), ("category's new colour", 9)] {
                report.note(&step(what), backend.save_category(&named(color)).await);
                let now = backend.categories().await;
                let kept = now.as_ref().is_ok_and(|now| now.as_ref().is_some_and(|now| now.contains(&named(color))));
                report.check(&step(&format!("{what} read back")), kept, format!("{now:?}"));
            }
            report.note(&step("delete category"), backend.delete_category(&name).await);
            let now = backend.categories().await;
            report.check(&step("categories as before"), now == Ok(Some(before)), format!("{now:?}"));
        }
    }
    match backend.auto_reply().await {
        Err(error) if kind == "IMAP" => println!("SKIP {kind} auto reply: {error}"),
        read => {
            report.note(&step("auto reply"), read.map(|reply| reply.on));
            let away = AutoReply { on: true, text: "Away until Monday".into(), ..AutoReply::default() };
            report.note(&step("auto reply on"), backend.set_auto_reply(&away).await.map(drop));
            let back = backend.auto_reply().await;
            report.check(
                &step("auto reply read back"),
                back.as_ref().is_ok_and(|reply| reply.on && reply.text.contains("Away until Monday")),
                format!("{back:?}"),
            );
            let start = chrono::Utc::now().timestamp() / 60 * 60_000 + 86_400_000;
            let dated = AutoReply {
                html: "Out <b>there</b>".into(),
                inside: Some("In <i>here</i>".into()),
                start: Some(start),
                end: Some(start + 86_400_000),
                ..away.clone()
            };
            report.note(&step("auto reply dated"), backend.set_auto_reply(&dated).await.map(drop));
            let back = backend.auto_reply().await;
            report.check(
                &step("auto reply dates and texts"),
                back.as_ref().is_ok_and(|reply| {
                    (reply.start, reply.end) == (dated.start, dated.end)
                        && reply.html.contains("<b>there</b>")
                        && reply.inside.as_ref().is_none_or(|inside| inside.contains("<i>here</i>"))
                }),
                format!("{back:?}"),
            );
            report.note(&step("auto reply off"), backend.set_auto_reply(&AutoReply::default()).await.map(drop));
        }
    }
}

// Two rules made, one changed, their order swapped, both deleted.
async fn rules<B: MailBackend>(report: &mut Report, kind: &str, backend: &mut B, folder: String) {
    let step = |name: &str| format!("{kind} {name}");
    let name = format!("Live {}", stamp());
    let first = Rule { name: format!("{name} one"), subject: "live-rule".into(), read: true, ..Rule::default() };
    let second =
        Rule { name: format!("{name} two"), from: "nobody@example.com".into(), delete: true, ..Rule::default() };
    report.note(&step("create rule"), backend.save_rule(None, &first).await);
    report.note(&step("create second rule"), backend.save_rule(None, &second).await);
    let mine = |rules: Vec<Rule>| rules.into_iter().filter(|rule| rule.name.starts_with(&name)).collect::<Vec<_>>();
    let listed = mine(backend.rules().await.ok().flatten().unwrap_or_default());
    let shown = |rules: &[Rule]| {
        format!("{:?}", rules.iter().map(|rule| (&rule.name, rule.on, rule.locked)).collect::<Vec<_>>())
    };
    report.check(
        &step("rules read back"),
        listed.len() == 2
            && listed[0].name == first.name
            && listed[0].subject == "live-rule"
            && listed[0].read
            && listed[0].on
            && listed[1].delete
            && !listed[1].locked,
        shown(&listed),
    );
    let [one, two] = &listed[..] else { return };
    let changed = Rule { subject: "live-rule changed".into(), read: false, move_to: folder.clone(), ..one.clone() };
    report.note(&step("change rule"), backend.save_rule(Some(one), &changed).await);
    let listed = mine(backend.rules().await.ok().flatten().unwrap_or_default());
    report.check(
        &step("rule change read back"),
        listed.first().is_some_and(|rule| rule.subject == "live-rule changed" && !rule.read && rule.move_to == folder),
        format!("{:?}", listed.first()),
    );
    report.note(&step("swap rules"), backend.swap_rules(one, two).await);
    let listed = mine(backend.rules().await.ok().flatten().unwrap_or_default());
    report.check(&step("rules swapped"), listed.first().is_some_and(|rule| rule.name == second.name), shown(&listed));
    for rule in &listed {
        report.note(&step("delete rule"), backend.delete_rule(rule).await);
    }
    let left = mine(backend.rules().await.ok().flatten().unwrap_or_default());
    report.check(&step("rules deleted"), left.is_empty(), shown(&left));
}

async fn calendar<B: CalendarBackend>(report: &mut Report, kind: &str, backend: &mut B, me: &str, peer: &str) {
    let step = |name: &str| format!("{kind} {name}");
    let Some(calendars) = report.note(&step("calendars"), backend.calendars().await) else { return };
    let Some(home) = calendars.iter().find(|calendar| calendar.writable).cloned() else {
        return report.check(&step("a writable calendar"), false, format!("{calendars:?}"));
    };
    let start = chrono::Utc::now().timestamp() / 3600 * 3600 + 86_400 * 2;
    let title = format!("{kind} live {}", stamp());
    let event = CalendarEvent {
        calendar: home.id.clone(),
        title: title.clone(),
        location: "Room 1".into(),
        start,
        end: start + 3600,
        notes: "Notes".into(),
        reminder: Some(15),
        zone: Some("Europe/Budapest".into()),
        ..CalendarEvent::default()
    };
    let (from, to) = (start - 86_400, start + 86_400 * 30);
    report.note(&step("create event"), backend.save_event(None, &event, false).await);
    let Some(listed) = report.note(&step("events"), backend.events(&home.id, from, to).await) else { return };
    let Some(made) = listed.into_iter().find(|found| found.title == title) else {
        return report.check(&step("event listed"), false, &title);
    };
    report.check(
        &step("event read back"),
        made.start == start && made.end == start + 3600 && made.location == "Room 1",
        format!("{} {} {:?}", made.start - start, made.end - made.start, made.location),
    );
    let moved =
        CalendarEvent { title: format!("{title} moved"), start: start + 1800, end: start + 5400, ..made.clone() };
    report.note(&step("change event"), backend.save_event(Some(&made), &moved, false).await);
    let listed = backend.events(&home.id, from, to).await.unwrap_or_default();
    let changed = listed.iter().find(|found| found.title == moved.title).cloned();
    report.check(
        &step("change read back"),
        changed.as_ref().is_some_and(|found| found.start == start + 1800),
        format!("{:?}", changed.as_ref().map(|found| found.start - start)),
    );

    let series =
        CalendarEvent { title: format!("{title} weekly"), repeat: Repeat::Weekly, until: None, ..event.clone() };
    report.note(&step("create series"), backend.save_event(None, &series, false).await);
    let listed = backend.events(&home.id, from, to).await.unwrap_or_default();
    let weekly: Vec<_> = listed.iter().filter(|found| found.title == series.title).cloned().collect();
    report.check(&step("series repeats"), weekly.len() >= 4, format!("{} in 30 days", weekly.len()));
    report.check(
        &step("series rule read back"),
        weekly.iter().all(|found| found.repeat == Repeat::Weekly),
        format!("{:?}", weekly.first().map(|found| (found.repeat, found.every, found.until))),
    );
    if let Some(first) = weekly.first() {
        let later = CalendarEvent { start: first.start + 1800, end: first.end + 1800, ..first.clone() };
        report.note(&step("move whole series"), backend.save_event(Some(first), &later, true).await);
        let listed = backend.events(&home.id, from, to).await.unwrap_or_default();
        let moved: Vec<i64> =
            listed.iter().filter(|found| found.title == series.title).map(|found| found.start).collect();
        let expected: Vec<i64> = weekly.iter().map(|found| found.start + 1800).collect();
        report.check(&step("whole series moved"), moved == expected, format!("{moved:?} for {expected:?}"));
    }
    let weekly: Vec<_> = backend
        .events(&home.id, from, to)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|found| found.title == series.title)
        .collect();
    if let Some(second) = weekly.get(1) {
        report.note(&step("delete one of a series"), backend.delete_event(second, false).await);
        let left = backend
            .events(&home.id, from, to)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|found| found.title == series.title)
            .count();
        report.check(&step("one fewer"), left + 1 == weekly.len(), format!("{left} left of {}", weekly.len()));
    }
    // Taking one day out changed the series' version: as read now.
    let now = backend.events(&home.id, from, to).await.unwrap_or_default();
    if let Some(first) = now.iter().find(|found| found.title == series.title) {
        report.note(&step("delete series"), backend.delete_event(first, true).await);
    }

    let invite = CalendarEvent {
        title: format!("{title} meeting"),
        organizer: Some(mailbox(me)),
        attendees: vec![Attendee { mailbox: mailbox(peer), reply: Reply::Waiting }],
        ..event.clone()
    };
    report.note(&step("invite"), backend.save_event(None, &invite, false).await);
    let mailed = backend.take_invitation();
    println!("     {kind} invitation for the app to mail: {}", mailed.is_some());
    if let Some(reply) = mailed.as_deref().and_then(|text| sm_dav::reply_text(text, Reply::Accepted, &mailbox(peer))) {
        report.note(&step("guest's reply taken"), backend.take_reply(&reply, &mailbox(me)).await);
        let listed = backend.events(&home.id, from, to).await.unwrap_or_default();
        let answered =
            listed.iter().find(|found| found.title == invite.title).and_then(|found| found.attendees.first());
        report.check(
            &step("guest's answer read back"),
            answered.is_some_and(|guest| guest.reply == Reply::Accepted),
            format!("{answered:?}"),
        );
    }
    let busy = backend.free_busy(&mailbox(me), &[peer.to_string(), me.to_string()], start - 3600, start + 7200).await;
    report.note(&step("free/busy"), busy);
    let listed = backend.events(&home.id, from, to).await.unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    for found in listed.iter().filter(|found| found.title.starts_with(&title) && seen.insert(found.id.clone())) {
        report.note(
            &step(&format!("delete “{}”", found.title.trim_start_matches(&title).trim())),
            backend.delete_event(found, true).await,
        );
    }
    while backend.take_invitation().is_some() {}

    let new = Calendar { id: String::new(), name: format!("Live {}", stamp()), color: Some(0x4F9AE0), writable: true };
    report.note(&step("create calendar"), backend.save_calendar(None, &new).await);
    let listed = backend.calendars().await.unwrap_or_default();
    if let Some(made) = listed.iter().find(|calendar| calendar.name == new.name).cloned() {
        let renamed = Calendar { name: format!("{} renamed", new.name), ..made.clone() };
        report.note(&step("rename calendar"), backend.save_calendar(Some(&made), &renamed).await);
        // grommunio moves a renamed calendar to an address after its name; the app lists them again too.
        let listed = backend.calendars().await.unwrap_or_default();
        let now = listed.iter().find(|calendar| calendar.name == renamed.name).cloned();
        report.check(&step("rename read back"), now.is_some(), &renamed.name);
        report.note(&step("delete calendar"), backend.delete_calendar(now.as_ref().unwrap_or(&renamed)).await);
    } else {
        report.check(&step("calendar made"), false, &new.name);
    }

    let Some((lists, _)) = report.note(&step("tasks"), backend.tasks().await) else { return };
    let Some(list) = lists.first() else { return report.check(&step("a task list"), false, "none") };
    let task = Task {
        list: list.id.clone(),
        title: format!("{kind} task {}", stamp()),
        due: Some("2027-01-15".into()),
        ..Task::default()
    };
    report.note(&step("create task"), backend.save_task(None, &task).await);
    let (_, tasks) = backend.tasks().await.unwrap_or_default();
    if let Some(made) = tasks.into_iter().find(|found| found.title == task.title) {
        report.check(&step("task due kept"), made.due.as_deref() == Some("2027-01-15"), format!("{:?}", made.due));
        let done = Task { done: true, notes: "done".into(), ..made.clone() };
        report.note(&step("tick off task"), backend.save_task(Some(&made), &done).await);
        let (_, tasks) = backend.tasks().await.unwrap_or_default();
        let after = tasks.into_iter().find(|found| found.title == task.title);
        report.check(
            &step("task done kept"),
            after.as_ref().is_some_and(|found| found.done),
            format!("{after:?}").chars().take(80).collect::<String>(),
        );
        report.note(&step("delete task"), backend.delete_task(after.as_ref().unwrap_or(&made)).await);
    } else {
        report.check(&step("task listed"), false, &task.title);
    }
}

async fn contacts<B: ContactBackend>(report: &mut Report, kind: &str, backend: &mut B, groups: bool) {
    let step = |name: &str| format!("{kind} {name}");
    report.note(&step("contacts"), backend.contacts().await.map(|contacts| contacts.len()));
    let name = format!("Ada Live {}", stamp());
    let ada = Contact {
        name: name.clone(),
        organization: "Analytical".into(),
        emails: vec![format!("ada{}@example.com", stamp())],
        phones: vec!["+36 1 234 5678".into()],
        ..Contact::default()
    };
    report.note(&step("create contact"), backend.save_contact(None, &ada).await);
    let listed = backend.contacts().await.unwrap_or_default();
    let Some(made) = listed.into_iter().find(|found| found.name == name) else {
        return report.check(&step("contact listed"), false, &name);
    };
    report.check(
        &step("contact read back"),
        made.emails == ada.emails && made.phones == ada.phones && made.organization == "Analytical",
        format!("{:?} {:?} {:?}", made.emails, made.phones, made.organization),
    );
    let changed =
        Contact { phones: vec![], emails: vec![ada.emails[0].clone(), "second@example.com".into()], ..made.clone() };
    report.note(&step("change contact"), backend.save_contact(Some(&made), &changed).await);
    let listed = backend.contacts().await.unwrap_or_default();
    let after = listed.iter().find(|found| found.name == name).cloned();
    report.check(
        &step("change read back"),
        after.as_ref().is_some_and(|found| found.emails.len() == 2 && found.phones.is_empty()),
        format!("{:?}", after.as_ref().map(|found| (&found.emails, &found.phones))),
    );
    if groups {
        let group = Contact {
            name: format!("Team {}", stamp()),
            members: vec![
                Mailbox { name: name.clone(), address: ada.emails[0].clone() },
                mailbox("nobody@example.com"),
            ],
            ..Contact::default()
        };
        report.note(&step("create group"), backend.save_contact(None, &group).await);
        let listed = backend.contacts().await.unwrap_or_default();
        if let Some(made) = listed.iter().find(|found| found.name == group.name).cloned() {
            report.check(&step("group members"), made.members.len() == 2, format!("{:?}", made.members));
            let fewer = Contact { members: made.members[..1].to_vec(), ..made.clone() };
            report.note(&step("change group"), backend.save_contact(Some(&made), &fewer).await);
            let listed = backend.contacts().await.unwrap_or_default();
            let after = listed.iter().find(|found| found.name == group.name).cloned();
            report.check(
                &step("group change read back"),
                after.as_ref().is_some_and(|found| found.members.len() == 1),
                format!("{:?}", after.as_ref().map(|found| &found.members)),
            );
            report.note(&step("delete group"), backend.delete_contact(after.as_ref().unwrap_or(&made)).await);
        } else {
            report.check(&step("group listed"), false, &group.name);
        }
    }
    report.note(&step("delete contact"), backend.delete_contact(after.as_ref().unwrap_or(&made)).await);
}

// The peer's answer to an invitation mailed or put there by the server.
async fn answer<M: MailBackend, C: CalendarBackend>(
    report: &mut Report,
    kind: &str,
    mail: &mut M,
    cal: &mut C,
    me: &str,
    title: &str,
) {
    let step = |name: &str| format!("{kind} {name}");
    let folders = mail.folders().await.unwrap_or_default();
    let inbox = find(&folders, FolderRole::Inbox).map(|folder| folder.id.clone()).unwrap_or_else(|| "INBOX".into());
    let mut found = None;
    for _ in 0..30 {
        let messages = mail.messages(&inbox, 50).await.unwrap_or_default();
        if let Some(message) = messages.into_iter().find(|message| message.subject.contains(title)) {
            found = Some(message);
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let Some(message) = found else { return report.check(&step("invitation arrives"), false, title) };
    let Some(body) = report.note(&step("invitation body"), mail.body(&inbox, &message.id).await) else { return };
    let Some(invitation) = body.invitation else {
        return report.check(&step("invitation attached"), false, &message.subject);
    };
    report.note(&step("accept"), cal.answer_invitation(&invitation, Some(Reply::Accepted), &mailbox(me)).await);
    let standing = report.note(&step("standing"), cal.standing(&invitation, &message.id, &mailbox(me)).await).flatten();
    report.check(
        &step("accepted in the calendar"),
        standing.as_ref().is_some_and(|standing| standing.answer == Reply::Accepted),
        format!("{standing:?}"),
    );
}

#[test]
#[ignore]
fn every_function_against_a_live_server() {
    let live = live();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut report = Report::default();
    runtime.block_on(async {
        let imap = |user: &str| ImapSettings {
            host: live.host.clone(),
            port: live.imap,
            tls: true,
            username: user.into(),
            oauth: false,
            root: None,
        };
        let security = if live.smtp == 587 { Security::Starttls } else { Security::Tls };
        let smtp = SmtpSettings { host: live.host.clone(), port: live.smtp, security, username: None };
        let mut backend = ImapBackend::new(imap(&live.user)).with_smtp(Some(smtp.clone()));
        MailBackend::set_secret(&mut backend, live.pass.clone());
        mail(&mut report, "IMAP", &mut backend, &live.user).await;

        let ews = |user: &str, pass: &str| {
            let mut backend = EwsBackend::new(EwsSettings {
                url: format!("https://{}:{}/EWS/Exchange.asmx", live.host, live.https),
                username: user.into(),
                mailbox: None,
            });
            MailBackend::set_secret(&mut backend, pass.to_string());
            backend
        };
        if live.exchange {
            // As adding the account finds the server: Autodiscover, then a sign-in where it points.
            let found = sm_engine::find(&live.user).await.map(|(found, _)| found);
            let url = match &found {
                Some(sm_engine::Found::Exchange(url)) => Some(url.clone()),
                _ => None,
            };
            report.check("Autodiscover", url.is_some(), format!("{found:?}"));
            if let Some(url) = url {
                let mut found = EwsBackend::new(EwsSettings { url, username: live.user.clone(), mailbox: None });
                MailBackend::set_secret(&mut found, live.pass.clone());
                report.note("Autodiscover sign-in", found.folders().await.map(|folders| folders.len()));
            }
        }
        let mut backend = ews(&live.user, &live.pass);
        mail(&mut report, "EWS", &mut backend, &live.user).await;
        calendar(&mut report, "EWS", &mut backend, &live.user, &live.peer).await;
        contacts(&mut report, "EWS", &mut backend, true).await;

        // The peer's mailbox through the user's sign-in: needs store owner and send-as on it.
        let mut shared = EwsBackend::new(EwsSettings {
            url: format!("https://{}:{}/EWS/Exchange.asmx", live.host, live.https),
            username: live.user.clone(),
            mailbox: Some(live.peer.clone()),
        });
        MailBackend::set_secret(&mut shared, live.pass.clone());
        mail(&mut report, "EWS shared", &mut shared, &live.peer).await;

        let dav = |user: &str, pass: &str| {
            let mut backend = DavBackend::new(DavSettings {
                url: format!("https://{}:{}/dav/", live.host, live.https),
                username: user.into(),
                oauth: false,
            });
            CalendarBackend::set_secret(&mut backend, pass.to_string());
            backend
        };
        if !live.exchange {
            let mut backend = dav(&live.user, &live.pass);
            calendar(&mut report, "DAV", &mut backend, &live.user, &live.peer).await;
            contacts(&mut report, "DAV", &mut backend, true).await;
        }

        // An invitation from one to the other, answered on the peer's side.
        let title = format!("Invitation {}", stamp());
        let mut organizer = ews(&live.user, &live.pass);
        let calendars = organizer.calendars().await.unwrap_or_default();
        if let Some(home) = calendars.iter().find(|calendar| calendar.writable) {
            let start = chrono::Utc::now().timestamp() / 3600 * 3600 + 86_400 * 3;
            let event = CalendarEvent {
                calendar: home.id.clone(),
                title: title.clone(),
                start,
                end: start + 3600,
                organizer: Some(mailbox(&live.user)),
                attendees: vec![Attendee { mailbox: mailbox(&live.peer), reply: Reply::Waiting }],
                ..CalendarEvent::default()
            };
            report.note("EWS invite the peer", organizer.save_event(None, &event, false).await);
            let mut peer = ews(&live.peer, &live.peer_pass);
            let mut peer_cal = ews(&live.peer, &live.peer_pass);
            answer(&mut report, "EWS peer", &mut peer, &mut peer_cal, &live.peer, &title).await;
        }
    });
    // grommunio keeps another's automatic replies to them alone, and has no contact groups over EWS.
    let expected = |step: &str| {
        !live.exchange
            && (step.starts_with("EWS shared auto reply")
                || step.starts_with("EWS create group")
                || step.starts_with("EWS group"))
    };
    let failed: Vec<_> = report
        .0
        .iter()
        .filter(|(step, result)| result.is_err() && !expected(step))
        .map(|(step, _)| step.as_str())
        .collect();
    println!("\n{} passed, {} failed", report.0.len() - failed.len(), failed.len());
    assert!(failed.is_empty(), "failed: {failed:#?}");
}
