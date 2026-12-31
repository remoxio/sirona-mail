use std::sync::{Arc, Mutex};

use chrono::{Local, TimeZone};
use serde_json::json;
use sm_core::{
    Attachment, CalendarBackend, CalendarEvent, ContactBackend, Error, FolderChange, FolderRole, MailBackend, Mailbox,
    MessageBody, NewAttachment, Original, Outgoing, Repeat, Reply, Respond, changed_elsewhere,
};
use sm_graph::GraphBackend;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    target: String,
    head: String,
    body: String,
}

// Method, target fragment (or "body:" and a body fragment), status, reply ({base} = server URL).
// First match answers; error routes answer once.
type Route = (&'static str, &'static str, u16, &'static str);

async fn request(stream: &mut TcpStream) -> Option<Seen> {
    let (mut bytes, mut chunk, mut head) = (Vec::new(), [0; 65536], None);
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if head.is_none()
            && let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n")
        {
            let text = String::from_utf8_lossy(&bytes[..end]).to_string();
            let length: usize = text
                .lines()
                .find_map(|line| {
                    line.to_lowercase().strip_prefix("content-length:").map(|value| value.trim().to_string())
                })
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            head = Some((end, text, length));
        }
        if let Some((end, head, length)) = &head
            && bytes.len() >= end + 4 + length
        {
            let mut words = head.split_whitespace();
            let (method, target) = (words.next()?.to_string(), words.next()?.to_string());
            let body = String::from_utf8_lossy(&bytes[end + 4..]).to_string();
            return Some(Seen { method, target, head: head.clone(), body });
        }
    }
}

async fn graph(routes: Vec<Route>) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1.0", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, answers, here) = (seen.clone(), Arc::new(Mutex::new(routes)), base.clone());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (log, answers, here) = (log.clone(), answers.clone(), here.clone());
            tokio::spawn(async move {
                let Some(asked) = request(&mut stream).await else { return };
                log.lock().unwrap().push(asked.clone());
                let (status, body) = {
                    let mut routes = answers.lock().unwrap();
                    let at = routes.iter().position(|(method, piece, _, _)| {
                        let found = match piece.strip_prefix("body:") {
                            Some(piece) => asked.body.contains(piece),
                            None => asked.target.contains(piece),
                        };
                        *method == asked.method && found
                    });
                    match at {
                        Some(at) if routes[at].2 >= 400 => {
                            let (_, _, status, body) = routes.remove(at);
                            (status, body.to_string())
                        }
                        Some(at) => (routes[at].2, routes[at].3.replace("{base}", &here)),
                        None => (404, r#"{"error":{"code":"ErrorItemNotFound","message":"not here"}}"#.to_string()),
                    }
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

fn backend(base: &str) -> GraphBackend {
    let mut backend = GraphBackend::at(base);
    MailBackend::set_secret(&mut backend, "t1".into());
    backend
}

const BATCH: &str = r#"{"responses":[
    {"id":"inbox","status":200,"body":{"id":"f-inbox"}},
    {"id":"drafts","status":200,"body":{"id":"f-drafts"}},
    {"id":"sentitems","status":200,"body":{"id":"f-sent"}},
    {"id":"deleteditems","status":200,"body":{"id":"f-trash"}},
    {"id":"junkemail","status":200,"body":{"id":"f-junk"}},
    {"id":"archive","status":404,"body":{"error":{"code":"ErrorFolderNotFound"}}},
    {"id":"outbox","status":200,"body":{"id":"f-outbox"}},
    {"id":"syncissues","status":200,"body":{"id":"f-sync"}}]}"#;

#[tokio::test]
async fn lists_folders_in_outlooks_order_with_their_roles() {
    // Graph runs only a few of a batch at once per mailbox; the inbox comes when asked again.
    let throttled: &'static str = Box::leak(
        BATCH
            .replace(r#"{"id":"inbox","status":200,"body":{"id":"f-inbox"}}"#, r#"{"id":"inbox","status":429}"#)
            .into_boxed_str(),
    );
    let (base, seen) = graph(vec![
        ("POST", "body:junkemail", 200, throttled),
        ("POST", "/v1.0/$batch", 200, r#"{"responses":[{"id":"inbox","status":200,"body":{"id":"f-inbox"}}]}"#),
        (
            "GET",
            "/me/mailFolders?page=2",
            200,
            r#"{"value":[
                {"id":"f-inbox","displayName":"Inbox","childFolderCount":0,"unreadItemCount":3,"totalItemCount":10},
                {"id":"f-sent","displayName":"Sent Items","childFolderCount":0,"unreadItemCount":0,"totalItemCount":4},
                {"id":"f-drafts","displayName":"Drafts","childFolderCount":0,"unreadItemCount":0,"totalItemCount":1},
                {"id":"f-junk","displayName":"Junk Email","childFolderCount":0,"unreadItemCount":2,"totalItemCount":2}]}"#,
        ),
        ("GET", "/me/mailFolders/f-zeta/childFolders", 200, r#"{"value":[{"id":"f-child","displayName":"Projects"}]}"#),
        (
            "GET",
            "/me/mailFolders?",
            200,
            r#"{"value":[
                {"id":"f-trash","displayName":"Deleted Items","childFolderCount":0},
                {"id":"f-outbox","displayName":"Outbox","childFolderCount":0},
                {"id":"f-sync","displayName":"Sync Issues","childFolderCount":3},
                {"id":"f-zeta","displayName":"Zeta","childFolderCount":1}],
              "@odata.nextLink":"{base}/me/mailFolders?page=2"}"#,
        ),
    ])
    .await;
    let folders = backend(&base).folders().await.unwrap();
    let shown: Vec<(&str, Option<FolderRole>, u32)> =
        folders.iter().map(|folder| (folder.name.as_str(), folder.role, folder.unread)).collect();
    assert_eq!(
        shown,
        [
            ("Inbox", Some(FolderRole::Inbox), 3),
            ("Junk Email", Some(FolderRole::Junk), 2),
            ("Drafts", Some(FolderRole::Drafts), 0),
            ("Sent Items", Some(FolderRole::Sent), 0),
            ("Deleted Items", Some(FolderRole::Trash), 0),
            ("Zeta", None, 0),
        ]
    );
    assert_eq!(folders[5].children[0].id, "f-child");
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(
        |asked| asked.head.contains("authorization: Bearer t1") || asked.head.contains("Authorization: Bearer t1")
    ));
    assert!(seen[0].body.contains(r#""url":"/me/mailFolders/inbox?$select=id""#), "{}", seen[0].body);
    let again: serde_json::Value = serde_json::from_str(&seen[1].body).unwrap();
    assert_eq!(again["requests"].as_array().map(|requests| requests.len()), Some(1));
    assert!(seen.iter().all(|asked| !asked.target.contains("f-sync")), "hidden folders' subfolders are not asked for");
}

#[tokio::test]
async fn reads_messages_bodies_and_marks_them_read() {
    let (base, seen) = graph(vec![
        ("GET", "%24orderby", 429, ""),
        (
            "GET",
            "%24orderby=receivedDateTime+desc",
            200,
            r#"{"value":[
                {"id":"m1","subject":"Q4 roadmap","from":{"emailAddress":{"name":"Ada Weber","address":"ada@x"}},
                 "receivedDateTime":"2026-12-02T09:30:00Z","bodyPreview":"Hi,\r\n  the draft","isRead":false,"conversationId":"c1"},
                {"id":"m2","subject":null,"from":{"emailAddress":{"name":"","address":"build@x"}},
                 "receivedDateTime":"2026-12-01T08:00:00Z","isRead":true}]}"#,
        ),
        (
            "GET",
            "%24search=%22invoice+2026%22",
            200,
            r#"{"value":[
                {"id":"m3","subject":"Old","receivedDateTime":"2026-01-01T00:00:00Z","isRead":true},
                {"id":"m4","subject":"New","receivedDateTime":"2026-11-01T00:00:00Z","isRead":true}]}"#,
        ),
        ("GET", "/me/messages/m1/attachments/a2/$value", 200, "%PDF-"),
        (
            "POST",
            "/v1.0/$batch",
            200,
            r##"{"responses":[{"id":"0","status":200,"body":{"@odata.type":"#microsoft.graph.fileAttachment","contentId":"<logo@x>","contentType":"image/png","contentBytes":"iVBORw0K"}}]}"##,
        ),
        (
            "GET",
            "/me/messages/m1/attachments?",
            200,
            r##"{"value":[
                {"@odata.type":"#microsoft.graph.fileAttachment","id":"a1","name":"logo.png","contentType":"image/png","size":900,"isInline":true},
                {"@odata.type":"#microsoft.graph.fileAttachment","id":"a2","name":"Plan.pdf","contentType":"application/pdf","size":4000,"isInline":false},
                {"@odata.type":"#microsoft.graph.itemAttachment","id":"a3","name":"Re: budget","contentType":null,"size":2000,"isInline":false},
                {"@odata.type":"#microsoft.graph.referenceAttachment","id":"a4","name":"Shared","size":10,"isInline":false}]}"##,
        ),
        (
            "GET",
            "/me/messages/m1?",
            200,
            r#"{"body":{"contentType":"html","content":"<p>Hi</p><img src=\"cid:logo@x\">"},"bodyPreview":"Hi","hasAttachments":true,
                "toRecipients":[{"emailAddress":{"name":"Me","address":"main@x"}}],
                "internetMessageHeaders":[{"name":"To","value":"alias@x"}]}"#,
        ),
        ("GET", "/me/messages/m2?", 200, r#"{"body":{"contentType":"text","content":"Build passed"},"hasAttachments":false}"#),
        ("PATCH", "/me/messages/m1", 200, r#"{"id":"m1","isRead":true}"#),
    ])
    .await;
    let mut graph = backend(&base);
    let messages = graph.messages("f-inbox", 200).await.unwrap();
    let shown: Vec<(&str, &str, &str, i64, &str, bool)> = messages
        .iter()
        .map(|m| (m.id.as_str(), m.from.as_str(), m.subject.as_str(), m.date, m.preview.as_str(), m.unread))
        .collect();
    assert_eq!(
        shown,
        [
            ("m1", "Ada Weber", "Q4 roadmap", 1_796_203_800, "Hi, the draft", true),
            ("m2", "build@x", "", 1_796_112_000, "", false),
        ]
    );
    assert_eq!((messages[0].thread.as_str(), messages[1].thread.as_str()), ("c1", ""));
    let html = graph.body("f-inbox", "m1").await.unwrap();
    assert_eq!(
        (html.headers.to[0].address.as_str(), html.headers.recipients()),
        ("main@x", vec!["To: alias@x".into()])
    );
    assert_eq!(html.html.as_deref(), Some(r#"<p>Hi</p><img src="data:image/png;base64,iVBORw0K">"#));
    let listed: Vec<_> =
        html.attachments.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.mime.as_str(), a.size)).collect();
    assert_eq!(listed, [("a2", "Plan.pdf", "application/pdf", 4000), ("a3", "Re: budget.eml", "message/rfc822", 2000)]);
    assert_eq!(graph.body("f-inbox", "m2").await.unwrap(), MessageBody::plain("Build passed"));
    graph.set_read("f-inbox", "m1", true).await.unwrap();
    let before = seen.lock().unwrap().len();
    assert_eq!(graph.attachment("f-inbox", "m1", "a2").await.unwrap(), b"%PDF-");
    assert!(seen.lock().unwrap()[before].target.ends_with("/me/messages/m1/attachments/a2/$value"));
    let found = graph.search("f-inbox", r#"invoice "2026""#, 200).await.unwrap();
    assert_eq!(found.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["m4", "m3"]);

    let seen = seen.lock().unwrap();
    let asked =
        |method: &str, piece: &str| seen.iter().filter(|s| s.method == method && s.target.contains(piece)).count();
    assert_eq!(asked("GET", "%24orderby"), 2, "throttled once, then asked again");
    assert_eq!(asked("GET", "/attachments/a2"), 1, "only inline pictures come with the body");
    let batch = seen.iter().find(|s| s.method == "POST").unwrap();
    assert!(batch.body.contains(r#""url":"/me/messages/m1/attachments/a1""#));
    let patch = seen.iter().find(|s| s.method == "PATCH").unwrap();
    assert_eq!(patch.body, r#"{"isRead":true}"#);
}

#[tokio::test]
async fn reads_calendars_events_and_contacts() {
    let (base, seen) = graph(vec![
        (
            "GET",
            "/me/calendars?",
            200,
            r##"{"value":[
                {"id":"c1","name":"Calendar","hexColor":"","color":"lightBlue"},
                {"id":"c2","name":"Work","hexColor":"#FF9500","color":"auto"},
                {"id":"c3","name":"Plain","color":"auto","canEdit":false}]}"##,
        ),
        (
            "GET",
            "/me/calendars/c1/calendarView",
            200,
            r#"{"value":[
                {"id":"e1","type":"occurrence","subject":"Stand-up","location":{"displayName":"Room 4"},
                 "isAllDay":false,"isCancelled":false,
                 "start":{"dateTime":"2026-12-02T09:30:00.0000000","timeZone":"UTC"},
                 "end":{"dateTime":"2026-12-02T09:45:00.0000000","timeZone":"UTC"},
                 "body":{"contentType":"text","content":" Daily. "},
                 "organizer":{"emailAddress":{"name":"Ada","address":"ada@x"}},
                 "attendees":[{"emailAddress":{"name":"Bob","address":"bob@x"},"status":{"response":"tentativelyAccepted"}},
                              {"emailAddress":{"name":"Cy"},"status":{"response":"accepted"}}],
                 "onlineMeeting":{"joinUrl":"https://teams.microsoft.com/l/meetup-join/1"}},
                {"id":"e2","@odata.etag":"W/\"v2\"","type":"singleInstance","subject":"Holiday","isAllDay":true,
                 "start":{"dateTime":"2026-12-02T23:00:00.0000000","timeZone":"UTC"},
                 "end":{"dateTime":"2026-12-03T23:00:00.0000000","timeZone":"UTC"}},
                {"id":"e3","subject":"Called off","isAllDay":false,"isCancelled":true,
                 "start":{"dateTime":"2026-12-02T12:00:00.0000000","timeZone":"UTC"},
                 "end":{"dateTime":"2026-12-02T13:00:00.0000000","timeZone":"UTC"}}]}"#,
        ),
        (
            "GET",
            "/me/contacts",
            200,
            r#"{"value":[
                {"id":"p2","displayName":"Zoe Example","emailAddresses":[{"address":"zoe@x"}],
                 "mobilePhone":"+36 1","businessPhones":["+36 2"],"homePhones":[]},
                {"id":"p1","displayName":"","companyName":"Fabrikam","emailAddresses":[{"name":"Al","address":"al@x"}]}]}"#,
        ),
    ])
    .await;
    let mut graph = backend(&base);
    let calendars = graph.calendars().await.unwrap();
    let colors: Vec<(&str, Option<u32>)> = calendars.iter().map(|c| (c.name.as_str(), c.color)).collect();
    assert_eq!(colors, [("Calendar", Some(0x4F9AE0)), ("Work", Some(0xFF9500)), ("Plain", None)]);
    assert_eq!(calendars.iter().map(|c| c.writable).collect::<Vec<_>>(), [true, true, false]);

    let (start, end) = (1_796_083_200, 1_796_688_000);
    let events = graph.events("c1", start, end).await.unwrap();
    assert_eq!(events.len(), 2, "the cancelled one is left out");
    assert_eq!((events[0].title.as_str(), events[0].location.as_str()), ("Stand-up", "Room 4"));
    assert_eq!((events[0].start, events[0].end, events[0].all_day), (1_796_203_800, 1_796_204_700, false));
    assert!(events[1].all_day && events[1].end - events[1].start == 86_400);
    let standup = &events[0];
    assert_eq!((standup.id.as_str(), standup.repeats(), standup.notes.as_str()), ("e1", true, "Daily."));
    assert_eq!(standup.organizer, Some(Mailbox { name: "Ada".into(), address: "ada@x".into() }));
    let replies: Vec<(&str, Reply)> = standup.attendees.iter().map(|a| (a.mailbox.address.as_str(), a.reply)).collect();
    assert_eq!(replies, [("bob@x", Reply::Tentative)], "one without an address is left out");
    assert_eq!(standup.join.as_deref(), Some("https://teams.microsoft.com/l/meetup-join/1"));
    assert!(!events[1].repeats() && events[1].join.is_none());
    assert_eq!(events[1].version, r#"W/"v2""#);

    let contacts = graph.contacts().await.unwrap();
    let shown: Vec<(&str, &str, Vec<String>)> =
        contacts.iter().map(|c| (c.name.as_str(), c.organization.as_str(), c.phones.clone())).collect();
    assert_eq!(shown, [("al@x", "Fabrikam", vec![]), ("Zoe Example", "", vec!["+36 1".into(), "+36 2".into()])]);

    let seen = seen.lock().unwrap();
    let view = seen.iter().find(|s| s.target.contains("calendarView")).unwrap();
    assert!(view.head.contains(r#"outlook.timezone="UTC", outlook.body-content-type="text""#), "{}", view.head);
    assert!(view.target.contains("startDateTime=2026-12-01T00%3A00%3A00Z"), "{}", view.target);
}

#[tokio::test]
async fn asks_for_a_new_sign_in_when_graph_refuses_the_token() {
    let (base, _) =
        graph(vec![("GET", "/me/contacts", 401, r#"{"error":{"code":"InvalidAuthenticationToken"}}"#)]).await;
    assert_eq!(backend(&base).contacts().await, Err(Error::Auth(None)));
    let mut unsigned = GraphBackend::at(&base);
    assert_eq!(unsigned.contacts().await, Err(Error::Auth(None)));
}

#[tokio::test]
async fn sends_through_a_draft_uploading_large_files_in_pieces() {
    let (base, seen) = graph(vec![
        (
            "POST",
            "/me/messages/d1/send",
            400,
            r#"{"error":{"code":"ErrorQuotaExceeded","message":"The mailbox is full."}}"#,
        ),
        ("POST", "/createUploadSession", 200, r#"{"uploadUrl":"{base}/upload/big"}"#),
        ("POST", "/attachments", 201, r#"{"id":"a1"}"#),
        ("POST", "/send", 202, ""),
        ("POST", "/me/messages", 201, r#"{"id":"d1"}"#),
        ("PUT", "/upload/big", 200, "{}"),
        ("DELETE", "/me/messages/d1", 204, ""),
    ])
    .await;
    let mut graph = backend(&base);
    let message = Outgoing {
        to: vec![Mailbox { name: "Ada Weber".into(), address: "ada@example.com".into() }],
        bcc: vec![Mailbox { name: String::new(), address: "dee@example.org".into() }],
        subject: "Plans".into(),
        text: "Both attached.".into(),
        ..Outgoing::default()
    };
    let small = NewAttachment { name: "note.txt".into(), mime: "text/plain".into(), data: b"hello".to_vec() };
    let big = NewAttachment { name: "plan.pdf".into(), mime: "application/pdf".into(), data: vec![b'a'; 3_355_443] };
    let files = [small, big];
    assert_eq!(graph.send(&message, &files).await, Err(Error::Other("Microsoft Graph: The mailbox is full.".into())));
    assert_eq!(graph.send(&message, &files).await, Ok(None));

    let seen = seen.lock().unwrap();
    let asked: Vec<String> =
        seen.iter().map(|seen| format!("{} {}", seen.method, seen.target.trim_start_matches("/v1.0"))).collect();
    let once = [
        "POST /me/messages",
        "POST /me/messages/d1/attachments",
        "POST /me/messages/d1/attachments/createUploadSession",
        "PUT /upload/big",
        "PUT /upload/big",
        "POST /me/messages/d1/send",
    ];
    assert_eq!(asked, [&once[..], &["DELETE /me/messages/d1"], &once[..]].concat());
    let draft: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(draft["toRecipients"][0]["emailAddress"]["name"], "Ada Weber");
    assert_eq!(draft["bccRecipients"][0]["emailAddress"], serde_json::json!({ "address": "dee@example.org" }));
    assert_eq!(draft["body"], serde_json::json!({ "contentType": "text", "content": "Both attached." }));
    let note: serde_json::Value = serde_json::from_str(&seen[1].body).unwrap();
    assert_eq!((note["name"].as_str(), note["contentBytes"].as_str()), (Some("note.txt"), Some("aGVsbG8=")));
    let ranges: Vec<&str> = seen[3..5]
        .iter()
        .map(|put| put.head.lines().find_map(|line| line.strip_prefix("content-range: ")).unwrap_or_default())
        .collect();
    assert_eq!(ranges, ["bytes 0-3276799/3355443", "bytes 3276800-3355442/3355443"]);
    assert!(seen[3..5].iter().all(|put| !put.head.to_lowercase().contains("authorization")));
    assert_eq!(seen[4].body.len(), 78_643);
}

#[tokio::test]
async fn replies_and_forwards_through_graphs_own_drafts() {
    let attachments = r#"{"value":[
        {"id":"k","name":"plan.pdf","isInline":false},
        {"id":"x","name":"old.txt","isInline":false},
        {"id":"i","name":"logo.png","isInline":true}]}"#;
    let (base, seen) = graph(vec![
        ("POST", "/m7/createReplyAll", 201, r#"{"id":"r1"}"#),
        ("POST", "/m7/createForward", 201, r#"{"id":"f1"}"#),
        ("GET", "/r1/attachments", 200, r#"{"value":[]}"#),
        ("GET", "/f1/attachments", 200, attachments),
        ("DELETE", "/f1/attachments/", 204, ""),
        ("PATCH", "/me/messages/", 200, "{}"),
        ("POST", "/send", 202, ""),
    ])
    .await;
    let mut graph = backend(&base);
    let plan = Attachment { id: "p".into(), name: "plan.pdf".into(), mime: "application/pdf".into(), size: 9 };
    let original = Original {
        respond: Respond::ReplyAll,
        folder: "inbox".into(),
        id: "m7".into(),
        message_id: "m7@example.com".into(),
        references: Vec::new(),
        attachments: Vec::new(),
    };
    let reply = Outgoing {
        to: vec![Mailbox { name: "Ada".into(), address: "ada@example.com".into() }],
        subject: "Re: Plans".into(),
        text: "Yes.".into(),
        original: Some(original.clone()),
        ..Outgoing::default()
    };
    assert_eq!(graph.send(&reply, &[]).await, Ok(None));
    let forward = Outgoing {
        subject: "Fwd: Plans".into(),
        original: Some(Original { respond: Respond::Forward, attachments: vec![plan], ..original }),
        ..reply
    };
    assert_eq!(graph.send(&forward, &[]).await, Ok(None));

    let seen = seen.lock().unwrap();
    let asked: Vec<String> = seen
        .iter()
        .map(|seen| format!("{} {}", seen.method, seen.target.trim_start_matches("/v1.0").split('?').next().unwrap()))
        .collect();
    let expected = [
        "POST /me/messages/m7/createReplyAll",
        "PATCH /me/messages/r1",
        "GET /me/messages/r1/attachments",
        "POST /me/messages/r1/send",
        "POST /me/messages/m7/createForward",
        "PATCH /me/messages/f1",
        "GET /me/messages/f1/attachments",
        "DELETE /me/messages/f1/attachments/x",
        "DELETE /me/messages/f1/attachments/i",
        "POST /me/messages/f1/send",
    ];
    assert_eq!(asked, expected);
    let patched: serde_json::Value = serde_json::from_str(&seen[1].body).unwrap();
    assert_eq!(patched["body"], serde_json::json!({ "contentType": "text", "content": "Yes." }));
    assert_eq!(patched["toRecipients"][0]["emailAddress"]["address"], "ada@example.com");
}

#[tokio::test]
async fn moves_flags_and_deletes_twenty_to_a_batch() {
    let done: Vec<String> = (0..20).map(|at| format!(r#"{{"id":"{at}","status":204}}"#)).collect();
    let done: &'static str = Box::leak(format!(r#"{{"responses":[{}]}}"#, done.join(",")).into_boxed_str());
    let (base, seen) = graph(vec![("POST", "/v1.0/$batch", 200, done)]).await;
    let mut outlook = backend(&base);
    let ids: Vec<String> = (0..21).map(|at| format!("m{at}")).collect();
    outlook.move_to("f-inbox", &ids, "f-archive").await.unwrap();
    outlook.set_flagged("f-archive", &ids[..1], true).await.unwrap();
    outlook.delete("f-trash", &ids[..1]).await.unwrap();
    let bodies: Vec<serde_json::Value> =
        seen.lock().unwrap().iter().map(|seen| serde_json::from_str(&seen.body).unwrap()).collect();
    let sizes: Vec<usize> = bodies.iter().map(|body| body["requests"].as_array().unwrap().len()).collect();
    assert_eq!(sizes, [20, 1, 1, 1]);
    let first = r#"{"id":"0","method":"POST","url":"/me/messages/m0/move",
        "body":{"destinationId":"f-archive"},"headers":{"Content-Type":"application/json"}}"#;
    assert_eq!(bodies[0]["requests"][0], serde_json::from_str::<serde_json::Value>(first).unwrap());
    assert_eq!(bodies[1]["requests"][0]["url"], "/me/messages/m20/move");
    assert_eq!(bodies[2]["requests"][0]["body"]["flag"]["flagStatus"], "flagged");
    assert_eq!(bodies[3]["requests"][0]["method"], "DELETE");

    let gone = r#"{"responses":[{"id":"0","status":404,"body":{"error":{"message":"Not found in the store."}}}]}"#;
    let (base, _) = graph(vec![("POST", "/v1.0/$batch", 200, gone)]).await;
    let refused = backend(&base).move_to("f-inbox", &ids[..1], "f-archive").await.unwrap_err();
    assert_eq!(refused.to_string(), "Microsoft Graph: Not found in the store.");
}

#[tokio::test]
async fn saves_only_the_changes_over_the_version_read() {
    let (base, seen) = graph(vec![
        ("PATCH", "/me/events/stale", 412, r#"{"error":{"code":"ErrorIrresolvableConflict","message":"changed"}}"#),
        ("PATCH", "/me/events/e2", 200, "{}"),
        ("POST", "/me/calendars/c1/events", 201, r#"{"id":"e9"}"#),
        ("DELETE", "/me/events/e2", 204, ""),
    ])
    .await;
    let mut graph = backend(&base);
    let day = Local.with_ymd_and_hms(2026, 12, 3, 0, 0, 0).unwrap().timestamp();
    let before = CalendarEvent {
        id: "e2".into(),
        calendar: "c1".into(),
        title: "Holiday".into(),
        notes: "Off".into(),
        start: day,
        end: day + 86_400,
        all_day: true,
        version: r#"W/"v2""#.into(),
        ..CalendarEvent::default()
    };
    let after = CalendarEvent { title: "Day off".into(), ..before.clone() };
    graph.save_event(Some(&before), &after, false).await.unwrap();
    graph.save_event(None, &after, false).await.unwrap();
    graph.delete_event(&after, false).await.unwrap();
    let stale = CalendarEvent { id: "stale".into(), ..before.clone() };
    let late = CalendarEvent { title: "Day off".into(), ..stale.clone() };
    assert_eq!(graph.save_event(Some(&stale), &late, false).await, Err(changed_elsewhere()));
    graph.delete_event(&CalendarEvent { id: "gone".into(), ..after.clone() }, false).await.unwrap();

    let seen = seen.lock().unwrap();
    let patch = seen.iter().find(|s| s.method == "PATCH" && s.target.ends_with("/e2")).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&patch.body).unwrap(), json!({ "subject": "Day off" }));
    assert!(patch.head.to_lowercase().contains(r#"if-match: w/"v2""#), "{}", patch.head);
    let post = seen.iter().find(|s| s.method == "POST").unwrap();
    let body: serde_json::Value = serde_json::from_str(&post.body).unwrap();
    assert_eq!((&body["subject"], &body["isAllDay"], &body["notes"]), (&json!("Day off"), &json!(true), &json!(null)));
    assert_eq!(
        (&body["start"]["dateTime"], &body["end"]["dateTime"]),
        (&json!("2026-12-03T00:00:00"), &json!("2026-12-04T00:00:00"))
    );
    assert_eq!(body["body"]["content"], "Off");
    assert!(!post.head.to_lowercase().contains("if-match"), "{}", post.head);
}

#[tokio::test]
async fn changes_whole_series_and_moves_by_copying() {
    let master = r#"{"@odata.etag":"W/\"m\"","id":"m1","start":{"dateTime":"2026-11-02T08:30:00.0000000","timeZone":"UTC"},
        "isAllDay":false,"recurrence":{"pattern":{"type":"weekly","interval":1,"daysOfWeek":["monday"]},
        "range":{"type":"noEnd","startDate":"2026-11-02","recurrenceTimeZone":"W. Europe Standard Time"}}}"#;
    let (base, seen) = graph(vec![
        ("GET", "/me/events/o1?", 200, r#"{"seriesMasterId":"m1"}"#),
        ("GET", "/me/events/m1?", 200, master),
        ("PATCH", "/me/events/m1", 200, "{}"),
        ("DELETE", "/me/events/m1", 204, ""),
        ("DELETE", "/me/events/o1", 204, ""),
        ("PATCH", "/me/events/e5", 200, "{}"),
        ("GET", "/me/events/e5?", 200, r#"{"@odata.etag":"x","id":"e5","subject":"Moved","isAllDay":false}"#),
        ("POST", "/me/calendars/c2/events", 201, r#"{"id":"e6"}"#),
        ("DELETE", "/me/events/e5", 204, ""),
        ("POST", "/me/calendars/c1/events", 201, r#"{"id":"e7"}"#),
    ])
    .await;
    let mut graph = backend(&base);
    let start = Local.with_ymd_and_hms(2026, 11, 23, 9, 30, 0).unwrap().timestamp();
    let monday = CalendarEvent {
        id: "o1".into(),
        calendar: "c1".into(),
        title: "Stand-up".into(),
        start,
        end: start + 900,
        repeat: Repeat::Other,
        version: "o".into(),
        ..CalendarEvent::default()
    };
    let later = CalendarEvent { start: start + 3600, end: start + 4500, ..monday.clone() };
    graph.save_event(Some(&monday), &later, true).await.unwrap();
    graph.delete_event(&monday, true).await.unwrap();
    graph.delete_event(&monday, false).await.unwrap();
    let single = CalendarEvent { id: "e5".into(), repeat: Repeat::Never, ..monday.clone() };
    let moved = CalendarEvent { calendar: "c2".into(), title: "Moved".into(), ..single.clone() };
    graph.save_event(Some(&single), &moved, false).await.unwrap();
    let thursday = Local.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap().timestamp();
    let gym = CalendarEvent { start: thursday, end: thursday + 3600, repeat: Repeat::Weekly, ..single };
    graph.save_event(None, &gym, false).await.unwrap();

    let seen = seen.lock().unwrap();
    let asked: Vec<String> =
        seen.iter().map(|s| format!("{} {}", s.method, s.target.split('?').next().unwrap())).collect();
    assert_eq!(
        asked,
        [
            "GET /v1.0/me/events/o1",
            "GET /v1.0/me/events/m1",
            "PATCH /v1.0/me/events/m1",
            "GET /v1.0/me/events/o1",
            "GET /v1.0/me/events/m1",
            "DELETE /v1.0/me/events/m1",
            "DELETE /v1.0/me/events/o1",
            "PATCH /v1.0/me/events/e5",
            "GET /v1.0/me/events/e5",
            "POST /v1.0/me/calendars/c2/events",
            "DELETE /v1.0/me/events/e5",
            "POST /v1.0/me/calendars/c1/events",
        ]
    );
    let body = |at: usize| serde_json::from_str::<serde_json::Value>(&seen[at].body).unwrap();
    // The series' own start moves by the hour; its rule keeps its pattern from that day.
    let first = chrono::Utc.with_ymd_and_hms(2026, 11, 2, 8, 30, 0).unwrap().timestamp();
    let shown = Local.timestamp_opt(first + 3600, 0).unwrap().naive_local().format("%Y-%m-%dT%H:%M:%S").to_string();
    let patch = body(2);
    assert_eq!(patch["start"]["dateTime"], json!(shown), "{patch}");
    assert_eq!(patch["recurrence"]["pattern"]["daysOfWeek"], json!(["monday"]));
    assert_eq!(patch["recurrence"]["range"]["recurrenceTimeZone"], "W. Europe Standard Time");
    assert!(seen[2].head.to_lowercase().contains(r#"if-match: w/"m""#), "{}", seen[2].head);
    assert!(seen[6].head.to_lowercase().contains("if-match: o"), "{}", seen[6].head);
    assert_eq!(body(9), json!({ "subject": "Moved", "isAllDay": false }));
    let gym = body(11);
    assert_eq!(gym["recurrence"]["pattern"]["daysOfWeek"], json!(["thursday"]));
    assert_eq!(gym["recurrence"]["range"]["startDate"], "2026-12-03");
}

#[tokio::test]
async fn makes_renames_moves_deletes_and_empties_folders() {
    let page = r#"{"value":[{"id":"m1"},{"id":"m2"}]}"#;
    let gone = r#"{"responses":[{"id":"0","status":204},{"id":"1","status":204}]}"#;
    let (base, seen) = graph(vec![
        ("POST", "/v1.0/$batch", 200, gone),
        ("GET", "/me/mailFolders/f-trash/messages", 200, page),
        ("POST", "/me/mailFolders", 201, r#"{"id":"new"}"#),
        ("PATCH", "/me/mailFolders/f1", 200, "{}"),
        ("DELETE", "/me/mailFolders/f1", 204, ""),
    ])
    .await;
    let mut outlook = backend(&base);
    let changes = [
        FolderChange::Create { parent: None, name: "Clients".into() },
        FolderChange::Create { parent: Some("f-inbox".into()), name: "Képek".into() },
        FolderChange::Rename { id: "f1".into(), name: "News".into() },
        FolderChange::Move { id: "f1".into(), parent: None },
        FolderChange::Delete { id: "f1".into() },
        FolderChange::Empty { id: "f-trash".into() },
    ];
    for change in &changes {
        MailBackend::change_folder(&mut outlook, change).await.unwrap();
    }
    let seen = seen.lock().unwrap();
    let body = |s: &Seen| if s.target.contains("$batch") { String::new() } else { s.body.clone() };
    let asked: Vec<String> =
        seen.iter().map(|s| format!("{} {} {}", s.method, s.target.split('?').next().unwrap(), body(s))).collect();
    assert_eq!(
        asked,
        [
            r#"POST /v1.0/me/mailFolders {"displayName":"Clients"}"#,
            r#"POST /v1.0/me/mailFolders/f-inbox/childFolders {"displayName":"Képek"}"#,
            r#"PATCH /v1.0/me/mailFolders/f1 {"displayName":"News"}"#,
            r#"POST /v1.0/me/mailFolders/f1/move {"destinationId":"msgfolderroot"}"#,
            "DELETE /v1.0/me/mailFolders/f1 ",
            "GET /v1.0/me/mailFolders/f-trash/messages ",
            "POST /v1.0/$batch ",
        ]
    );
    // Key order depends on serde_json's preserve_order, which the workspace may turn on.
    let batch: serde_json::Value = serde_json::from_str(&seen[6].body).unwrap();
    let delete = |id: &str, message: &str| json!({"id": id, "method": "POST", "url": format!("/me/messages/{message}/permanentDelete")});
    assert_eq!(batch, json!({"requests": [delete("0", "m1"), delete("1", "m2")]}));
    assert!(seen[5].target.contains("%24top=1000"));
}

#[tokio::test]
async fn searches_the_whole_mailbox_page_by_page() {
    let (base, _) = graph(vec![
        (
            "GET",
            "skip=1",
            200,
            r#"{"value":[{"id":"m3","receivedDateTime":"2026-10-01T00:00:00Z","parentFolderId":"f-inbox"}]}"#,
        ),
        (
            "GET",
            "/me/messages?",
            200,
            r#"{"value":[
                {"id":"m1","receivedDateTime":"2026-12-01T00:00:00Z","parentFolderId":"f-inbox"},
                {"id":"m2","receivedDateTime":"2026-11-01T00:00:00Z","parentFolderId":"f-trash"}],
                "@odata.nextLink":"{base}/me/messages?skip=1"}"#,
        ),
    ])
    .await;
    let mut graph = backend(&base);
    let folders = ["f-inbox", "f-sent"].map(str::to_string);
    let mut answers = Vec::new();
    let mut take = |some: Vec<(String, Vec<sm_core::MessageSummary>)>| {
        let ids = |list: Vec<sm_core::MessageSummary>| list.into_iter().map(|message| message.id).collect::<Vec<_>>();
        answers.push(some.into_iter().map(|(folder, list)| (folder, ids(list))).collect::<Vec<_>>());
        true
    };
    graph.search_folders(&folders, "plan", 200, &mut take).await.unwrap();
    let inbox = |ids: &[&str]| ("f-inbox".to_string(), ids.iter().map(|id| id.to_string()).collect::<Vec<_>>());
    assert_eq!(answers[0], [inbox(&["m1"])]);
    assert_eq!(answers.last().unwrap()[..], [inbox(&["m1", "m3"]), ("f-sent".into(), Vec::new())]);
}

#[tokio::test]
async fn tells_how_an_invitation_stands() {
    let accepted = r#"{"id":"m1","event":{"id":"e1","responseStatus":{"response":"accepted","time":"2026-12-16T07:47:00Z"},
        "attendees":[{"status":{"response":"none","time":"0001-01-01T00:00:00Z"},"emailAddress":{"name":"Bob","address":"bob@x"}}]}}"#;
    let waiting =
        r#"{"value":[{"id":"e2","responseStatus":{"response":"notResponded","time":"0001-01-01T00:00:00Z"}}]}"#;
    let (base, seen) = graph(vec![
        ("GET", "/me/messages/m1?", 200, accepted),
        ("GET", "/me/messages/m2?", 200, r#"{"id":"m2"}"#),
        ("GET", "/me/events?", 200, waiting),
    ])
    .await;
    let mut graph = backend(&base);
    let me = Mailbox { name: String::new(), address: "me@x".into() };
    let text = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let standing = graph.standing(text, "m1", &me).await.unwrap().unwrap();
    assert_eq!((standing.answer, standing.at), (Reply::Accepted, Some(1_797_407_220)));
    assert_eq!((standing.attendees[0].mailbox.name.as_str(), standing.attendees[0].reply), ("Bob", Reply::Waiting));
    // Its event not beside the mail: found by UID.
    let standing = graph.standing(text, "m2", &me).await.unwrap().unwrap();
    assert_eq!((standing.answer, standing.at), (Reply::Waiting, None));
    assert!(seen.lock().unwrap().last().unwrap().target.contains("iCalUId"));
}

#[tokio::test]
async fn tells_the_folders_sizes() {
    let sizes = r#"{"responses":[
        {"id":"1","status":404,"body":{"error":{"code":"ErrorItemNotFound"}}},
        {"id":"0","status":200,"body":{"id":"f1","singleValueExtendedProperties":[{"id":"Long 0xe08","value":"4096"}]}}]}"#;
    let (base, seen) = graph(vec![("POST", "/v1.0/$batch", 200, sizes)]).await;
    let storage = backend(&base).storage(&["f1".into(), "gone".into()]).await.unwrap();
    assert_eq!((storage.used, storage.folders), (None, vec![("f1".to_string(), 4096)]));
    assert!(seen.lock().unwrap()[0].body.contains("Long%200x0E08"));
}

#[tokio::test]
async fn keeps_the_categories_in_outlooks_list() {
    let list = r#"{"value":[{"id":"c1","displayName":"Work","color":"preset1"},{"id":"c2","displayName":"Plain","color":"none"}]}"#;
    let routes = vec![
        ("GET", "/me/outlook/masterCategories", 200, list),
        ("PATCH", "/me/outlook/masterCategories/c1", 200, "{}"),
        ("POST", "/me/outlook/masterCategories", 201, "{}"),
        ("DELETE", "/me/outlook/masterCategories/c2", 204, ""),
    ];
    let (base, seen) = graph(routes).await;
    let mut mail = backend(&base);
    let named = |name: &str, color| sm_core::Category { name: name.into(), color };
    assert_eq!(mail.categories().await.unwrap(), Some(vec![named("Work", Some(1)), named("Plain", None)]));
    mail.save_category(&named("work", Some(7))).await.unwrap();
    mail.save_category(&named("Trip", Some(3))).await.unwrap();
    mail.delete_category("Plain").await.unwrap();
    let seen = seen.lock().unwrap();
    let sent = |method: &str| seen.iter().find(|asked| asked.method == method).unwrap().body.clone();
    let json = |method: &str| serde_json::from_str::<serde_json::Value>(&sent(method)).unwrap();
    assert_eq!(json("PATCH"), serde_json::json!({ "color": "preset7" }));
    assert_eq!(json("POST"), serde_json::json!({ "displayName": "Trip", "color": "preset3" }));
    assert_eq!(sent("DELETE"), "");
}
