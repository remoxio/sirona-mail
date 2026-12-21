use sm_core::{CalendarBackend, CalendarEvent, ContactBackend, Error, changed_elsewhere};
use sm_dav::{DavBackend, DavSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const AUTH: &str = "authorization: basic ywrhonnly3jlda==";
const BEARER: &str = "authorization: bearer tok";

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
