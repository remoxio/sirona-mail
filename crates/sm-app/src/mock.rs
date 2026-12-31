use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use sm_core::FolderRole::{self, *};
use sm_core::{
    Account, Attachment, Attendee, Calendar, CalendarBackend, CalendarEvent, Contact, ContactBackend, Error, Folder,
    FolderChange, Headers, MailBackend, Mailbox, MessageBody, MessageSummary, NewAttachment, Note, Outgoing, Repeat,
    Reply, Result, Rule, Task, TaskList,
};
use sm_engine::{Backends, Engine};

use crate::dates;

struct Message {
    minutes_ago: i64,
    from: &'static str,
    subject: &'static str,
    preview: &'static str,
    unread: bool,
}

fn find<'a>(folders: &'a mut [Folder], id: &str) -> Option<&'a mut Folder> {
    folders.iter_mut().find_map(|folder| match folder.id == id {
        true => Some(folder),
        false => find(&mut folder.children, id),
    })
}

fn take(folders: &mut Vec<Folder>, id: &str) -> Option<Folder> {
    match folders.iter().position(|folder| folder.id == id) {
        Some(at) => Some(folders.remove(at)),
        None => folders.iter_mut().find_map(|folder| take(&mut folder.children, id)),
    }
}

fn folder(name: &str, role: Option<FolderRole>, unread: u32, children: Vec<Folder>) -> Folder {
    Folder { id: name.into(), name: name.into(), role, unread, total: unread, children }
}

fn leaf(name: &str, role: Option<FolderRole>, unread: u32) -> Folder {
    folder(name, role, unread, Vec::new())
}

fn accounts() -> Vec<Account> {
    vec![
        Account {
            name: "Outlook".into(),
            address: "you@outlook.com".into(),
            color: 0x0F6CBD,
            icon: "briefcase".into(),
            folders: vec![
                folder("Inbox", Some(Inbox), 2, vec![leaf("Projects", None, 3), leaf("Receipts", None, 0)]),
                leaf("Junk Email", Some(Junk), 4),
                leaf("Drafts", Some(Drafts), 1),
                leaf("Sent Items", Some(Sent), 0),
                leaf("Deleted Items", Some(Trash), 0),
                leaf("Archive", Some(Archive), 0),
                leaf("Conversation History", None, 0),
            ],
        },
        Account {
            name: "Gmail".into(),
            address: "you@gmail.com".into(),
            color: 0xD93025,
            icon: "at-sign".into(),
            folders: vec![
                leaf("Inbox", Some(Inbox), 2),
                leaf("Starred", Some(Flagged), 0),
                leaf("Important", None, 5),
                leaf("Sent Mail", Some(Sent), 0),
                leaf("Drafts", Some(Drafts), 2),
                leaf("All Mail", Some(All), 0),
                leaf("Spam", Some(Junk), 9),
                leaf("Trash", Some(Trash), 0),
                folder("Travel", None, 0, vec![leaf("2026", None, 1)]),
                leaf("Family", None, 0),
            ],
        },
        Account {
            name: "iCloud".into(),
            address: "you@icloud.com".into(),
            color: 0x30B0C7,
            icon: "cloud".into(),
            folders: vec![
                leaf("Inbox", Some(Inbox), 1),
                leaf("Drafts", Some(Drafts), 0),
                leaf("Sent Messages", Some(Sent), 0),
                leaf("Junk", Some(Junk), 1),
                leaf("Deleted Messages", Some(Trash), 0),
                leaf("Archive", Some(Archive), 0),
                leaf("Receipts", None, 0),
            ],
        },
    ]
}

const OUTLOOK: [Message; 8] = [
    Message {
        minutes_ago: 35,
        from: "Ada Weber",
        subject: "Q4 roadmap review",
        preview: "Hi, I've attached the draft for Thursday. Could you look at the sync milestones before we meet?",
        unread: true,
    },
    Message {
        minutes_ago: 60,
        from: "Ada Weber",
        subject: "Re: Calendar invite format",
        preview: "Great, thanks. Then we ship it with the next build.",
        unread: true,
    },
    Message {
        minutes_ago: 120,
        from: "Build Server",
        subject: "Build #482 passed",
        preview: "All 3 platforms passed: Linux, Windows, macOS. Licence check clean.",
        unread: true,
    },
    Message {
        minutes_ago: 1_500,
        from: "Northwind Travel",
        subject: "Your booking is confirmed",
        preview: "Thank you for booking with Northwind. Your itinerary for Vienna is below.",
        unread: false,
    },
    Message {
        minutes_ago: 1_900,
        from: "Marco Rossi",
        subject: "Re: Calendar invite format",
        preview: "iMIP REPLY looks right now. The organizer sees the accepted state.",
        unread: false,
    },
    Message {
        minutes_ago: 2_600,
        from: "You",
        subject: "Calendar invite format",
        preview: "Could you check our invitations answer in the format Outlook expects?",
        unread: false,
    },
    Message {
        minutes_ago: 8_700,
        from: "Fabrikam Billing",
        subject: "Invoice 2026-1187",
        preview: "Your invoice for November is ready. Amount due: 49.00 EUR.",
        unread: false,
    },
    Message {
        minutes_ago: 4,
        from: "Contoso Account",
        subject: "Your sign-in code",
        preview: "Use 482913 to sign in. It expires in 10 minutes.",
        unread: true,
    },
];

const GMAIL: [Message; 4] = [
    Message {
        minutes_ago: 20,
        from: "Lena Fischer",
        subject: "Photos from the weekend",
        preview: "Finally sorted them, here's the shared album. The lake ones came out great!",
        unread: true,
    },
    Message {
        minutes_ago: 230,
        from: "Tailspin Airlines",
        subject: "Check-in is open",
        preview: "Flight TS 214 to Lisbon departs tomorrow at 07:35. Check in now.",
        unread: true,
    },
    Message {
        minutes_ago: 1_800,
        from: "Open Source Weekly",
        subject: "Issue #312: Rust GUI roundup",
        preview: "This week: GPUI 0.3, new IMAP crates, and a look at JMAP adoption.",
        unread: false,
    },
    Message {
        minutes_ago: 7_900,
        from: "Sam Okafor",
        subject: "Dinner on Friday?",
        preview: "We're thinking 7pm at the usual place. Let me know if that works.",
        unread: false,
    },
];

const ICLOUD: [Message; 3] = [
    Message {
        minutes_ago: 300,
        from: "Wide World Importers",
        subject: "Your order has shipped",
        preview: "Order 55-2291 is on its way and should arrive by Monday.",
        unread: true,
    },
    Message {
        minutes_ago: 1_700,
        from: "Nina Kovács",
        subject: "Re: Apartment viewing",
        preview: "Saturday at 10 works for me. I'll bring the keys.",
        unread: false,
    },
    Message {
        minutes_ago: 12_000,
        from: "Contoso Bank",
        subject: "Your monthly statement",
        preview: "Your statement for October is available in online banking.",
        unread: false,
    },
];

const NORTHWIND: &str = r#"<html><body style="margin:0;background:#f3f4f6;font-family:Arial,Helvetica,sans-serif">
<table width="100%" cellpadding="0" cellspacing="0" style="background:#f3f4f6"><tr><td align="center" style="padding:24px 12px">
<table width="600" cellpadding="0" cellspacing="0" style="max-width:600px;background:#ffffff;border-radius:8px">
<tr><td style="background:#0f4c81;color:#ffffff;padding:20px 28px;font-size:22px;font-weight:bold;border-radius:8px 8px 0 0">Northwind Travel</td></tr>
<tr><td><img src="https://images.example.com/vienna.jpg" width="600" height="200" alt="Vienna" style="display:block;width:100%;height:200px;background:#cbd5e1"></td></tr>
<tr><td style="padding:28px">
<h1 style="margin:0 0 12px;font-size:26px;color:#111827">Your booking is confirmed</h1>
<p style="font-size:15px;line-height:22px;color:#374151">Thank you for booking with Northwind. Your itinerary for Vienna is below.</p>
<table width="100%" cellpadding="8" cellspacing="0" style="font-size:14px;color:#111827">
<tr style="background:#f9fafb"><td>Flight</td><td align="right">NW 2041 &middot; Fri 07:35</td></tr>
<tr><td>Hotel</td><td align="right">Hotel Sacher &middot; 3 nights</td></tr>
<tr style="background:#f9fafb"><td>Total</td><td align="right"><b>EUR 1,240.00</b></td></tr>
</table>
<p style="margin:28px 0 0"><a href="https://example.com/trips/55-2291" style="background:#0f4c81;color:#ffffff;text-decoration:none;padding:12px 22px;border-radius:6px;display:inline-block;font-weight:bold">View my trip</a></p>
</td></tr>
<tr><td style="padding:16px 28px;font-size:12px;color:#6b7280;border-top:1px solid #e5e7eb">Northwind Traders &middot; <a href="https://example.com/unsubscribe" style="color:#6b7280">Unsubscribe</a></td></tr>
</table></td></tr></table></body></html>"#;

struct Appointment {
    day: i64,
    at: i64,
    minutes: i64,
    title: &'static str,
    location: &'static str,
    calendar: &'static str,
}

const DAY: i64 = 24 * 60;

const CALENDARS: [(&str, Option<u32>); 3] = [("Calendar", None), ("Work", Some(0xFF9500)), ("Family", Some(0x34C759))];

const APPOINTMENTS: [Appointment; 11] = [
    Appointment { day: 0, at: 570, minutes: 30, title: "Stand-up", location: "Room 4", calendar: "Work" },
    Appointment {
        day: 0,
        at: 780,
        minutes: 60,
        title: "Lunch with Marco",
        location: "Trattoria",
        calendar: "Calendar",
    },
    Appointment {
        day: 1,
        at: 600,
        minutes: 90,
        title: "Q4 roadmap review",
        location: "Microsoft Teams meeting",
        calendar: "Work",
    },
    Appointment { day: 1, at: 630, minutes: 60, title: "Design sync", location: "Room 2", calendar: "Work" },
    Appointment { day: 2, at: 570, minutes: 30, title: "Stand-up", location: "Room 4", calendar: "Work" },
    Appointment { day: 2, at: 960, minutes: 60, title: "Dentist", location: "Main Street 12", calendar: "Calendar" },
    Appointment { day: 3, at: 0, minutes: DAY, title: "Lena's birthday", location: "", calendar: "Family" },
    Appointment { day: 3, at: 840, minutes: 120, title: "Sprint planning", location: "Room 4", calendar: "Work" },
    Appointment { day: 4, at: 0, minutes: 3 * DAY, title: "Trip to Lisbon", location: "", calendar: "Family" },
    Appointment {
        day: 4,
        at: 1110,
        minutes: 150,
        title: "Dinner with Sam",
        location: "The usual place",
        calendar: "Family",
    },
    Appointment {
        day: 5,
        at: 600,
        minutes: 60,
        title: "Apartment viewing",
        location: "Oak Road 3",
        calendar: "Family",
    },
];

// Ada's meeting on this week's Thursday at 14:00, as Outlook would send it.
fn sample_invitation() -> String {
    let thursday = dates::midnight(dates::week_start_on(chrono::Local::now().date_naive(), 0)) + 3 * 86_400 + 14 * 3600;
    let at = |time: i64| chrono::DateTime::from_timestamp(time, 0).unwrap_or_default().format("%Y%m%dT%H%M%SZ");
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:sample\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:sample-q4-review\r\n\
DTSTAMP:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Q4 roadmap review\r\nLOCATION:Room 4\r\n\
ORGANIZER;CN=Ada Weber:mailto:ada.weber@example.com\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:you@outlook.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        at(thursday - 86_400 * 2),
        at(thursday),
        at(thursday + 3600)
    )
}

fn review(event: CalendarEvent) -> CalendarEvent {
    let person = |at: usize| Mailbox { name: PEOPLE[at].0.into(), address: PEOPLE[at].2.into() };
    let replies = [(2, Reply::Accepted), (1, Reply::Tentative), (3, Reply::Waiting), (5, Reply::Declined)];
    let link = "https://teams.microsoft.com/l/meetup-join/sample";
    CalendarEvent {
        notes: format!("Where we are with Q4, and what moves to Q1.\n\nSlides are in the team folder.\n\nJoin: {link}"),
        organizer: Some(person(0)),
        attendees: replies.into_iter().map(|(at, reply)| Attendee { mailbox: person(at), reply }).collect(),
        join: Some(link.into()),
        ..event
    }
}

const PEOPLE: [(&str, &str, &str, &str); 6] = [
    ("Ada Weber", "Contoso", "ada.weber@contoso.com", "+49 30 1234567"),
    ("Lena Fischer", "", "lena.fischer@example.com", "+49 151 2345678"),
    ("Marco Rossi", "Fabrikam", "marco.rossi@fabrikam.com", ""),
    ("Nina Kovács", "Wide World Importers", "nina@wideworldimporters.com", "+36 30 123 4567"),
    ("Northwind Travel", "Northwind Traders", "bookings@northwind.example", "+1 555 0100"),
    ("Sam Okafor", "", "sam.okafor@example.com", "+44 7700 900123"),
];

const TRIP: [(&str, &str, &[u8]); 4] = [
    ("Itinerary.txt", "text/plain", b"Vienna\nFlight NW 2041, Friday 07:35\nHotel Sacher, 3 nights\n"),
    ("Boarding pass.pdf", "application/pdf", BOARDING_PASS),
    ("Hotel.png", "image/png", include_bytes!("../../../assets/icons/hicolor/192x192/apps/sirona-mail.png")),
    (
        "Spa visit.ics",
        "text/calendar",
        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:sample\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:sample-spa\r\n\
DTSTAMP:20261201T000000Z\r\nDTSTART:20270105T170000Z\r\nDTEND:20270105T180000Z\r\nSUMMARY:Spa visit\r\n\
LOCATION:Hotel Sacher\r\nORGANIZER;CN=Hotel:mailto:spa@example.com\r\nATTENDEE;CN=You:mailto:spa@example.com\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
    ),
];

const BOARDING_PASS: &[u8] = b"%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 120]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj
4 0 obj<</Length 47>>stream
BT /F1 18 Tf 24 54 Td (NW 2041  Seat 14A) Tj ET
endstream endobj
5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj
trailer<</Root 1 0 R>>
%%EOF
";

fn attachment(name: &str, mime: &str, size: usize) -> Attachment {
    Attachment { id: name.into(), name: name.into(), mime: mime.into(), size: size as u64 }
}

#[derive(Clone)]
struct SampleBackend {
    signature: Arc<Mutex<String>>,
    folders: Arc<Mutex<Vec<Folder>>>,
    inbox: &'static [Message],
    read: Arc<Mutex<HashMap<u32, bool>>>,
    flagged: Arc<Mutex<HashMap<u32, bool>>>,
    categories: Arc<Mutex<HashMap<u32, Vec<String>>>>,
    // Where a sample went; empty once deleted.
    moved: Arc<Mutex<HashMap<u32, String>>>,
    people: Arc<Mutex<Vec<Contact>>>,
    rules: Arc<Mutex<Vec<Rule>>>,
    // Saved events by id; none once deleted.
    edited: Arc<Mutex<HashMap<String, Option<CalendarEvent>>>>,
    // Added or changed calendars by id; none once deleted.
    calendars: Arc<Mutex<HashMap<String, Option<Calendar>>>>,
    tasks: Arc<Mutex<Vec<Task>>>,
    notes: Arc<Mutex<Vec<Note>>>,
}

fn sample_notes() -> Vec<Note> {
    let now = chrono::Utc::now().timestamp();
    let note = |id: &str, text: &str, ago: i64| Note {
        id: id.into(),
        text: text.into(),
        modified: now - ago,
        version: String::new(),
    };
    vec![
        note("n1", "Wi-Fi in Lisbon\nHotel Alma: AlmaGuest / sunny-tram-28", 3600),
        note("n2", "Gift ideas\nAda: the blue notebook\nMarco: espresso cups", 2 * 86400),
        note("n3", "Sprint review\nDemo the new search first, then the calendar.", 6 * 86400),
    ]
}

fn sample_tasks() -> Vec<Task> {
    let today = chrono::Local::now().date_naive();
    let day = |offset: i64| Some((today + chrono::Duration::days(offset)).format("%Y-%m-%d").to_string());
    let task = |id: &str, list: &str, title: &str, due, done| Task {
        id: id.into(),
        list: list.into(),
        title: title.into(),
        due,
        done,
        ..Task::default()
    };
    vec![
        task("t1", "work", "Send the Q4 slides to Ada", day(1), false),
        task("t2", "work", "Book the room for the sprint review", day(-1), false),
        task("t3", "work", "Answer Fabrikam's invoice", None, false),
        task("t4", "work", "Expense report", day(-3), true),
        task("t5", "home", "Renew the passport", day(20), false),
    ]
}

// Fixed for the run, so a sample's date stays the same between reads.
fn now() -> i64 {
    static START: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *START.get_or_init(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64))
}

fn numbers(ids: &[String]) -> impl Iterator<Item = u32> + '_ {
    ids.iter().filter_map(|id| id.parse().ok())
}

impl MailBackend for SampleBackend {
    fn set_secret(&mut self, _: String) {}

    async fn identities(&mut self) -> Result<Vec<sm_core::Identity>> {
        let signature = Some(self.signature.lock().unwrap().clone());
        Ok(vec![sm_core::Identity { address: String::new(), name: String::new(), signature, default: true }])
    }

    async fn set_signature(&mut self, _: &str, html: &str) -> Result<()> {
        *self.signature.lock().unwrap() = html.to_string();
        Ok(())
    }

    async fn auto_reply(&mut self) -> Result<sm_core::AutoReply> {
        let html = "I'm on vacation until <b>January 3</b> and will reply when I'm back.".to_string();
        Ok(sm_core::AutoReply { on: true, inside: Some(html), ..sm_core::AutoReply::default() })
    }

    async fn set_auto_reply(&mut self, reply: &sm_core::AutoReply) -> Result<sm_core::AutoReply> {
        eprintln!("sample automatic reply: {reply:?}");
        Ok(reply.clone())
    }

    async fn storage(&mut self, folders: &[String]) -> Result<sm_core::Storage> {
        const MB: u64 = 1024 * 1024;
        let folders: Vec<_> =
            folders.iter().zip([3370, 2990, 945, 226, 90, 12, 2]).map(|(id, mb)| (id.clone(), mb * MB)).collect();
        Ok(sm_core::Storage { used: Some(7680 * MB), limit: Some(99 * 1024 * MB), folders })
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        Ok(self.folders.lock().unwrap().clone())
    }

    async fn messages(&mut self, folder: &str, _: u32) -> Result<Vec<MessageSummary>> {
        let now = now();
        let moved = self.moved.lock().unwrap().clone();
        Ok(self
            .inbox
            .iter()
            .zip(1..)
            .filter(|(_, number)| moved.get(number).map_or("Inbox", String::as_str) == folder)
            .map(|(message, number): (_, u32)| MessageSummary {
                id: number.to_string(),
                from: message.from.into(),
                subject: message.subject.into(),
                date: now - message.minutes_ago * 60,
                preview: message.preview.into(),
                unread: self.read.lock().unwrap().get(&number).map_or(message.unread, |read| !read),
                flagged: self.flagged.lock().unwrap().get(&number).copied().unwrap_or_default(),
                attachments: message.from == "Northwind Travel",
                // Every other one to a list, not to you; the samples share one inbox.
                to: match number % 2 {
                    0 => vec!["team@example.com".into()],
                    _ => ["you@outlook.com", "you@gmail.com", "you@icloud.com"].map(String::from).to_vec(),
                },
                thread: message.subject.trim_start_matches("Re: ").into(),
                from_address: sender_address(message.from),
                categories: match (self.categories.lock().unwrap().get(&number), message.from) {
                    (Some(set), _) => set.clone(),
                    (_, "Ada Weber") => vec!["Work".into()],
                    (_, "Northwind Travel") => vec!["Travel".into(), "Personal".into()],
                    _ => Vec::new(),
                },
            })
            .collect())
    }

    async fn rules(&mut self) -> Result<Option<Vec<Rule>>> {
        Ok(Some(self.rules.lock().unwrap().clone()))
    }

    async fn save_rule(&mut self, before: Option<&Rule>, rule: &Rule) -> Result<()> {
        let mut rules = self.rules.lock().unwrap();
        let id = before.map_or_else(|| format!("rule-{}", rules.len()), |before| before.id.clone());
        match rules.iter_mut().find(|found| found.id == id) {
            Some(found) => *found = Rule { id, ..rule.clone() },
            None => rules.push(Rule { id, on: true, ..rule.clone() }),
        }
        Ok(())
    }

    async fn delete_rule(&mut self, rule: &Rule) -> Result<()> {
        self.rules.lock().unwrap().retain(|found| found.id != rule.id);
        Ok(())
    }

    async fn search(&mut self, folder: &str, query: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let messages = self.messages(folder, limit).await?;
        Ok(messages.into_iter().filter(|message| sm_core::search::parse(query).matches(message)).collect())
    }

    async fn body(&mut self, _: &str, id: &str) -> Result<MessageBody> {
        let number = id.parse::<usize>().unwrap_or_default();
        let Some(message) = number.checked_sub(1).and_then(|index| self.inbox.get(index)) else {
            return Ok(MessageBody::default());
        };
        let northwind = message.from == "Northwind Travel";
        let attachments = match northwind {
            true => TRIP.iter().map(|(name, mime, bytes)| attachment(name, mime, bytes.len())).collect(),
            false => Vec::new(),
        };
        let address = sender_address(message.from);
        let headers = Headers {
            from: vec![Mailbox { name: message.from.into(), address }],
            to: vec![Mailbox { name: "Me".into(), address: "me@example.com".into() }],
            cc: if northwind {
                vec![Mailbox { name: "Ada Weber".into(), address: "ada@example.com".into() }]
            } else {
                Vec::new()
            },
            message_id: format!("sample-{id}@example.com"),
            receipt_to: if message.from == "Fabrikam Billing" { "billing@example.com".into() } else { String::new() },
            unsubscribe: if northwind {
                "<mailto:leave@example.com?subject=unsubscribe>".into()
            } else {
                String::new()
            },
            ..Headers::default()
        };
        let html = northwind.then(|| NORTHWIND.to_string());
        let invitation = (message.subject == "Q4 roadmap review").then(sample_invitation);
        Ok(MessageBody { text: message.preview.into(), html, attachments, headers, invitation })
    }

    async fn attachment(&mut self, _: &str, id: &str, part: &str) -> Result<Vec<u8>> {
        if part == sm_core::SOURCE {
            return Ok(
                format!("Message-ID: <sample-{id}@example.com>\r\nSubject: A sample\r\n\r\nHello.\r\n").into_bytes()
            );
        }
        let found = TRIP.iter().find(|(name, ..)| *name == part);
        found.map(|(.., bytes)| bytes.to_vec()).ok_or_else(|| Error::Other(format!("{part} is not attached")))
    }

    async fn set_read(&mut self, _: &str, id: &str, read: bool) -> Result<()> {
        self.read.lock().unwrap().insert(id.parse().unwrap_or_default(), read);
        Ok(())
    }

    async fn set_flagged(&mut self, _: &str, ids: &[String], flagged: bool) -> Result<()> {
        self.flagged.lock().unwrap().extend(numbers(ids).map(|number| (number, flagged)));
        Ok(())
    }

    async fn categorize(&mut self, folder: &str, ids: &[String], name: &str, add: bool) -> Result<()> {
        let listed = self.messages(folder, u32::MAX).await?;
        let mut categories = self.categories.lock().unwrap();
        for message in listed.into_iter().filter(|message| ids.contains(&message.id)) {
            let mut set = message.categories;
            set.retain(|kept| kept != name);
            if add {
                set.push(name.to_string());
            }
            categories.insert(message.id.parse().unwrap_or_default(), set);
        }
        Ok(())
    }

    async fn move_to(&mut self, _: &str, ids: &[String], to: &str) -> Result<()> {
        self.moved.lock().unwrap().extend(numbers(ids).map(|number| (number, to.to_string())));
        Ok(())
    }

    async fn delete(&mut self, _: &str, ids: &[String]) -> Result<()> {
        self.moved.lock().unwrap().extend(numbers(ids).map(|number| (number, String::new())));
        Ok(())
    }

    // Labels change nothing a sample list shows.
    async fn label(&mut self, _: &str, _: &[String], _: &str, _: bool) -> Result<()> {
        Ok(())
    }

    // Sample accounts send nothing anywhere.
    async fn save_draft(&mut self, _: &Outgoing, _: &[NewAttachment]) -> Result<String> {
        Ok("sample-draft".into())
    }

    async fn delete_draft(&mut self, _: &str) -> Result<()> {
        Ok(())
    }

    async fn change_folder(&mut self, change: &FolderChange) -> Result<()> {
        let mut folders = self.folders.lock().unwrap();
        match change {
            FolderChange::Create { parent, name } => {
                let id = parent.as_ref().map_or_else(|| name.clone(), |parent| format!("{parent}/{name}"));
                let made = folder(&id, None, 0, Vec::new());
                let made = Folder { name: name.clone(), ..made };
                match parent {
                    Some(parent) => {
                        if let Some(parent) = find(&mut folders, parent) {
                            parent.children.push(made);
                        }
                    }
                    None => folders.push(made),
                }
            }
            FolderChange::Rename { id, name } => {
                if let Some(renamed) = find(&mut folders, id) {
                    renamed.name = name.clone();
                }
            }
            FolderChange::Move { id, parent } => {
                if let Some(moved) = take(&mut folders, id) {
                    match parent.as_ref().and_then(|parent| find(&mut folders, parent)) {
                        Some(parent) => parent.children.push(moved),
                        None => folders.push(moved),
                    }
                }
            }
            FolderChange::Delete { id } => drop(take(&mut folders, id)),
            FolderChange::Empty { id } => {
                // An empty place is a deleted sample.
                for folder in self.moved.lock().unwrap().values_mut().filter(|folder| *folder == id) {
                    folder.clear();
                }
                if let Some(emptied) = find(&mut folders, id) {
                    (emptied.unread, emptied.total) = (0, 0);
                }
            }
        }
        Ok(())
    }

    async fn send(&mut self, _: &Outgoing, _: &[NewAttachment]) -> Result<Option<String>> {
        Ok(None)
    }
}

impl CalendarBackend for SampleBackend {
    fn set_secret(&mut self, _: String) {}

    async fn calendars(&mut self) -> Result<Vec<Calendar>> {
        let calendar =
            |&(name, color): &(&str, _)| Calendar { id: name.into(), name: name.into(), color, writable: true };
        let changed = self.calendars.lock().unwrap();
        let samples = CALENDARS.iter().map(calendar).filter_map(|sample| match changed.get(&sample.id) {
            Some(changed) => changed.clone(),
            None => Some(sample),
        });
        let mut added: Vec<Calendar> =
            changed.values().flatten().filter(|calendar| calendar.id.starts_with("new-")).cloned().collect();
        added.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(samples.chain(added).collect())
    }

    async fn events(&mut self, calendar: &str, start: i64, end: i64) -> Result<Vec<CalendarEvent>> {
        let monday = dates::midnight(dates::week_start_on(chrono::Local::now().date_naive(), 0));
        let edited = self.edited.lock().unwrap();
        let saved = edited.values().flatten().filter(|event| event.calendar == calendar).cloned();
        Ok(APPOINTMENTS
            .iter()
            .filter(|appointment| appointment.calendar == calendar)
            .map(|appointment| {
                let from = monday + (appointment.day * DAY + appointment.at) * 60;
                let event = CalendarEvent {
                    id: format!("{}-{}", appointment.title, appointment.day),
                    calendar: calendar.into(),
                    title: appointment.title.into(),
                    location: appointment.location.into(),
                    start: from,
                    end: from + appointment.minutes * 60,
                    all_day: appointment.minutes >= DAY,
                    repeat: if appointment.title == "Stand-up" { Repeat::Weekdays } else { Repeat::Never },
                    reminder: (appointment.minutes < DAY).then_some(15),
                    ..CalendarEvent::default()
                };
                match appointment.title {
                    "Q4 roadmap review" => review(event),
                    _ => event,
                }
            })
            .filter(|event| !edited.contains_key(&event.id))
            .chain(saved)
            .filter(|event| event.start < end && event.end > start)
            .collect())
    }

    // shortcut: sample events are one by one; a whole series is changed as its shown event.
    async fn save_event(&mut self, before: Option<&CalendarEvent>, event: &CalendarEvent, _: bool) -> Result<()> {
        let mut edited = self.edited.lock().unwrap();
        let mut event = event.clone();
        if before.is_none() {
            event.id = format!("new-{}", edited.len());
        }
        edited.insert(event.id.clone(), Some(event));
        Ok(())
    }

    async fn delete_event(&mut self, event: &CalendarEvent, _: bool) -> Result<()> {
        self.edited.lock().unwrap().insert(event.id.clone(), None);
        Ok(())
    }

    async fn save_calendar(&mut self, before: Option<&Calendar>, calendar: &Calendar) -> Result<()> {
        let mut changed = self.calendars.lock().unwrap();
        let mut calendar = calendar.clone();
        if before.is_none() {
            calendar.id = format!("new-{}", changed.len());
        }
        changed.insert(calendar.id.clone(), Some(calendar));
        Ok(())
    }

    async fn delete_calendar(&mut self, calendar: &Calendar) -> Result<()> {
        self.calendars.lock().unwrap().insert(calendar.id.clone(), None);
        Ok(())
    }

    async fn standing(&mut self, _: &str, _: &str, _: &Mailbox) -> Result<Option<sm_core::Standing>> {
        let guest = |name: &str, address: &str, reply| Attendee {
            mailbox: Mailbox { name: name.into(), address: address.into() },
            reply,
        };
        Ok(Some(sm_core::Standing {
            answer: Reply::Accepted,
            at: Some(chrono::Utc::now().timestamp() - 1800),
            attendees: vec![
                guest("Me", "me@example.com", Reply::Accepted),
                guest("Marco Rossi", "marco@example.com", Reply::Waiting),
            ],
        }))
    }

    // As a server without the event: added, and the organizer told by mail.
    async fn answer_invitation(&mut self, _: &str, answer: Option<Reply>, _: &Mailbox) -> Result<bool> {
        Ok(answer.is_some())
    }

    // Known people are busy at 9 and from 13:30 to 15:00; others are unknown.
    async fn free_busy(&mut self, _: &Mailbox, addresses: &[String], start: i64, _: i64) -> Result<Vec<sm_core::Busy>> {
        let seven = start;
        Ok(addresses
            .iter()
            .map(|address| {
                let known = PEOPLE.iter().any(|person| person.2 == address);
                let spans = vec![(seven + 2 * 3600, seven + 3 * 3600), (seven + 6 * 3600 + 1800, seven + 8 * 3600)];
                (address.clone(), known.then_some(spans))
            })
            .collect())
    }

    async fn tasks(&mut self) -> Result<sm_core::Tasks> {
        let lists =
            [("work", "Work"), ("home", "Home")].map(|(id, name)| TaskList { id: id.into(), name: name.into() });
        Ok((lists.to_vec(), self.tasks.lock().unwrap().clone()))
    }

    async fn save_task(&mut self, before: Option<&Task>, task: &Task) -> Result<()> {
        let mut tasks = self.tasks.lock().unwrap();
        match before {
            Some(before) => tasks.iter_mut().filter(|kept| kept.id == before.id).for_each(|kept| *kept = task.clone()),
            None => {
                let id = format!("t{}", tasks.len() + 100);
                tasks.push(Task { id, ..task.clone() });
            }
        }
        Ok(())
    }

    async fn delete_task(&mut self, task: &Task) -> Result<()> {
        self.tasks.lock().unwrap().retain(|kept| kept.id != task.id);
        Ok(())
    }

    async fn notes(&mut self) -> Result<Vec<Note>> {
        Ok(self.notes.lock().unwrap().clone())
    }

    async fn save_note(&mut self, before: Option<&Note>, note: &Note) -> Result<()> {
        let mut notes = self.notes.lock().unwrap();
        let note = Note { modified: chrono::Utc::now().timestamp(), ..note.clone() };
        match before {
            Some(before) => notes.iter_mut().filter(|kept| kept.id == before.id).for_each(|kept| *kept = note.clone()),
            None => {
                let id = format!("n{}", notes.len() + 100);
                notes.push(Note { id, ..note });
            }
        }
        Ok(())
    }

    async fn delete_note(&mut self, note: &Note) -> Result<()> {
        self.notes.lock().unwrap().retain(|kept| kept.id != note.id);
        Ok(())
    }
}

impl ContactBackend for SampleBackend {
    fn set_secret(&mut self, _: String) {}

    // A small company list, as Outlook's People search answers.
    async fn directory(&mut self, query: &str) -> Result<Vec<Contact>> {
        let staff = [
            ("Lisa Schmidt", "lisa.schmidt@contoso.com", "Contoso"),
            ("Lukas Meyer", "lukas.meyer@contoso.com", "Contoso"),
        ];
        let query = query.to_lowercase();
        Ok(staff
            .iter()
            .filter(|(name, email, _)| name.to_lowercase().contains(&query) || email.contains(&query))
            .map(|(name, email, organization)| Contact {
                name: name.to_string(),
                emails: vec![email.to_string()],
                organization: organization.to_string(),
                ..Contact::default()
            })
            .collect())
    }

    async fn contacts(&mut self) -> Result<Vec<Contact>> {
        let mut people = self.people.lock().unwrap().clone();
        people.sort_by_key(|contact| contact.name.to_lowercase());
        Ok(people)
    }

    async fn save_contact(&mut self, before: Option<&Contact>, contact: &Contact) -> Result<()> {
        let mut people = self.people.lock().unwrap();
        let id = before.map_or_else(|| format!("new-{}", people.len()), |before| before.id.clone());
        people.retain(|person| person.id != id);
        people.push(Contact { id, ..contact.clone() });
        Ok(())
    }

    async fn delete_contact(&mut self, contact: &Contact) -> Result<()> {
        self.people.lock().unwrap().retain(|person| person.id != contact.id);
        Ok(())
    }
}

// A sample person's own address, else a made-up one.
fn sender_address(from: &str) -> String {
    let known = PEOPLE.iter().find(|person| person.0 == from).map(|person| person.2.to_string());
    known.unwrap_or_else(|| format!("{}@example.com", from.to_lowercase().replace(' ', ".")))
}

fn people() -> Vec<Contact> {
    let some = |value: &str| (!value.is_empty()).then(|| value.to_string()).into_iter().collect();
    PEOPLE
        .iter()
        .map(|&(name, organization, email, phone)| Contact {
            id: name.into(),
            name: name.into(),
            organization: organization.into(),
            emails: some(email),
            phones: some(phone),
            version: String::new(),
            photo: match name {
                "Ada Weber" => TRIP[2].2.to_vec(),
                _ => Vec::new(),
            },
            members: Vec::new(),
            book: if name == "Ada Weber" || name == "Marco Rossi" { "Work" } else { "Personal" }.into(),
            // Two days from now, so the samples' calendar shows one.
            birthday: match name {
                "Ada Weber" => (chrono::Local::now() + chrono::Days::new(2)).format("1990-%m-%d").to_string(),
                _ => String::new(),
            },
        })
        .chain(std::iter::once(Contact {
            id: "team".into(),
            name: "Roadmap team".into(),
            book: "Work".into(),
            members: [0, 2].map(|at| Mailbox { name: PEOPLE[at].0.into(), address: PEOPLE[at].2.into() }).to_vec(),
            ..Contact::default()
        }))
        .collect()
}

pub fn start(engine: &mut Engine) -> Vec<Account> {
    accounts()
        .into_iter()
        .zip([&OUTLOOK[..], &GMAIL[..], &ICLOUD[..]])
        .map(|(mut account, inbox)| {
            let folders = std::mem::take(&mut account.folders);
            // One's own samples start in Sent.
            let sent = crate::folder_tree::with_role(&folders, FolderRole::Sent).map(|sent| sent.id.clone());
            let own = inbox.iter().zip(1..).filter(|(message, _)| message.from == "You");
            let moved = own.filter_map(|(_, number)| Some((number, sent.clone()?))).collect();
            let sample = SampleBackend {
                signature: Arc::new(Mutex::new("<div><b>You</b> | Example Ltd.</div>".into())),
                folders: Arc::new(Mutex::new(folders)),
                inbox,
                read: Arc::default(),
                flagged: Arc::default(),
                categories: Arc::default(),
                moved: Arc::new(Mutex::new(moved)),
                people: Arc::new(Mutex::new(people())),
                rules: Arc::default(),
                edited: Arc::default(),
                calendars: Arc::default(),
                tasks: Arc::new(Mutex::new(sample_tasks())),
                notes: Arc::new(Mutex::new(sample_notes())),
            };
            let backends = Backends {
                folders: sample.clone(),
                messages: sample.clone(),
                searches: sample.clone(),
                outbox: sample.clone(),
                calendar: Some(sample.clone()),
                contacts: Some(sample),
                watch: None,
                settings: None,
                subscriptions: Vec::new(),
            };
            let index = engine.add(backends, Some(account.address.clone()));
            engine.send(index, sm_engine::Command::Identities);
            account
        })
        .collect()
}
