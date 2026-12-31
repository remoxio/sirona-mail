use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sm_core::{
    CalendarBackend, CalendarEvent, ContactBackend, Error, FolderRole, MailBackend, Mailbox, Outgoing, Reply, ShowAs,
};
use sm_ews::{EwsBackend, EwsSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const RAW: &str = "From: Ada <ada@example.com>\r\nSubject: Plan\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nThe plan.\r\n--b\r\nContent-Type: application/pdf; name=plan.pdf\r\nContent-Disposition: attachment; filename=plan.pdf\r\n\r\n%PDF\r\n--b--\r\n";

async fn request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let (mut bytes, mut chunk) = (Vec::new(), [0; 65536]);
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&bytes[..end]).to_string();
        let length = head
            .lines()
            .find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|value| value.trim().to_string()))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        if bytes.len() >= end + 4 + length {
            let target = head.split_whitespace().nth(1)?.to_string();
            return Some((head, target, String::from_utf8_lossy(&bytes[end + 4..]).to_string()));
        }
    }
}

fn envelope(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/">
  <s:Header><h:ServerVersionInfo MajorVersion="15" MinorVersion="1" MajorBuildNumber="2507" MinorBuildNumber="6" xmlns:h="http://schemas.microsoft.com/exchange/services/2006/types"/></s:Header>
  <s:Body xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema">
    {body}
  </s:Body>
</s:Envelope>"#
    )
}

const NS: &str = r#"xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages" xmlns:t="http://schemas.microsoft.com/exchange/services/2006/types""#;

fn get_folder() -> String {
    let ok = |id: &str| {
        format!(
            r#"<m:GetFolderResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Folders><t:Folder><t:FolderId Id="{id}" ChangeKey="AQ"/></t:Folder></m:Folders></m:GetFolderResponseMessage>"#
        )
    };
    let missing = r#"<m:GetFolderResponseMessage ResponseClass="Error"><m:MessageText>The specified folder could not be found in the store.</m:MessageText><m:ResponseCode>ErrorFolderNotFound</m:ResponseCode><m:DescriptiveLinkKey>0</m:DescriptiveLinkKey></m:GetFolderResponseMessage>"#;
    let messages: String = ["root", "inbox", "drafts", "sent", "trash", "junk"].map(ok).concat();
    format!(
        r#"<m:GetFolderResponse {NS}><m:ResponseMessages>{messages}{missing}</m:ResponseMessages></m:GetFolderResponse>"#
    )
}

fn folder(kind: &str, id: &str, parent: &str, class: &str, name: &str, unread: u32, total: u32) -> String {
    format!(
        r#"<t:{kind}><t:FolderId Id="{id}" ChangeKey="AQ"/><t:ParentFolderId Id="{parent}" ChangeKey="AQ"/><t:FolderClass>{class}</t:FolderClass><t:DisplayName>{name}</t:DisplayName><t:TotalCount>{total}</t:TotalCount><t:ChildFolderCount>0</t:ChildFolderCount><t:UnreadCount>{unread}</t:UnreadCount></t:{kind}>"#
    )
}

fn find_folder() -> String {
    let folders = [
        folder("Folder", "inbox", "root", "IPF.Note", "Inbox", 1, 3),
        folder("Folder", "drafts", "root", "IPF.Note", "Drafts", 0, 0),
        folder("Folder", "sent", "root", "IPF.Note", "Sent Items", 0, 7),
        folder("Folder", "trash", "root", "IPF.Note", "Deleted Items", 0, 0),
        folder("Folder", "junk", "root", "IPF.Note", "Junk Email", 0, 0),
        folder("Folder", "work", "root", "IPF.Note", "Work", 0, 2),
        folder("Folder", "plans", "work", "IPF.Note", "Plans", 0, 1),
        folder("CalendarFolder", "cal", "root", "IPF.Appointment", "Calendar", 0, 0),
        folder("ContactsFolder", "con", "root", "IPF.Contact", "Contacts", 0, 0),
    ]
    .concat();
    format!(
        r#"<m:FindFolderResponse {NS}><m:ResponseMessages><m:FindFolderResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder TotalItemsInView="9" IncludesLastItemInRange="true"><t:Folders>{folders}</t:Folders></m:RootFolder></m:FindFolderResponseMessage></m:ResponseMessages></m:FindFolderResponse>"#
    )
}

fn found_items(items: &str) -> String {
    format!(
        r#"<m:FindItemResponse {NS}><m:ResponseMessages><m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IndexedPagingOffset="1" TotalItemsInView="1" IncludesLastItemInRange="true"><t:Items>{items}</t:Items></m:RootFolder></m:FindItemResponseMessage></m:ResponseMessages></m:FindItemResponse>"#
    )
}

fn got_items(items: &str) -> String {
    format!(
        r#"<m:GetItemResponse {NS}><m:ResponseMessages><m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{items}</m:Items></m:GetItemResponseMessage></m:ResponseMessages></m:GetItemResponse>"#
    )
}

fn plain(operation: &str, items: &str) -> String {
    format!(
        r#"<m:{operation}Response {NS}><m:ResponseMessages><m:{operation}ResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode>{items}</m:{operation}ResponseMessage></m:ResponseMessages></m:{operation}Response>"#
    )
}

fn answer(body: &str) -> String {
    let message = r#"<t:Message><t:ItemId Id="m1" ChangeKey="CQ"/><t:Subject>Plan</t:Subject><t:DateTimeReceived>2026-12-22T10:00:00Z</t:DateTimeReceived><t:HasAttachments>true</t:HasAttachments><t:Preview>The plan.</t:Preview><t:ConversationId Id="c1"/><t:Flag><t:FlagStatus>NotFlagged</t:FlagStatus></t:Flag><t:IsRead>false</t:IsRead><t:From><t:Mailbox><t:Name>Ada</t:Name><t:EmailAddress>Ada@example.com</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox></t:From></t:Message>"#;
    let event = r#"<t:CalendarItem><t:ItemId Id="e1" ChangeKey="DwAA"/><t:Subject>Review</t:Subject><t:Sensitivity>Normal</t:Sensitivity><t:Body BodyType="Text">Join https://meet.jit.si/SironaMail-1</t:Body><t:ReminderIsSet>true</t:ReminderIsSet><t:ReminderMinutesBeforeStart>15</t:ReminderMinutesBeforeStart><t:Start>2026-12-22T09:00:00Z</t:Start><t:End>2026-12-22T10:00:00Z</t:End><t:IsAllDayEvent>false</t:IsAllDayEvent><t:LegacyFreeBusyStatus>Tentative</t:LegacyFreeBusyStatus><t:Location>Room 4</t:Location><t:IsCancelled>false</t:IsCancelled><t:CalendarItemType>Single</t:CalendarItemType><t:Organizer><t:Mailbox><t:Name>Ada</t:Name><t:EmailAddress>ada@example.com</t:EmailAddress></t:Mailbox></t:Organizer><t:RequiredAttendees><t:Attendee><t:Mailbox><t:Name>Bob</t:Name><t:EmailAddress>bob@example.com</t:EmailAddress></t:Mailbox><t:ResponseType>Accept</t:ResponseType></t:Attendee></t:RequiredAttendees></t:CalendarItem>"#;
    let contact = r#"<t:Contact><t:ItemId Id="p1" ChangeKey="EQ"/><t:DisplayName>Ada Weber</t:DisplayName><t:CompanyName>Example</t:CompanyName><t:EmailAddresses><t:Entry Key="EmailAddress1">ada@example.com</t:Entry><t:Entry Key="EmailAddress2">SMTP:ada.w@example.com</t:Entry></t:EmailAddresses><t:PhoneNumbers><t:Entry Key="MobilePhone">+36 1 234</t:Entry></t:PhoneNumbers></t:Contact><t:DistributionList><t:ItemId Id="g1"/><t:DisplayName>Team</t:DisplayName></t:DistributionList>"#;
    if body.contains("<m:GetFolder>") {
        get_folder()
    } else if body.contains("<m:FindFolder") {
        find_folder()
    } else if body.contains("<m:CalendarView") || body.contains(r#"PropertyId="35""#) {
        found_items(r#"<t:CalendarItem><t:ItemId Id="e1" ChangeKey="DwAA"/></t:CalendarItem>"#)
    } else if body.contains("<m:FindItem") && body.contains(r#"Id="contacts""#) {
        // As grommunio and Exchange list them: without the addresses.
        found_items(
            r#"<t:Contact><t:ItemId Id="p1" ChangeKey="EQ"/><t:DisplayName>Ada Weber</t:DisplayName></t:Contact><t:DistributionList><t:ItemId Id="g1"/><t:DisplayName>Team</t:DisplayName></t:DistributionList>"#,
        )
    } else if body.contains("<m:GetItem>") && body.contains("AllProperties") {
        got_items(contact)
    } else if body.contains("<m:FindItem") && body.contains("<m:QueryString>") {
        // A refused folder beside two others.
        let one = found_items(message);
        let refused = r#"<m:FindItemResponseMessage ResponseClass="Error"><m:MessageText>No</m:MessageText><m:ResponseCode>ErrorFolderNotFound</m:ResponseCode></m:FindItemResponseMessage>"#;
        let (start, end) = one.split_at(one.find("<m:FindItemResponseMessage").unwrap());
        let (answer, end) = end.split_at(end.find("</m:ResponseMessages>").unwrap());
        let empty = answer.replace(message, "");
        match body.matches("<t:FolderId").count() {
            1 => one,
            _ => format!("{start}{answer}{refused}{empty}{end}"),
        }
    } else if body.contains("<m:FindItem") {
        found_items(message)
    } else if body.contains("<t:IncludeMimeContent>true") {
        let mime = STANDARD.encode(RAW);
        got_items(&format!(
            r#"<t:Message><t:MimeContent CharacterSet="UTF-8">{mime}</t:MimeContent><t:ItemId Id="m1" ChangeKey="CQ"/></t:Message>"#
        ))
    } else if body.contains("<m:GetItem>") {
        got_items(event)
    } else if body.contains("<m:UpdateItem") {
        plain("UpdateItem", r#"<m:Items><t:Message><t:ItemId Id="m1" ChangeKey="CR"/></t:Message></m:Items>"#)
    } else if body.contains("<m:CreateItem") {
        plain("CreateItem", "<m:Items/>")
    } else {
        r#"<s:Fault><faultcode>s:Client</faultcode><faultstring>unknown</faultstring></s:Fault>"#.into()
    }
}

async fn fake_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let signed = format!("Basic {}", STANDARD.encode("me:secret"));
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (seen, signed) = (seen.clone(), signed.clone());
            tokio::spawn(async move {
                // NTLM signs in a connection: the answer must come on the one challenged.
                let mut challenged = false;
                while let Some((head, target, body)) = request(&mut stream).await {
                    let ntlm = head
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .starts_with("authorization: ntlm ")
                                .then(|| line[20..].trim().to_string())
                        })
                        .and_then(|token| STANDARD.decode(token).ok());
                    let challenge = {
                        let info = b"\x02\x00\x02\x00D\x00\x00\x00\x00\x00";
                        let mut message = [&b"NTLMSSP\0"[..], &2u32.to_le_bytes(), &[0; 12], &[7; 8], &[0; 8]].concat();
                        message.extend([(info.len() as u16).to_le_bytes(), (info.len() as u16).to_le_bytes()].concat());
                        message.extend(48u32.to_le_bytes());
                        message.extend(info);
                        format!("WWW-Authenticate: NTLM {}\r\n", STANDARD.encode(message))
                    };
                    let (status, extra, reply) = match target.as_str() {
                        "/ntlm2/EWS/Exchange.asmx" => match ntlm.as_ref().map(|token| token.get(8)) {
                            None => ("401 Unauthorized", "WWW-Authenticate: NTLM\r\n".to_string(), String::new()),
                            Some(Some(1)) => {
                                challenged = true;
                                ("401 Unauthorized", challenge, String::new())
                            }
                            Some(Some(3)) if challenged => {
                                challenged = false;
                                seen.lock().unwrap().push(body.clone());
                                ("200 OK", String::new(), envelope(&answer(&body)))
                            }
                            _ => ("401 Unauthorized", String::new(), String::new()),
                        },
                        "/ntlm/EWS/Exchange.asmx" => {
                            ("401 Unauthorized", "WWW-Authenticate: Negotiate\r\n".to_string(), String::new())
                        }
                        _ if !head.contains(&signed) => (
                            "401 Unauthorized",
                            "WWW-Authenticate: Basic realm=\"mail\"\r\n".to_string(),
                            String::new(),
                        ),
                        "/EWS/Exchange.asmx" => {
                            assert!(body.contains(r#"<t:RequestServerVersion Version="Exchange2013_SP1"/>"#));
                            seen.lock().unwrap().push(body.clone());
                            ("200 OK", String::new(), envelope(&answer(&body)))
                        }
                        _ => ("404 Not Found", String::new(), String::new()),
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\n{extra}Content-Type: text/xml; charset=utf-8\r\nContent-Length: {}\r\n\r\n{reply}",
                        reply.len()
                    );
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    });
    (base, log)
}

fn backend(base: &str, path: &str) -> EwsBackend {
    let mut backend =
        EwsBackend::new(EwsSettings { url: format!("{base}{path}"), username: "me".into(), mailbox: None });
    MailBackend::set_secret(&mut backend, "secret".into());
    backend
}

#[tokio::test]
async fn reads_marks_and_sends_mail() {
    let (base, log) = fake_server().await;
    let mut wrong = backend(&base, "/EWS/Exchange.asmx");
    MailBackend::set_secret(&mut wrong, "wrong".into());
    assert!(matches!(wrong.folders().await, Err(Error::Auth(None))));
    let mut backend = backend(&base, "/EWS/Exchange.asmx");

    let folders = backend.folders().await.unwrap();
    let roles: Vec<_> = folders.iter().map(|folder| folder.role).collect();
    use FolderRole::*;
    assert_eq!(roles, [Some(Inbox), Some(Drafts), Some(Sent), Some(Junk), Some(Trash), None]);
    assert_eq!((folders[0].unread, folders[0].total), (1, 3));
    assert_eq!((folders[5].name.as_str(), folders[5].children[0].name.as_str()), ("Work", "Plans"));

    let rows = backend.messages("inbox", 50).await.unwrap();
    assert_eq!((rows[0].id.as_str(), rows[0].from_address.as_str(), rows[0].unread), ("m1", "ada@example.com", true));

    let body = backend.body("inbox", "m1").await.unwrap();
    assert_eq!((body.text.trim(), body.attachments[0].name.as_str()), ("The plan.", "plan.pdf"));
    assert_eq!(backend.attachment("inbox", "m1", "0").await.unwrap(), b"%PDF");
    assert_eq!(backend.attachment("inbox", "m1", sm_core::SOURCE).await.unwrap(), RAW.as_bytes());

    backend.set_read("inbox", "m1", true).await.unwrap();
    let message = Outgoing {
        from: Mailbox { name: "Me".into(), address: "me@example.com".into() },
        to: vec![Mailbox { name: String::new(), address: "ada@example.com".into() }],
        bcc: vec![Mailbox { name: String::new(), address: "boss@example.com".into() }],
        subject: "Re: Plan".into(),
        text: "Yes & no.".into(),
        ..Outgoing::default()
    };
    assert_eq!(backend.send(&message, &[]).await.unwrap(), None);

    let log = log.lock().unwrap();
    let read = log.iter().find(|body| body.contains("<m:UpdateItem")).unwrap();
    assert!(read.contains(r#"<t:FieldURI FieldURI="message:IsRead"/><t:Message><t:IsRead>true</t:IsRead>"#));
    let sent = log.iter().find(|body| body.contains("<m:CreateItem")).unwrap();
    assert!(sent.contains(r#"MessageDisposition="SendAndSaveCopy""#) && sent.contains(r#"Id="sentitems""#));
    assert!(sent.contains("<t:BccRecipients><t:Mailbox><t:EmailAddress>boss@example.com"));
    let mime = sent.split("<t:MimeContent CharacterSet=\"UTF-8\">").nth(1).unwrap().split('<').next().unwrap();
    let mime = String::from_utf8(STANDARD.decode(mime).unwrap()).unwrap();
    assert!(mime.contains("Subject: Re: Plan") && mime.contains("Yes & no."));
}

#[tokio::test]
async fn reads_the_calendar_and_contacts() {
    let (base, log) = fake_server().await;
    let mut backend = backend(&base, "/EWS/Exchange.asmx");

    let calendars = backend.calendars().await.unwrap();
    assert_eq!(calendars.iter().map(|calendar| calendar.id.as_str()).collect::<Vec<_>>(), ["cal"]);
    let events = backend.events("cal", 1_797_897_600, 1_797_984_000).await.unwrap();
    let event = &events[0];
    assert_eq!((event.id.as_str(), event.title.as_str(), event.location.as_str()), ("e1", "Review", "Room 4"));
    assert_eq!(
        (event.start, event.end, event.reminder, event.show_as),
        (1_797_930_000, 1_797_933_600, Some(15), ShowAs::Tentative)
    );
    assert_eq!(
        (event.attendees[0].mailbox.address.as_str(), event.attendees[0].reply),
        ("bob@example.com", Reply::Accepted)
    );
    assert_eq!(event.join.as_deref(), Some("https://meet.jit.si/SironaMail-1"));
    assert_eq!(event.version, "DwAA");

    let changed = CalendarEvent { title: "Review <final>".into(), ..event.clone() };
    backend.save_event(Some(event), &changed, false).await.unwrap();

    let contacts = backend.contacts().await.unwrap();
    assert_eq!(contacts.len(), 1);
    assert_eq!((contacts[0].name.as_str(), contacts[0].organization.as_str()), ("Ada Weber", "Example"));
    assert_eq!(contacts[0].emails, ["ada@example.com", "ada.w@example.com"]);
    assert_eq!(contacts[0].phones, ["+36 1 234"]);

    let log = log.lock().unwrap();
    let view = log.iter().find(|body| body.contains("<m:CalendarView")).unwrap();
    assert!(view.contains(r#"StartDate="2026-12-22T00:00:00Z" EndDate="2026-12-23T00:00:00Z""#));
    let update = log.iter().find(|body| body.contains("<m:UpdateItem")).unwrap();
    assert!(update.contains(r#"<t:ItemId Id="e1" ChangeKey="DwAA"/>"#));
    assert!(update.contains(
        r#"<t:FieldURI FieldURI="item:Subject"/><t:CalendarItem><t:Subject>Review &lt;final&gt;</t:Subject>"#
    ));
}

#[tokio::test]
async fn answers_an_invitation_in_the_calendar() {
    let (base, log) = fake_server().await;
    let mut backend = backend(&base, "/EWS/Exchange.asmx");
    let invitation =
        "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let me = Mailbox { name: String::new(), address: "me@example.com".into() };
    assert!(!backend.answer_invitation(invitation, Some(Reply::Tentative), &me).await.unwrap());
    let log = log.lock().unwrap();
    let sent = log.iter().find(|body| body.contains("<m:CreateItem")).unwrap();
    assert!(sent.contains(r#"<t:TentativelyAcceptItem><t:ReferenceItemId Id="e1" ChangeKey="DwAA"/>"#), "{sent}");
}

#[tokio::test]
async fn says_when_the_server_wants_a_sign_in_it_cannot_do() {
    let (base, _) = fake_server().await;
    let mut backend = backend(&base, "/ntlm/EWS/Exchange.asmx");
    match backend.folders().await {
        Err(Error::Auth(Some(reason))) => assert!(reason.contains("NTLM"), "{reason}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn signs_in_with_ntlm_when_basic_is_off() {
    let (base, log) = fake_server().await;
    let mut backend = backend(&base, "/ntlm2/EWS/Exchange.asmx");
    let folders = backend.folders().await.unwrap();
    assert!(!folders.is_empty());
    // Learned once: the next request goes straight to NTLM.
    backend.folders().await.unwrap();
    assert!(log.lock().unwrap().len() >= 2);
}

#[tokio::test]
async fn refuses_plain_http_to_other_hosts() {
    let mut backend = backend("http://mail.example.com", "/EWS/Exchange.asmx");
    let refused = backend.folders().await.unwrap_err().to_string();
    assert!(refused.contains("https://"), "{refused}");
}

#[tokio::test]
async fn searches_many_folders_in_one_request() {
    let (base, log) = fake_server().await;
    let mut backend = backend(&base, "/EWS/Exchange.asmx");
    let folders = ["inbox", "gone", "sent"].map(str::to_string);
    let mut found = Vec::new();
    let mut take = |some| {
        found.extend(some);
        true
    };
    backend.search_folders(&folders, "plan", 200, &mut take).await.unwrap();
    let ids: Vec<(&str, usize)> = found.iter().map(|(folder, list)| (folder.as_str(), list.len())).collect();
    assert_eq!(ids, [("inbox", 1), ("sent", 0)]);
    assert_eq!(log.lock().unwrap().len(), 1);
}
