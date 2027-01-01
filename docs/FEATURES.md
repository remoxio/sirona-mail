# Feature List

What other mail, calendar and contacts apps do, and where Sirona Mail stands. The plan (`PROJECT-PLAN.md`) says how; this file says what and in which order. Update both as features land.

**Who has it:** OL Outlook (new and classic), TB Thunderbird, AP Apple Mail / Calendar / Contacts, GM Gmail and Google Calendar on the web, SP Spark, EM eM Client, FX Fantastical, SH Superhuman.
**Ours:** Done, Partly (what is missing says so), — (not started).
**Priority:** P1 expected every day, next up; P2 strong, after P1; P3 later or niche.

## Mail

| Feature | Who has it | Ours | Priority |
|---|---|---|---|
| Drafts (autosave, Drafts folder, resume) | all | Done (untested on real servers) | — |
| Rich text composer (bold, lists, links, inline pictures) | all | Done (written in Chromium, off-screen (gpui-web in gpui-helper, on CEF), cut off from the network, no scripts of a mail's run; formatting bar and Ctrl+B/I/U: bold, italic, underline, strikethrough, text and highlight colours, bulleted and numbered lists (Tab goes deeper), links, clear formatting; undo and redo; the message's font and size from Outlook's usual ones, sent with fallbacks for computers without them and kept for the next message, one for the whole message; inline pictures shown in place, also pasted, sent by Content-ID; pasted text keeps its formatting; copied text takes it along on Linux only yet; sent as HTML beside the plain text, quoted lines marked with >, only when something is formatted, listed, quoted or a font chosen; drafts and messages taken back keep it; in a dark theme shown dark, sent as written) | — |
| Own signatures per account and address | all | Done (Account settings › Signatures: several per account, formatted, with pictures; one for new messages, one for replies and forwards, another picked in the composer; the server's own is read and written at Gmail and JMAP, per address, and at Exchange, as Outlook on the web has it; Microsoft 365, IMAP, POP3 and grommunio offer apps no place, so those stay in the profile's `signatures.toml`) | — |
| Recipient suggestions from contacts and sent mail | all | Done (contacts, then everyone in mail read here; no ranking by recent use) | — |
| Write in a tab of the main window | OL, OWA | Done (new messages, replies and drafts open as a tab beside the mail tabs, kept while switching accounts and closed into Drafts; Settings › Appearance › Tabs: the tab bar at the top or bottom, or a window per message as before; a popped-out reading pane writes in windows too) | — |
| Composer's own ribbon | OL | Done (a message, in a tab or a window, has the bar the main window has: with the classic or simplified ribbon its own Message, Insert, Format text and Options tabs (font, size, marks, colours, lists, attach, link, picture, templates, Bcc, read receipt, send later, save draft, AI) with Send and Discard beside them, narrowed to small buttons and icons as its pane is, the rest on a second row; with the toolbar its own toolbar and format bar; the main ribbon stays the mail's; Outlook's Draw tab and importance left out) | — |
| Replies and forwards keep the HTML original, editable (its web pictures too, when let in for that mail or sender) | GM, OL, OWA | Done (the original quoted as it came: its layout, tables, widths, backgrounds, fonts and styles, kept to the quote by a class of its own, under the header line and in a quote bar for replies, written into like the rest; scripts, forms and event handlers taken out; pictures it carries itself are sent along as files, from the web only shown when let in; a draft taken up again keeps it) | — |
| Choose the From account and alias in the composer | all | Done (accounts kept apart: only the active account's own address and aliases, Gmail send-as; Microsoft 365's main address (Graph's `mail`) when it differs from the sign-in name, also shown over the folders) | — |
| Reply from the address the mail came to; mark answered | OL, TB, AP, EM | Done (IMAP `\Answered` / `$Forwarded`; Outlook marks its own; not shown in the list yet) | — |
| Spell check while writing | all | Done (a wavy line in the editor, not in quotes, tables and the signature, no suggestions on right-click yet; Hunspell dictionaries of the app's language (the system's region if it is the same language) and English, words in other scripts left alone; found on the system, in LibreOffice or in the profile, and Settings › Appearance › Spell check downloads the app's language's from LibreOffice's collection at a fixed commit, kept only if it matches the checksum built in: 32 languages, none for Finnish (LibreOffice uses Voikko), Chinese and Japanese not checked word by word; ISO-8859 dictionaries read as such, lines Hunspell would skip skipped; macOS and Windows' own spell checkers not used) | — |
| Conversation view / threads | OL, GM, AP, SP, TB | Done in the list (IMAP by References, else a reply's subject; Outlook by `conversationId`; own replies from Sent shown in it; a click folds it; filter menu's Show as conversations); the reading pane lists the conversation's other mail in the folder above the opened one, a click opens it (one opened at a time; own replies from Sent not in that list) | — |
| Desktop notifications for new mail | all | Done (Inboxes; one summary over three; click opens the message) | — |
| Unread count on the dock / taskbar icon | all | Done on Linux (Unity launcher entry: KDE, GNOME docks; Settings › Appearance › App icon turns it off); macOS/Windows not yet | P2 |
| Default mail app, `mailto:` links | all | Done on Linux (desktop file; a second launch hands the link over); macOS/Windows registration not yet | P2 |
| List filters: unread, flagged, with attachments, to me | OL, TB, AP, SP, EM | Done (one at a time; files guessed from multipart/mixed on IMAP) | — |
| Sorting the list (date, sender, size, subject) | OL, TB, AP, EM | Done (date, sender, subject, either way, for all folders; conversations only newest first; size not yet) | — |
| Search the open folder or all folders | all | Done (This folder, All folders beside the search box, always in the active account; what is kept here shows while typing, then the server's answers folder by folder as they come, on a connection of their own; one request for the whole mailbox at Microsoft 365, JMAP and Gmail's All Mail; results open in tabs, the newest 500 shown) | — |
| Search fields (from:, to:, has:attachment, dates) | all | Done (a button in the header of the mail list, contacts, tasks and notes, in the calendar its bar, or Ctrl+K opens a row with the box; Esc ends the search; from:, to:, subject:, is:unread/read/flagged, has:attachment, after:, before:, "quoted words"; IMAP SEARCH keys, Outlook KQL, Gmail its own words; read, flag and attachment checked again on the results) | — |
| Offline search (local index) | TB, AP, EM, OL | Done (the mail kept here, with the bodies already opened, is searched first and shows at once; the server's answer replaces it, and offline it stays; no index yet: a scan of what is kept) | — |
| Saved searches / smart folders | TB, AP, OL, EM | — | P3 |
| Unified inbox (all accounts) | TB, AP, SP, EM | Dropped: accounts stay apart, one tab each | — |
| Writing tabs belong to their account | OWA | Done (switching account hides the messages being written in tabs and brings them back with it, the open tab selected again; kept in the session, so they open again after a restart) | — |
| Folder create, rename, move, delete; empty Trash and Junk | all | Done (right-click and drag; delete goes to Trash first) | — |
| Read, flag, move, delete, archive, junk with undo | all | Done | — |
| Offline changes queued | all | Done | — |
| Message tabs, multi-select, keyboard navigation | OL, TB | Done | — |
| HTML mail with remote pictures blocked | all | Done (drawn by Chromium, as the composer writes it: no scripts, forms, frames, web fonts or redirects of a mail's; web pictures only when let in, for one mail, its sender or all, fetched by the app; image maps and links inside the mail work) | — |
| Remember "Show pictures" per sender | TB, OL, EM | Done ("Always from sender" on the bar; Settings › Mail lists them with Forget; "@domain" entries match a whole domain, kept in settings.toml) | — |
| Snooze (mail comes back later) | GM, OL, AP, SP, EM, SH | Done (to a "Snoozed" folder on the server; brought back while the app runs, or at its next start) | — |
| Send later | GM, OL, AP, SP, EM, SH | Done (composer › Send later: presets or a date and time; waits in Drafts and in outbox.toml, sent while the app runs or at its next start; opening the draft calls it off) | — |
| Undo send (hold a few seconds) | GM, OL, AP, SP, SH | Done (Settings › Mail: off, 5, 10, 20 or 30 s; Undo opens the message again; held mail goes at quitting) | — |
| Follow-up flags with a date and reminder | OL, AP | — | P3 |
| Pin and mute a conversation | OL, GM, SP, AP | — | P3 |
| Categories / tags in colours | OL, TB, EM, GM (labels) | Done (Account settings › Categories: the list with Outlook's 25 colours, made, recoloured and deleted, on the server at Microsoft 365, Exchange and grommunio, in the profile's `categories.toml` for IMAP and JMAP, which keep none; a name stays as made, as mail carries it; shown on rows: Outlook categories, IMAP and JMAP keywords, Thunderbird's tags by name; Gmail labels as folders; right-click › Categories puts one on or takes it off: the account's list, Thunderbird's five to begin with, and those already in the folder, as IMAP and JMAP keywords or Outlook categories; no new names typed in, no colours picked; not on Gmail or POP3) | — |
| Focused inbox / sorting newsletters apart | OL, GM, SP | — | P3 |
| Rules and filters (on the server: Sieve, Graph rules, Gmail filters) | all | Done for Outlook (Graph inbox rules), Exchange and grommunio (EWS inbox rules, also a shared mailbox's; tried on both: made, changed, reordered, deleted; Outlook's client-only rules make Exchange refuse a change rather than lose them) and Gmail (filters, own labels only); IMAP servers with ManageSieve (port 4190, STARTTLS) as a marked block at the end of the running Sieve script, the rest of it kept; other accounts run them in the app on new Inbox mail while it is open, kept in accounts.toml; from/to/subject contains, has an attachment → move, mark read, flag, delete, forward (forwarding only where the server keeps the rules; Outlook and Exchange rules cannot flag; Gmail forwards only to an address confirmed in its settings); the order is changed with ↑ (not for Gmail, whose filters all run); rules doing more are shown but not edited; untested on the real services | — |
| Automatic replies | OL, GM, EM | Done (Account settings › Automatic replies, read from and saved to the server: on or off, only during a period with date and time, a formatted message with pictures; a separate one for the own organisation and "outside it too" at Microsoft 365 and Exchange; Gmail API, Graph, Sieve vacation where the server has ManageSieve, JMAP VacationResponse; not POP3) | — |
| Account settings, a window of its own beside the app's Settings: Account (email account and its addresses, shared mailboxes, automatic replies, signatures, categories, storage with each folder's size and Empty) and Mail (rules) | OL, GM | Done (from the settings menu, the Accounts dialog, an account's right-click menu and the menu bar; sizes from every server; the limit from IMAP servers with QUOTA, Gmail and JMAP, as Microsoft 365 and Exchange tell programs none) | — |
| Templates and quick parts | OL, TB, GM, SP, EM | Done (composer › Templates: save the message as one, named by its subject, or start from one; removed in Settings › Mail; on this computer) | — |
| Unsubscribe button (`List-Unsubscribe`) | GM, OL, AP, SP | Done (one click by RFC 8058 when offered, else a prefilled mail, else the list's page; not in Junk; DKIM not checked) | — |
| Block a sender | OL, GM, AP, SP | Done (message menu; its mail goes to Junk as it arrives while the app runs, every account; Settings › Mail lists them with Forget; kept on this computer, not on the server) | — |
| Warn before sending: "attached" but no file, no subject | OL, TB, GM, SP | Done (own words only, not the signature or quote; English, Hungarian, German, French, Spanish, Italian, Dutch; file names like report.pdf) | — |
| Copy a one-time login code from the list | AP, SP | Done (from the subject and preview; dates, prices and phone numbers left out) | — |
| Strip tracking from links | TB, SP | Done (utm_*, fbclid, gclid, Mailchimp, HubSpot and others taken off before opening) | — |
| Show message source | OL, TB, AP, EM | Done (View source in the opened mail's ⋯ menu and the list's right-click menu opens it as text; IMAP BODY[], Graph `$value`) | — |
| Empty Trash and Junk after some days | OL, TB, EM | Done (Settings › Mail; counted from when the app first saw the mail there, while it runs) | — |
| Phishing hints (link text ≠ address, look-alike domains) | TB, OL | Partly (asks before opening a link whose text names another site; look-alike domains not yet) | P3 |
| Sender pictures (contacts, BIMI) | OL, AP, GM, SP | Partly (the contact's own picture; no BIMI) | P3 |
| Importance and read receipts | OL, TB, EM | Partly (read receipts: asked for from the composer, answered from a bar over the mail, each answer remembered; plain text, not RFC 8098 reports; importance not yet) | P3 |
| Print a message | all | Done (Home › Print and right-click › Print…: the system's print dialog through the xdg print portal on Linux, the mail as a PDF from Chromium with real text and links; elsewhere a print page in the browser, its scripts, remote pictures and redirects off) | — |
| Open and save `.eml`; drag mail out | OL, TB, AP, EM | Partly (right-click › Save as .eml…; folder menu › Import mail… takes .eml files; a mail dragged out of the window drops as .eml, fetched as the drag starts, so a quick drag of a large mail may drop nothing; Wayland only, untried in a real session) | P2 |
| Attachments: preview, drag out, save all | OL, AP, TB, EM | Partly (a click shows pictures, plain text and PDFs (by the bundled PDFium, with page thumbnails) over the mail's body in the reading pane, video and sound too when libmpv is there; a middle click opens it in a new reading tab (not kept between runs); the chip's ▾ and right-click menu give Preview (its own window), Open in new tab and Open in default app; an `.ics` file asks to be added to one of the account's calendars, with its events shown, or is shown as text; other files open in their app; save one, Save all… into a folder; a chip dragged out of the window drops the file, fetched when the pointer first rests on it; Wayland only, X11 and other systems not yet in GPUI; untried in a real session) | P2 |
| Large files as cloud links (OneDrive, Nextcloud) | OL, TB, AP | — | P3 |
| Message in its own window | OL, TB, AP, EM | Done (right-click › Open in new window: the mail with Reply, Reply all and Forward; marked read when shown; no attachments there yet) | — |
| Viewer zoom and status bar | OL, TB, AP | Done (a status bar under the mail: the link under the pointer, else HTML or plain text, attachments, remote pictures and the shrink-to-fit; zoom 50–200% in browser steps by − and + or Ctrl+wheel, the mail laid out again at the new width, one shrunk to fit scrolls sideways when zoomed in; the percentage resets to 100%; kept in the settings) | — |
| Import mbox / PST; export | TB, EM, OL | Partly (folder menu › Import mail… takes .eml and mbox files into an IMAP or Gmail folder as read; Outlook.com not yet: Graph files MIME uploads as drafts; PST and export not yet) | P3 |
| S/MIME | OL, TB, AP, EM | — | P3 |
| OpenPGP (Autocrypt) | TB, EM | — | P3 |
| `winmail.dat` (TNEF) | TB, AP, EM | Done (opening it puts its files in a folder and opens the folder; saving keeps it as it came) | — |
| Translate and summarize; write and rewrite with AI | OL, GM, SP, SH | Done (Settings › AI, off until turned on: a service picked by name (Ollama, LM Studio, OpenAI, Anthropic, Google, Mistral, OpenRouter, Groq, DeepSeek) with its models listed from it, or any other OpenAI-compatible server by address, key in the vault, plain http only to this computer; Message › Summarize, shown over the mail; Message › Translate puts the translation in place of the mail's text, layout kept, with a banner naming both languages, the language to translate into (remembered) and Show original, sent without the review; composer › AI writes from notes in the reply's context or rewrites the selection, inserted only when asked; encrypted mail, sign-in codes, password resets and Junk never sent, at most 12,000 characters; each request shown before it goes unless switched off, and every one kept 30 days in Settings › AI; no masking of names yet; translation as plain text, not keeping the HTML's layout) | — |

## Calendar

| Feature | Who has it | Ours | Priority |
|---|---|---|---|
| Event details (time, place, people, notes, links) | all | Done | — |
| Create, edit, delete events | all | Done (also with invited people, and moving to another calendar) | — |
| Repeating events and their exceptions | all | Done: every day, weekday, week, month or year, every so many of them, until a day; changed for one event or all; other rules (a count, several weekdays, "second Tuesday") kept as they are, not edited; EWS writes the rule of a new series, keeps an existing series' rule, and writes every n years as every year | — |
| Drag to create, move and resize | all | Done: on the week grid in quarter hours; all-day events along the all-day row by whole days; not from the all-day row into the hours or back | — |
| Day, work week, month views | all | Done (Day, Work week, Week, Month in the toolbar; a day number in Month opens that day; kept per account) | — |
| Agenda / list and year views | OL, GM, TB, FX | Done (Agenda: two weeks as a list by day; Year: twelve months, days with events underlined, a click opens the day) | — |
| Mini month in the side pane | OL, TB, AP | Done (above the calendars; shows what the view shows; a click goes to that day) | — |
| Show and hide calendars, remembered | all | Done | — |
| Create, rename, recolour, delete calendars | all | Done (untested on real servers) | — |
| Subscriptions (`.ics` links, holidays) | all | Done (kept on this computer, not on the server) | — |
| Import and export `.ics` | all | Done (right-click a calendar › Import events… or Export…; export covers two years back and ahead; rules other apps write beyond ours import as single events; the file's organizer and guests are left out, so nobody is invited; a single event already there is not added twice) | — |
| Reminders with notifications | all | Done (CalDAV VALARM, Graph; while the app runs; Snooze 5 or 15 min on the notification) | — |
| Invitations in mail: accept, tentative, decline (iMIP) | all | Done (untested on real servers); cancellations: Remove from calendar; replies shown; an invitation shows the answer already given, also elsewhere, when (Microsoft 365, Exchange) and how many of the others answered, where the calendar tells | — |
| Inviting people, their replies shown | all | Done (Invite on a new event: Outlook and auto-scheduling CalDAV servers mail it, otherwise the app mails an iMIP REQUEST; replies show where the server merges them, and on a CalDAV server that doesn't, the organizer's copy takes a guest's answer when the reply mail is opened (only someone asked, never an older version; one occurrence's answer is left out); the organizer's changes and deletions go out as updates and cancellations the same way, and one dropped occurrence goes out as an update of the series without that day; the organizer adds or takes off people later in the Invite field, those asked before keep their answers, the ones taken off get a cancellation) | — |
| Free/busy and finding a time | OL, GM, EM | Done (New event › Check availability: each invitee's busy times on the start day, 7–21, beside the event; CalDAV schedule outbox, Google Calendar's freeBusy (people in the same Google Workspace, or who share their calendar) and Outlook work/school getSchedule; up to five start times free for everyone that day, from now on, a click moves the event there; the arrows beside the hours move it a day back or on and ask again; the hours are the event's time zone's; Outlook.com says it can't tell; untested on real servers) | — |
| Online meeting link and a Join button (Teams, Meet, Zoom, Jitsi) | OL, GM, FX | Done (Join; Add meeting link puts a new Jitsi room in the place; Teams and Meet links come from their own apps) | — |
| Time zone per event; a second time zone | OL, GM, AP, TB | Done (the event dialog's Time zone: times are typed on that zone's clock and written in it on CalDAV and Outlook; CalDAV events show the zone they were written in, Outlook and Exchange ones the computer's; Settings › Calendar › Second time zone: its hours beside the local ones in Day and Week views; availability bars stay on local time) | — |
| Busy / free / away; private events | OL, GM | Done (Show as Busy, Free, Tentative or Away, and Private, in the event; CalDAV TRANSP, CLASS and Outlook's status; Graph showAs and sensitivity) | — |
| Birthdays from contacts | OL, GM, AP | Done (vCard BDAY, Outlook's and Exchange's birthday; a read-only Birthdays calendar beside the account's own, with the age when the year is known; shown on the contact card; not editable in the contact dialog yet) | — |
| Week numbers, first day of week, working hours | all | Done (Settings › Calendar: Monday, Sunday or Saturday first, and working hours; the rest and weekends are shaded; ISO week number in the corner) | — |
| Natural language ("lunch with Ana Friday 1pm") | FX | — | P3 |
| Sharing a calendar | OL, GM, AP | — | P3 |
| Booking pages (let others pick a time) | GM, OL, FX | — | P3 |
| Travel time, weather | AP, FX, OL | — | P3 |
| Print | OL, GM, TB | — | P3 |

## Contacts

| Feature | Who has it | Ours | Priority |
|---|---|---|---|
| Contact list and card | all | Done | — |
| Create, edit, delete contacts | all | Done (name, organization, addresses, phones; CardDAV rewrites only the changed lines, into the first address book when new; Graph writes changed phones as business phones; untested on real servers) | — |
| Add the sender to contacts from a mail | all | Done (button beside Reply when the sender is no contact yet) | — |
| Groups and mailing lists | all | Partly (CardDAV and iCloud groups shown with their people; Write to all; the composer suggests a group and writes its people; on CardDAV New group and the group's pencil make and change them: a name and its people, one a line, each pointing at their card where one exists, otherwise at the address; iCloud takes only people with a card; Outlook and Exchange groups read only; Outlook contact lists not read; untested on real servers) | P3 |
| Photos | all | Done (CardDAV pictures in the contacts list, the card and beside the sender's mail; Outlook's fetched with each listing, 20 to a request, untried on a real account; exported .vcf files and new CardDAV cards keep them; the contact dialog sets one, shrunk to a 256-pixel JPEG, written to CardDAV and uploaded to Outlook; Outlook keeps a removed picture; EWS contacts stay read-only) | — |
| Several address books, shown or hidden | all | Done (CardDAV books listed under Contacts; picking one shows only it and new contacts go there; Outlook's top-level contact folders the same way, folders inside them not read, untried on a real account) | — |
| Directory search (company address list, LDAP) | OL, TB, EM, AP | Done (the composer suggests people from an LDAP directory set in Settings › Mail, and from Outlook's People search; searching Contacts lists the directory's people under Directory, a click keeps one as a contact; Outlook needs a new sign-in for People.Read; LDAP tried on a public test server, Outlook untested) | — |
| Collected addresses (people written to) | TB, GM, AP | Done (everyone sent to is kept in the profile, most written to first, and suggested after the contacts) | — |
| Import and export vCard and CSV | all | Done (Contacts › Import… reads .vcf and Outlook's or Google's .csv; Export… writes .vcf) | — |
| Merge duplicates | GM, AP, OL | — | P3 |
| Favourites | OL, AP | Done (Home › Favourite; favourites listed first) | — |

## Tasks and notes

| Feature | Who has it | Ours | Priority |
|---|---|---|---|
| Tasks with due dates (CalDAV `VTODO`, Microsoft To Do, Google Tasks) | OL, TB, AP, GM, EM | Done (the Tasks module and Calendar › Tasks pane: CalDAV task lists, Microsoft To Do, Google Tasks and the Exchange (EWS) Tasks folder, tried on grommunio; add, tick off, delete; the pencil sets the title, due day and notes; due days shown, overdue in red; kept for offline, and changes made offline show at once and go to the server when it answers again (a task made offline and changed again before that goes twice); Outlook and Google need a new sign-in for the tasks permission; untested on real servers) | — |
| Mail flagged into a task | OL, GM | — | P3 |
| Notes (Exchange and grommunio notes over EWS) | OL, EM | Done (a Notes module: the notes newest first with their first line as the title, the open one in an editor that saves itself once typing pauses; new and delete; the subject is the first line, as Outlook writes it; kept for offline; tried on grommunio) | — |
| Google Keep notes | GM | — (Google's Keep API is for Workspace admins only, not personal accounts) | — |

## Accounts and servers

| Feature | Who has it | Ours | Priority |
|---|---|---|---|
| IMAP, SMTP, CalDAV, CardDAV | all | Done | — |
| Microsoft 365 / Outlook.com through Graph | OL, TB | Done (Outlook.com and a Microsoft 365 work account: mail, calendar and contacts read and written; the mailbox's main address as the sender) | — |
| Exchange on its own server and grommunio (EWS) | OL, TB, EM | Partly (Other account › Exchange: mail, folders, send, drafts and search; calendars and simple events; categories, Import mail, automatic replies (out-of-office) and availability; contacts made, changed and deleted in the default folder (three addresses and three phones, as Exchange keeps them; groups read with their people, and made, renamed and changed as Exchange's distribution lists; grommunio keeps no groups over EWS and says so); the default Tasks folder; Basic sign-in, or NTLMv2 when the server turns Basic down (each request signs in anew, bound to the TLS channel as Extended Protection asks; Kerberos first when the server offers Negotiate and is named by its host name, with the system's ticket (a domain login, kinit) or one got with the password, through Linux's GSSAPI, NTLM when that fails; tried against Windows Server 2022's own NTLM in IIS, as user and DOMAIN\user); repeating events written when made; a series shows its rule (daily, weekdays, weekly, monthly, yearly, with its end), and a change of the whole series moves it and writes its rule again (rules by count or "second Tuesday" stay as they are); invitations answered on the server (found by their UID; one not in the calendar is answered by mail); every function tried against grommunio 2026.06 in its container and against Microsoft's Exchange Server SE CU1 on Windows Server 2022 as Exchange sets it up (Basic off, so signed in by NTLM) and with Extended Protection set to Require, signed in by NTLM and by Kerberos, mail, shared mailbox, calendar, invitations, free/busy, tasks, contacts, groups and inbox rules, and IMAP and SMTP on the same server; Exchange keeps only the HTML of a mail sent with both) | P2 |
| JMAP (Fastmail, Stalwart) | few | Yes (Other account › Mail over JMAP: folders, mail, search, import, sending through the server; new mail looked for every 2 minutes; untested on a real server) | P3 |
| POP3 | OL, TB, AP, EM | Yes (Other account › POP3 instead of IMAP: the Inbox, kept on the server; read and flag marks on this computer; no drafts or Sent copies) | P3 |
| Several addresses per IMAP account (aliases) | TB, AP, OL, SP, EM | Done (Account settings › Email account: added and removed under the addresses to send from; picked in the composer's From) | — |
| Shared mailboxes and acting for someone else | OL, EM | Done (Account settings › Shared with me › Add shared mailbox…: opened with the owner's own sign-in, one password or Microsoft sign-in for both, and shown under the owner's folders in the folder pane, as Outlook's, not in the rail; Microsoft 365 through Graph's /users/{address} (asks once for the .Shared permissions, which a work account's admin may have to allow), Exchange and grommunio through EWS with the mailbox named in each folder, both by address; IMAP servers list theirs under Other Users, Shared and the like (RFC 2342's usual names), JMAP servers as shared accounts (RFC 9670), picked from a list; mail goes as the shared address, so the server must allow send-as; its automatic replies and server rules stay the owner's on IMAP; EWS checked on grommunio, IMAP on Dovecot's shared namespace, Graph and JMAP only by unit tests; Gmail and POP3 have none) | — |
| Checking the servers before saving; Autodiscover | OL, TB, EM | Done (Save signs in to IMAP and SMTP first and says what failed; Save again keeps it anyway; settings looked up by autoconfig, then Exchange's Autodiscover v2, which picks Exchange and fills in its address, or Microsoft for Exchange Online; the older signed-in Autodiscover not asked; tried against Exchange Server SE: found from the address and signed in where it points) | — |
| How much mail the first sync brings | OL, TB, AP | — | P3 |
| Graph delta sync, IMAP CONDSTORE / QRESYNC | — (inside) | Done (IMAP: a refresh asks only for flags and fetches headers of new mail alone, per folder and UIDVALIDITY, kept while the app runs; on CONDSTORE servers, when nothing came or went while the folder stayed open, only the flags changed since are asked for (no QRESYNC); Outlook lists a folder in one request, and Graph delta would walk the whole folder on first sync, so it stays so) | — |
| Account icon: letters, provider logo, picture, the site's own icon in colour or as a one-colour mark in the account colour, the photo of a Google or Microsoft account (not tried on real accounts) | OL, SP | Done | — |
| Sharing accounts to another device (QR code, file, text; with a one-time code; adds only the missing ones) | SP | Done (Accounts › Share… makes a code, the text and a QR code; Accounts › From another device… takes the text or file and the code and adds the missing accounts; Argon2id + XChaCha20; Google and Microsoft sign-ins never travel) | — |
| An account's menu on its tab (right click: Edit, Account settings, Remove, each in its own dialog) | SP, TB | Done | — |
| Account switcher over the module rail | OL | Done (the open account's card tops the rail: its tile and name, with the unread count when wide; a click or Ctrl+0 lists every account beside it with unread counts and its Ctrl+1…9 key, arrows and Enter pick, Esc or a click elsewhere closes, the gear manages them, + adds one; right-click the card for the account's menu; the rail shows the account's modules, icons with short names or a wide column with the names beside (its button at the foot, kept in the settings), Mail with its unread count; each account comes back to the module it was left in) | — |
| Tasks module | OL, TB, EM | Done (its own module on the rail: the lists at the side with their open tasks counted, the open tasks then the completed, the search box narrows them; CalDAV, Microsoft To Do and Exchange/grommunio; turned on or off per account; still beside the calendar too) | — |
| Modules the server doesn't offer turn themselves off | — | Done (when Microsoft To Do, Google Tasks, iCloud or EWS refuse tasks or notes, or have no task lists, the module goes off with a notice and its switch is greyed out with the reason; editing the account asks again; iCloud lists upgraded to the new Reminders (⚠) are left out) | — |
| Menu bar (File, Edit, View, Message, Go, Tools, Help) | OL, TB, AP, EM | Done (from one list of commands in sm-core, each with its shortcut, greyed out where it can't run and checked where it is on (the open module, the side pane); Settings › Appearance › Show the menu bar on Linux and Windows; macOS gets them in its own menu bar with the app menu (About, Settings, Services, Hide, Quit) and Window; Alt+4 and Alt+5 open Tasks and Notes (Ctrl on macOS), Ctrl+= Ctrl+- zoom the mail; macOS untested) | — |
| Ribbon and simplified ribbon instead of the toolbar | OL | Done (Settings › Appearance › Commands: Toolbar, Ribbon or Simplified ribbon; Home holds the open module's buttons in captioned groups, View (zoom; modules and the side pane stay on the rail and ☰), Tools and Help come from sm-core's command list; the ribbon's large buttons are gpui-helper's Button::stacked; as Office's, a double click on a tab collapses the ribbon to its tabs or pins it back (also the View menu or Ctrl+F1), and on a collapsed ribbon a tab click floats it over the window until the same tab or a click elsewhere; the simplified ribbon's buttons are the toolbar's at the small (16×16) icon size; right-click the ribbon or toolbar to switch between toolbar, ribbon and simplified ribbon; past its room, as OWA's: the classic ribbon keeps its large buttons and scrolls with ‹ › buttons at its ends; the simplified ribbon and the toolbar drop labels one by one from the right, then move the buttons that still do not fit, from the right, into a ⋯ menu under their group captions; the toolbar without captions; the toolbar by default on macOS and Linux, the simplified ribbon on Windows; the toolbar leaves replying to the mail's own buttons and rules to the menu bar) | — |
| Folder commands in the menu bar and ribbon; check for new mail | OL, TB | Done (Folder menu and ribbon tab, shown in Mail only: New, Rename, Delete, Mark all as read, Empty for Trash and Junk, Import mail; Mark all as read marks only the loaded messages; Tools › Check for new mail or F9 checks every account) | — |
| File icons on attachments | — | Done (Spark Commander's Material file icons, shared through gpui-helper's file-icons crate, in the reader's and the composer's attachment chips; by name, or by type when the name has no extension) | — |

## The app

| Feature | Who has it | Ours | Priority |
|---|---|---|---|
| Light, dark, system theme; desktop look | all | Done (colours derived from the desktop's base, text and accent: content for the lists and reader, panel for the toolbar and ribbon, chrome for the rail, menu bar and ribbon tabs, borders, hover and selection mixed from the surface they are on, accent text made readable at 4.5:1; on KDE the toolbar's buttons are the Qt style's tool buttons: its size, icons and hover, New mail and toggles as tall; the Mail, Calendar and Contacts tabs a flat strip with a sliding accent line (macOS keeps its segmented control); icons as big as the icon theme draws them; right-clicking the toolbar picks Icons only or Icons and text, on macOS also Text only; on KDE Text position (also Text only and Text under icons) and Icon size (Default, 16–48), KDE's own toolbar style the default; none on GNOME) | — |
| Light view: in a dark theme, mail read and written on white | OWA | Done (ribbon View/Home button; the reader and the composer's body) | — |
| See-through rail | SP (Mac) | Done (Settings › Appearance › Transparency, as Spark Commander's sidebar: how much the wide and the narrow rail cover the desktop, each blurred or not, 80% and blurred by default; only where the desktop can show through: KWin and Wayland compositors that blur, macOS, Windows; untested on a real compositor) | — |
| Profile backup, master password | TB | Done | — |
| Motion: view and account switches | OL, SP | Done (one curve, cubic-bezier(0.2, 0.8, 0.2, 1); a new switch turns a glide from where it is; off with the system's reduce motion. Views: the tab mark slides 180 ms (Windows and GNOME; KDE's Qt-drawn tab and macOS's segmented control swap at once), the content fades in from 6 px aside, 160 ms. Accounts: the rail strip slides 165 ms, the panes soften to 85 % and back, 135 ms, the header icon grows 130 ms. Loading notes show only after about 0.4 s, so a quick load goes straight to the content; going from one mail to the next keeps the last one up until the next is laid out (at most 0.4 s), then swaps it whole; a body that took longer fades in, 120 ms. Hover shades have no fade: gpui has no hover transitions) | — |
| Translations | all | Done (36 languages, the same as Spark Commander's, Settings › Appearance › Language or the system's; dates in the language, a month standing alone in its own form; the mail toolbar drops its labels when they don't fit; well-known folders named in the language, other folders and the servers' own errors stay as sent; Hungarian checked by a native speaker, the others not yet, none seen on screen beyond Thai, Hindi and Chinese) | — |
| Screen readers, keyboard-only use | OL, TB, AP | Partly (keyboard in mail; Alt+1/2/3 switch views (Ctrl on macOS); Ctrl+1…9 switch accounts, Ctrl+0 lists them (arrows, Enter, Esc); Ctrl+R, Ctrl+Shift+R, Ctrl+Shift+F answer; in the calendar Ctrl+Alt+1–6 pick the span, Alt+←/→ step, Alt+Home goes to today; buttons and checkboxes carry their roles from the kit, and an icon-only button is named by its tooltip (gpui-helper's Button), every one of Sirona's has one; not tried with a screen reader) | P2 |
| Text size and density (compact, roomy) | OL, GM, TB | Done (Settings › Appearance › Text size: 90–130 % of the desktop's; Density: compact, normal or roomy mail rows) | — |
| Keyboard shortcuts list; Gmail-style keys | GM, SH, SP, OL | Partly (settings menu › Keyboard shortcuts lists them; Outlook's Ctrl keys, no Gmail-style single letters) | P3 |
| Command palette | SH | — | P3 |
| Tray icon, start with the system | TB, EM, OL | Done on Linux (Settings › Appearance › App icon: a tray icon (StatusNotifierItem) with the unread count as its tooltip, a click opens the window, its menu opens, writes a mail or quits; Start with the system writes the desktop's autostart entry; closing the window still quits; macOS and Windows not yet) | — |
| Updates | all | Partly (at start asks GitHub for the newest release and says when one is out; Settings › Appearance turns it off; on Linux Install downloads the release's tar.gz, checks it against the release's SHA256SUMS, puts its files in place of the running ones and offers Restart; a copy in a folder the system owns is left to its package manager; the release is built in Spark Commander's Ubuntu 20.04 images (packaging/linux); macOS and Windows only link to the release page; not tried against a real release) | P2 |
| Moving in from Thunderbird or Outlook (accounts, mail) | EM, TB | — | P3 |

## From Outlook on the web (December 2026)

Worth taking from OWA's ribbon, reading pane and settings, in the order they are built.

| What | Ours | P |
|---|---|---|
| Summarize and Translate as toggles, each with its own language list; no review popup for them | Done | — |
| Settings › AI Assistant; the log of requests in a window of its own | Done | — |
| The account's address on the rail's card and in the account list; folder header only with shared mailboxes, all alike, by full address | Done | — |
| Paperclip on mail list rows with attachments | Done | — |
| Attachment viewer over the whole reading pane, a backdrop on the mail, a top bar with name, Download, Print, Open with app, Close | Done | — |
| Printing through the system's print dialog: the mail as shown, and PDF and picture attachments | Done on Linux (the xdg print portal; the mail laid out light on A4 pages by Chromium, as text; macOS and Windows keep the browser page) | — |
| View tab: View settings, Conversations, Message preview, Zoom, Sync, Ribbon ▾, Folder pane, Reading pane ▾, Density ▾ | Done (in the ribbon; the toolbar keeps the View menu) | — |
| Reading pane at the bottom, the list in columns (From, Subject, Received) | Done | — |
| Reading pane off: the list fills the window; an opened mail fills it with Close and previous/next | Done | — |
| A mail's Reply, Reply all and Forward beside the sender, labelled when the header has room (as OWA), the date under them | Done (reading pane, tab and window) | — |
| Pop-out only: mail opens in its own window | Done (a double click opens the window; a single click selects) | — |
| Mail Home: Block sender, Reply with meeting, Rules, Categorise, Print | Done (Report phishing left out: no provider takes the report) | — |
| Calendar: Day ▾ (1 to 7 days); View tab: Time scale, week numbers, Calendar settings; settings for time scale and week numbers | Done | — |
| Calendar Print | — | P3 |
| Contacts Home: Edit, Delete, Email, Share as vCard, Favourites; View tab: People settings, Density, Sync | Done | — |
| People settings: show names first name first or last name first | Done (the last word is taken as the family name; groups and companies keep theirs) | — |

## Suggested order

1. The calendar plan already proposed: details, create/edit/delete, repeats, managing calendars, subscriptions; then reminders and invitations.
2. ~~A Notes tab for Apple Notes kept in an IMAP `Notes` folder.~~ Built, then dropped (not needed).
3. EWS, which brings on-prem Exchange and grommunio (mail, calendar, contacts, tasks, notes).
4. Composer: drafts, signatures, recipient suggestions, From choice, spell check; rich text (Chromium through gpui-web).
5. Desktop presence: notifications, unread badge, `mailto:`.
6. Mail list: conversations, filters and sorting, search everywhere, folder management.
7. Contacts: editing, adding senders, groups.
8. Rules, snooze, send later, undo send, templates.

## grommunio

grommunio is an Exchange replacement. Its server, Gromox, speaks RPC/HTTP, MAPI/HTTP, EAS, EWS, IMAP, POP3, SMTP, CalDAV, CardDAV and LDAP; EWS is fully supported since 2023.11.3. Meet, Chat, Files, Office and Archive are separate web apps beside it, Meet built on Jitsi, Files on Nextcloud, Office on OnlyOffice, Archive on Piler.

| What | Route | Size |
|---|---|---|
| Mail, calendars, contacts | Works now as an Other account (IMAP, SMTP, CalDAV, CardDAV); untested | Done, check it |
| Tasks | CalDAV `VTODO`, the same Tasks view other servers need | Medium |
| Everything Exchange-like: notes, free/busy, company address list, automatic replies, shared calendars, delegates | EWS, the same backend as on-prem Exchange (Phase 6) | Large |
| Meet | A "Add meeting link" button (a room address put in the event) and Join on events; the call runs in the browser | Small |
| Files | Large attachments as share links (Nextcloud's share API) | Medium |
| Chat, Office, Archive | Their own web apps; links at most | Not worth it |
| MAPI/HTTP or EAS | MAPI is Outlook's own protocol family, dozens of specifications; EAS is a phone protocol under Microsoft's licence | Not worth it |
| Graph | grommunio Next talks Graph to the server, a tech preview in 2024; if it opens to other clients, `sm-graph` could point at it | Watch |

Sources: [architecture](https://docs.grommunio.com/admin/architecture/), [features and FAQ](https://ng.grommunio.com/features/), [EWS status](https://grommunio.com/blog/grommunios-exchange-web-services), [components](https://docs.grommunio.com/admin/introduction/), [grommunio Next](https://admin-magazine.com/Articles/A-feature-rich-drop-in-replacement-for-Microsoft-Exchange/(offset)/6), [groupware clients](https://docs.grommunio.com/user/groupware/).

## Web app (after everything above)

A self-hosted web UI for mail, calendar and contacts on the same engine, shipped as one Docker image. No server parts: it talks to whatever servers the desktop app talks to.

| What | Route | Size |
|---|---|---|
| One engine per signed-in user | Each user is a portable profile unlocked with its master password; no keyring; idle engines stop | Medium |
| API | HTTP for `Command`, a WebSocket for `Event` | Small |
| Web UI: mail, calendar, contacts | Rust (Leptos or Dioxus, sm-core shared in the browser, if it builds for WebAssembly) or TypeScript (faster to polish, logic written twice); decide first | Large |
| Showing HTML mail safely | Cleaned HTML in a sandboxed iframe with a strict content policy | Medium, security-critical |
| Google and Microsoft sign-in | A redirect to the server's own address; each install registers its own app | Small |
| Docker image | One binary, the static UI, a data volume | Small |
