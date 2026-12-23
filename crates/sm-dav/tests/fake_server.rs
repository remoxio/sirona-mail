use sm_core::{CalendarBackend, CalendarEvent, ContactBackend, Error, changed_elsewhere};
use sm_dav::{DavBackend, DavSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const AUTH: &str = "authorization: basic ywrhonnly3jlda==";
const BEARER: &str = "authorization: bearer tok";
const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:weekly\r\nDTSTAMP:20261101T000000Z\r\n\
DTSTART:20261216T090000\r\nDTEND:20261216T100000\r\nRRULE:FREQ=WEEKLY\r\nSEQUENCE:0\r\nSUMMARY:Weekly\r\n\
ORGANIZER:mailto:boss@example.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn multistatus(responses: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:r="urn:ietf:params:xml:ns:carddav">{responses}</d:multistatus>"#
    )
}

fn found(href: &str, props: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn route(port: u16, request: &str) -> (&'static str, String) {
    let line = request.lines().next().unwrap_or_default();
    let lower = request.to_lowercase();
    if lower.contains("authorization: bearer narrow") {
        return (
            "403 Forbidden\r\nContent-Type: application/json",
            r#"{"error":{"message":"Request had insufficient authentication scopes."}}"#.into(),
        );
    }
    if !lower.contains(AUTH) && !lower.contains(BEARER) {
        return ("401 Unauthorized", String::new());
    }
    let event = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTAMP:20261101T000000Z\r\n\
DTSTART:20261201T090000Z\r\nDTEND:20261201T100000Z\r\nSUMMARY:Review &amp; plan\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Nina Kovács\r\nEMAIL:nina@example.com\r\nEND:VCARD\r\n";
    let body = match line.split(' ').take(2).collect::<Vec<_>>()[..] {
        ["PROPFIND", "/"] => return ("301 Moved Permanently\r\nLocation: /dav/", String::new()),
        ["PROPFIND", "/away/"] => return ("301 Moved Permanently\r\nLocation: http://localhost/dav/", String::new()),
        ["PROPFIND", "/dav/"] => {
            found("/dav/", "<d:current-user-principal><d:href>/dav/me/</d:href></d:current-user-principal>")
        }
        ["PROPFIND", "/dav/me/"] if lower.contains("calendar-home-set") => found(
            "/dav/me/",
            &format!("<c:calendar-home-set><d:href>http://127.0.0.1:{port}/dav/cal/</d:href></c:calendar-home-set>"),
        ),
        ["PROPFIND", "/dav/me/"] => {
            found("/dav/me/", "<r:addressbook-home-set><d:href>/dav/book/</d:href></r:addressbook-home-set>")
        }
        ["PROPFIND", "/dav/cal/"] => found(
            "/dav/cal/work/",
            "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Work</d:displayname>",
        ),
        ["REPORT", "/dav/cal/work/"] if lower.contains("text-match") && lower.contains(">weekly<") => found(
            "/dav/cal/work/w.ics",
            &format!("<d:getetag>\"7\"</d:getetag><c:calendar-data>{WEEKLY}</c:calendar-data>"),
        ),
        ["DELETE", "/dav/cal/work/w.ics"] => return ("400 Bad Request", String::new()),
        ["GET", "/dav/cal/work/w.ics"] => return ("200 OK", WEEKLY.to_string()),
        ["PUT", "/dav/cal/work/w.ics"] if lower.contains("if-match: \"7\"") => {
            let one_skipped = request.contains("EXDATE") && request.contains("RRULE");
            let moved_and_accepted =
                request.contains("DTSTART:20261230T140000") && request.contains("PARTSTAT=ACCEPTED");
            return match one_skipped || moved_and_accepted {
                true => ("204 No Content", String::new()),
                false => ("400 Bad Request", String::new()),
            };
        }
        ["REPORT", "/dav/cal/work/"] if lower.contains("calendar-query") => {
            found("/dav/cal/work/a.ics", "<d:getetag>1</d:getetag>")
        }
        ["REPORT", "/dav/cal/work/"] if lower.contains("<d:href>/dav/cal/work/a.ics</d:href>") => found(
            "/dav/cal/work/a.ics",
            &format!("<d:getetag>\"1\"</d:getetag><c:calendar-data>{event}</c:calendar-data>"),
        ),
        ["GET", "/dav/cal/work/a.ics"] => return ("200 OK", event.replace("&amp;", "&")),
        ["PUT" | "DELETE", "/dav/cal/work/a.ics"] if !lower.contains("if-match: \"1\"") => {
            return ("412 Precondition Failed", String::new());
        }
        ["PUT", "/dav/cal/work/a.ics"] if request.contains("SUMMARY:Review\r\n") && request.contains("UID:a\r\n") => {
            return ("204 No Content", String::new());
        }
        ["PUT", path] if path.starts_with("/dav/cal/work/") && lower.contains("if-none-match: *") => {
            return match request.contains("SUMMARY:Lunch\r\n") {
                true => ("201 Created", String::new()),
                false => ("400 Bad Request", String::new()),
            };
        }
        ["DELETE", "/dav/cal/work/a.ics"] => return ("204 No Content", String::new()),
        ["PUT", "/dav/cal/home/a.ics"]
            if lower.contains("if-none-match: *") && request.contains("SUMMARY:Review\r\n") =>
        {
            return ("201 Created", String::new());
        }
        ["PROPFIND", "/dav/book/"] => {
            found("/dav/book/all/", "<d:resourcetype><d:collection/><r:addressbook/></d:resourcetype>")
        }
        ["PROPFIND", "/dav/book/all/"] => {
            found("/dav/book/all/", "") + &found("/dav/book/all/nina.vcf", "<d:getetag>2</d:getetag>")
        }
        ["REPORT", "/dav/book/all/"] if lower.contains("<d:href>/dav/book/all/nina.vcf</d:href>") => {
            found("/dav/book/all/nina.vcf", &format!("<r:address-data>{card}</r:address-data>"))
        }
        _ => return ("404 Not Found", String::new()),
    };
    ("207 Multi-Status", multistatus(&body))
}

async fn serve(mut stream: TcpStream, port: u16) {
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let read = stream.read(&mut chunk).await.unwrap();
        request.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&request).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text
                .to_lowercase()
                .split("content-length: ")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next()?.parse().ok())
                .unwrap_or(0);
            if request.len() >= end + 4 + length || read == 0 {
                let (status, body) = route(port, &text);
                let response =
                    format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(response.as_bytes()).await.unwrap();
                return;
            }
        }
    }
}

fn backend(port: u16, username: &str, password: &str) -> DavBackend {
    let mut backend = DavBackend::new(DavSettings {
        url: format!("http://127.0.0.1:{port}/"),
        username: username.into(),
        oauth: false,
    });
    backend.set_secret(password.into());
    backend
}

#[tokio::test]
async fn discovers_and_reads_calendars_and_contacts() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(stream, port));
        }
    });

    let refused = backend(port, "ada", "wrong").calendars().await;
    assert_eq!(refused, Err(Error::Auth(Some("127.0.0.1 did not accept the user name or password".into()))));
    assert_eq!(
        DavBackend::new(DavSettings { url: "http://x/".into(), username: "ada".into(), oauth: false }).contacts().await,
        Err(Error::Auth(None))
    );

    let mut calendars = backend(port, "ada", "secret");
    let found = calendars.calendars().await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].id.clone(), found[0].name.as_str()),
        (format!("http://127.0.0.1:{port}/dav/cal/work/"), "Work")
    );
    let events = calendars.events(&found[0].id, 1_795_996_800, 1_796_601_600).await.unwrap();
    assert_eq!(
        events.iter().map(|event| (event.title.as_str(), event.end - event.start)).collect::<Vec<_>>(),
        [("Review & plan", 3600)]
    );

    let mut event = events[0].clone();
    assert_eq!((event.version.as_str(), found[0].writable), ("\"1\"", true));
    event.title = "Review".into();
    calendars.save_event(Some(&events[0]), &event, false).await.unwrap();
    calendars.delete_event(&event, false).await.unwrap();
    // Moved: into the other calendar under its own name, then out of this one.
    let home = CalendarEvent { calendar: format!("http://127.0.0.1:{port}/dav/cal/home"), ..event.clone() };
    calendars.save_event(Some(&events[0]), &home, false).await.unwrap();
    let stale = CalendarEvent { version: "\"0\"".into(), ..event.clone() };
    assert_eq!(calendars.save_event(Some(&stale), &stale, false).await, Err(changed_elsewhere()));
    assert_eq!(calendars.delete_event(&stale, false).await, Err(changed_elsewhere()));
    let gone = CalendarEvent { id: format!("http://127.0.0.1:{port}/dav/cal/gone.ics"), ..event.clone() };
    assert_eq!(calendars.save_event(Some(&gone), &gone, false).await, Err(changed_elsewhere()));
    calendars.delete_event(&gone, true).await.unwrap();
    let lunch = CalendarEvent { id: String::new(), version: String::new(), title: "Lunch".into(), ..event };
    calendars.save_event(None, &lunch, false).await.unwrap();

    let contacts = backend(port, "ada", "secret").contacts().await.unwrap();
    assert_eq!(contacts.iter().map(|contact| contact.name.as_str()).collect::<Vec<_>>(), ["Nina Kovács"]);
    assert_eq!(contacts[0].id, format!("http://127.0.0.1:{port}/dav/book/all/nina.vcf"));

    let signed = |path: &str, token: &str| {
        let mut backend = DavBackend::new(DavSettings {
            url: format!("http://127.0.0.1:{port}{path}"),
            username: String::new(),
            oauth: true,
        });
        backend.set_secret(token.into());
        backend
    };
    assert_eq!(signed("/", "tok").contacts().await.unwrap(), contacts);
    assert_eq!(signed("/dav/me/", "tok").calendars().await.unwrap(), found);
    assert_eq!(
        signed("/dav/cal/", "tok").calendars().await,
        Err(Error::Other(format!("http://127.0.0.1:{port}/dav/cal/ has no calendar-home-set")))
    );
    assert_eq!(
        signed("/", "old").contacts().await,
        Err(Error::Auth(Some("127.0.0.1 did not accept the sign-in".into())))
    );
    assert_eq!(
        signed("/", "narrow").calendars().await,
        Err(Error::Auth(Some("127.0.0.1 needs more access. Sign in again and allow calendar and contacts.".into())))
    );
    assert_eq!(
        signed("/away/", "tok").calendars().await,
        Err(Error::Other("refusing to send the sign-in to another server: http://localhost/dav/".into()))
    );
}

#[tokio::test]
async fn answers_invitations_already_in_the_calendar() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(stream, port));
        }
    });
    let me = sm_core::Mailbox { name: String::new(), address: "ada@example.com".into() };
    let mut calendars = backend(port, "ada", "secret");
    // One cancelled week leaves the series, not deletes it.
    let cancel = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:test\r\nMETHOD:CANCEL\r\nBEGIN:VEVENT\r\nUID:weekly\r\n\
DTSTAMP:20261201T000000Z\r\nRECURRENCE-ID:20261230T090000\r\nDTSTART:20261230T090000\r\nDTEND:20261230T100000\r\n\
SEQUENCE:1\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert_eq!(calendars.answer_invitation(cancel, None, &me).await, Ok(false));
    // A moved series replaces the stored copy, and the organizer is told by mail.
    let moved = WEEKLY
        .replace("PRODID:test\r\n", "PRODID:test\r\nMETHOD:REQUEST\r\n")
        .replace("DTSTART:20261216T090000\r\nDTEND:20261216T100000", "DTSTART:20261230T140000\r\nDTEND:20261230T150000")
        .replace("SEQUENCE:0", "SEQUENCE:2");
    assert_eq!(calendars.answer_invitation(&moved, Some(sm_core::Reply::Accepted), &me).await, Ok(true));
    // One week dropped from a series with people in it: they get the series again without it.
    let week = chrono::NaiveDate::from_ymd_opt(2026, 12, 23).unwrap().and_hms_opt(9, 0, 0).unwrap();
    let start = week.and_local_timezone(chrono::Local).unwrap().timestamp();
    let attendee = sm_core::Attendee { mailbox: me.clone(), reply: sm_core::Reply::Waiting };
    let dropped = CalendarEvent {
        id: format!("http://127.0.0.1:{port}/dav/cal/work/w.ics"),
        version: "\"7\"".into(),
        start,
        end: start + 3600,
        repeat: sm_core::Repeat::Weekly,
        attendees: vec![attendee],
        ..CalendarEvent::default()
    };
    calendars.take_invitation();
    calendars.delete_event(&dropped, false).await.unwrap();
    let update = calendars.take_invitation().unwrap_or_default();
    assert!(["METHOD:REQUEST", "EXDATE", "SEQUENCE:1"].iter().all(|part| update.contains(part)), "{update}");
}
