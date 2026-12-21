# Project Plan — Cross-Platform Mail, Calendar & Contacts Client

Name: **Sirona Mail** (crates `sm-*`, binary `sironamail`)
Owner: Roland
Status: Phase 1 (read-only IMAP), with read-only CalDAV/CardDAV pulled ahead so iCloud works as the first real account; Gmail second, signed in through the browser (OAuth2)
License: **GPL-3.0-or-later**
Features still missing, compared with other apps, and their order: `FEATURES.md`

---

## 1. Goal

An Outlook-style desktop client in Rust: email, calendar and contacts in one app, fast and native-feeling, platform independent (Windows, Linux, macOS).

Supported account types:

- Standard IMAP/SMTP (any provider, including self-hosted Dovecot/Postfix)
- Gmail (IMAP/SMTP with OAuth2; calendar/contacts via CalDAV/CardDAV)
- Microsoft 365 (Microsoft Graph for mail, calendar, contacts)
- On-prem Exchange (EWS)
- CalDAV/CardDAV servers (SOGo, Nextcloud, Radicale, etc.)
- JMAP (later phase)

---

## 2. Key Decisions

| Area | Decision |
|---|---|
| Language | Rust |
| UI | GPUI Kit 0.7.3 with Spark Commander's patches and the desktop's look, from [gpui-helper](https://github.com/remoxio/gpui-helper) pinned to one commit (`[patch.crates-io]` plus `desktop-look` and `gpui-look`): colours, fonts and controls of Breeze, libadwaita, Windows 11 or macOS, KDE's Qt style drawing the controls where `desktop-look-qt` was built. `.cargo/local.toml` (not committed) points it at a checkout beside this one, as gpui-helper's README shows. One icon set across the app: Lucide (GPUI Kit's bundled catalog, also used by its own controls and for the accounts' icons); Tabler only for an icon Lucide lacks |
| HTML email bodies | Blitz (pure-Rust HTML/CSS engine, Stylo + Taffy + Vello CPU) in `sm-html`, drawn into the reading pane: no JavaScript, nothing fetched unless allowed; chosen over a `wry` webview, which cannot embed under Wayland |
| Composer | Plain text in GPUI Kit's multi-line text box for now; rich text still open (no webview under Wayland, see §11) |
| IMAP | `async-imap` on tokio; TLS by rustls with the system's root certificates (`rustls-native-certs`) |
| CalDAV / CardDAV | Own client in `sm-dav`: `reqwest` 0.12 (rustls with ring and the system's root certificates), `roxmltree` for reading multistatus replies, `calcard` for iCalendar/vCard and recurrence expansion |
| Accounts until the setup screen | `accounts.toml` in the profile folder; passwords and refresh tokens in the profile's encrypted `secrets.toml`, saved once the server accepts them |
| Profile | One folder holds everything (`accounts.toml`, `settings.toml`, `secrets.toml`, `profile.toml`, `sironamail.db`, `pictures/`, `attachments/`): `--profile <folder>`, `SIRONAMAIL_PROFILE`, else the system data folder (`~/.local/share/sironamail`, `%APPDATA%\sironamail`, `~/Library/Application Support/sironamail`); locked against a second instance; files from `~/.config/sironamail` moved in once. Secrets encrypted with a data key (XChaCha20-Poly1305) kept in the OS keyring as `profile-key:<id>`; an optional master password (Argon2id) wraps that key inside the profile, so a restored profile asks it once and continues. Older per-account keyring entries move into the vault on first use. Settings › Profile: Back up profile… (consistent `VACUUM INTO` copy), set / change / remove the master password, forget it on this computer. The reusable spec is `secrets/portable-profile-spec.md` (local only) |
| Local storage | SQLite through `rusqlite` (bundled SQLite) in `sm-store`; the engine answers from it first and syncs in the background. The cache stays unencrypted, as in Thunderbird and Apple Mail (disk encryption covers it); only secrets go through the vault |
| Full-text search | `tantivy` |
| Microsoft 365 | Microsoft Graph only (EWS is retired in Exchange Online from October 2026) |
| On-prem Exchange | EWS via Thunderbird's `ews-rs` crate (MPL-2.0) |
| License | GPL-3.0, enforced with `cargo-deny` in CI |

### Alternative considered

C#/.NET + Avalonia with MailKit/MimeKit, Microsoft.Graph SDK and the EWS Managed API. Stronger out-of-the-box Exchange support and a larger control set, but heavier and would require rebuilding the native themes in XAML. Rejected in favor of Rust/GPUI unless Exchange support turns out to dominate the effort. A C# out-of-process sync daemon with a Rust UI over gRPC remains a fallback; an in-process C#/Rust FFI design is ruled out.

---

## 3. Architecture

```
┌──────────────────────────────┐
│ app (GPUI)                   │
│  views, themes, webview host │
└──────────────┬───────────────┘
               │ commands / events (channels)
┌──────────────┴───────────────┐
│ engine                       │
│  account manager, scheduler, │
│  offline queue, notifications│
└──┬──────┬──────┬──────┬──────┘
   │      │      │      │
 store  search  auth   protocol backends
 SQLite tantivy oauth2  imap · smtp · graph · ews · dav · jmap
               keyring
```

Principles:

- The engine is UI-agnostic and talks to the UI only through a message-based API (commands in, events out). This keeps the option open to move it to a separate daemon process later without redesign.
- GPUI has its own executor; protocol crates are tokio-based. Run a tokio runtime on dedicated background threads inside the engine and bridge to GPUI via channels.
- Every protocol backend implements common traits (`MailBackend`, `CalendarBackend`, `ContactBackend`) so the engine and UI are backend-independent.
- The local store is the source of truth for the UI; backends sync into it. The UI never waits on the network.

### Cargo workspace layout

```
crates/
  sm-core     domain types, backend traits, errors
  sm-store    SQLite schema, migrations, queries
  sm-search   tantivy index and query
  sm-auth     OAuth2 flows, token refresh, keyring storage
  sm-mime     parsing/building wrappers, TNEF, sanitizing
  sm-html     HTML mail rendering (Blitz) into image tiles, link areas and text positions
  sm-imap     IMAP sync backend
  sm-smtp     SMTP send backend
  sm-graph    Microsoft Graph backend
  sm-ews      EWS backend (on top of ews-rs)
  sm-dav      CalDAV/CardDAV backend
  sm-jmap     JMAP backend
  sm-engine   orchestration, scheduling, offline queue
  sm-app      GPUI application
```

Each crate is added in the phase that first puts code in it. So far: `sm-core`, `sm-auth`, `sm-imap`, `sm-dav`, `sm-store`, `sm-html`, `sm-engine`, `sm-app`.

### Database conventions

- Singular table names: `account`, `folder`, `message`, `message_body`, `attachment`, `thread`, `calendar`, `event`, `address_book`, `contact`, `sync_state`, `outbox_item`.
- Per-backend sync cursors live in `sync_state` (IMAP UIDVALIDITY/UIDNEXT/HIGHESTMODSEQ, Graph delta links, DAV sync tokens/ETags).

---

## 4. Available Rust Crates (use as-is)

| Area | Crates |
|---|---|
| IMAP | `async-imap`, or `imap-codec` + `imap-next` |
| SMTP | `lettre` |
| JMAP | `jmap-client` |
| MIME | `mail-parser`, `mail-builder`, `encoding_rs` |
| OAuth2 | Own code in `sm-auth` on `reqwest` and `ring` (PKCE, random state, loopback redirect, token refresh) instead of the `oauth2` crate: the flow is a few requests and `ring` is already in the tree through rustls. XOAUTH2 through `async-imap`'s `authenticate` |
| iCalendar / vCard | `calcard` |
| Recurrence / timezones | `rrule`, `chrono-tz` |
| Microsoft 365 | `graph-rs-sdk` or `reqwest` against Graph REST |
| EWS | `ews` (thunderbird/ews-rs, MPL-2.0) |
| OpenPGP | `sequoia-openpgp` |
| S/MIME (low level) | RustCrypto `cms` |
| TLS / HTTP / XML | `rustls`, `reqwest`, `quick-xml` |
| Storage / search | `rusqlite` or `sqlx`, `tantivy` |
| HTML | `blitz-dom`, `blitz-html`, `blitz-paint`, `anyrender_vello_cpu` (pinned beta); `ammonia` (sanitize) if HTML is ever passed elsewhere |
| OS integration | `keyring`, `notify-rust` |
| UI | `gpui` |

---

## 5. Port or Reference from Other Projects

All sources below are GPL-3.0 compatible. Keep upstream copyright and license notices in `THIRD_PARTY_LICENSES`. Ported MPL-2.0 files stay MPL-2.0 individually.

| Source | License | What to take |
|---|---|---|
| MailKit | MIT | IMAP server quirk handling (Gmail, Exchange IMAP, Yahoo, Dovecot), missing SASL mechanisms (NTLM, SCRAM), malformed-message test cases |
| MimeKit | MIT | TNEF (`winmail.dat`) parser; high-level S/MIME sign/encrypt/verify workflow on top of `cms` |
| Thunderbird | MPL-2.0 | IMAP edge cases, CalDAV/CardDAV and calendar logic, ISPDB autoconfig data |
| DAVx⁵ | GPL | CalDAV/CardDAV sync logic (ETag handling, sync-collection, conflict cases) |
| Geary | LGPL | Desktop IMAP sync engine design |
| CLDR | Unicode | Windows → IANA timezone mapping (Exchange/Graph send Windows zone names) |

Rules:

- Never port GPL-2.0-only code.
- Port targeted pieces idiomatically; do not do line-by-line ports of whole libraries.

---

## 6. Build Ourselves

- CalDAV/CardDAV client: PROPFIND/REPORT, sync-collection (RFC 4791, 6352, 6578), using `libdav` and DAVx⁵ as reference
- Sync engine: IMAP UID/MODSEQ sync with IDLE, CONDSTORE/QRESYNC; Graph delta queries; offline change queue; conflict resolution
- Account auto-setup: Mozilla ISPDB autoconfig, Microsoft Autodiscover, manual fallback
- Composer: rich text in webview, reply/forward quoting, inline images, attachments, drafts
- Invitations (iMIP): REQUEST / REPLY / CANCEL handling between mail and calendar
- OS integration: `mailto:` handler, default mail app registration, tray, unread badge, notifications
- Packaging and updates per platform

---

## 7. Milestones

### Phase 0 — Bootstrap
- Cargo workspace: `sm-core`, `sm-app`
- License file, `Cargo.toml` license field; `THIRD_PARTY_LICENSES` with the first ported code
- `cargo-deny` license policy (section 9)
- TeamCity builds for Windows, Linux, macOS (`.teamcity/settings.kts`); `cargo deny check licenses`, `cargo clippy`, `cargo test`
- GPUI shell window, light/dark: new-Outlook layout mockup with sample Outlook, Gmail and iCloud accounts: accounts in a VS Code-style activity bar (own colour, icon and unread badge), Mail / Calendar / Contacts as the desktop's view switcher (Windows 11: left, recessed, short accent bar; Breeze: square, accent top line; Adwaita: rounded, centred; macOS and others: compact segmented control) at the top of the content area (GPUI Kit's large segmented tabs, each at least 112 px wide), the tab's own search box at the right of its toolbar (Ctrl+K), unread counts on the activity bar shortened (8.8k, exact in the tooltip), selections in the system accent, the activity bar, the tabs and the toolbar in the desktop's bar colour (KDE's header colour, as Spark Commander's menu bar and toolbar) and the side pane in its sidebar colour, the main window's size and place kept in the profile's `window.toml` as Spark Commander keeps its own (x, y, width, height, maximized, the display by UUID; full screen comes back maximized; on X11 without the frame, which the window manager adds again; at least 800 × 500), saved half a second after it stops changing and opened there at the next start, or centred at the default size when no display shows it any more (Wayland lets the compositor choose the position); each account keeps its place (its folder, the message open, its message tabs, the message list's and reading pane's scroll, the calendar's week and the grid's scroll, the contact open and the contact list's scroll), back as it was on switching to it, and across restarts: at close the account open, the tab and every account's place go to the profile's `session.toml` (accounts by address, folders, messages and contacts by the server's ids) and the app opens there again once the account's folders arrive; a place whose folder is gone starts over on the Inbox; an account not visited yet opens on its Inbox, this week and no contact; the tab (Mail, Calendar, Contacts) stays as it is; a short slide on switching tab or account (the content fades in and slides 48 px sideways for a tab, coming in from the side of the tab chosen, and 32 px vertically for an account, moving down when going down the bar and up when going up; 240 ms, clipped to the content area; the account's mark grows; none when motion is reduced), list titles without the account's address repeated, the system's own window title bar (an empty drawn one only where the desktop has none, e.g. GNOME), the desktop's look, a cog at the foot of the activity bar opening a menu as VS Code's (Accounts…, Add account…, Settings… with Ctrl+,, About Sirona Mail), a Settings dialog its pages in a list on the left and each page's settings in titled groups on the right, as Spark Commander's, and like all the app's dialogs built on gpui-helper's shared `gpui_look::dialogs` as Spark Commander and Water Data Studio do: its own window on Linux and macOS, in the window on Windows, OK, Cancel and Apply in the desktop's order (OK first on KDE and Windows), each change applied at once with no buttons on GNOME as its preferences, questions as libadwaita's alerts there (theme System / Light / Dark, mark as read after N seconds, always show pictures; kept in the profile's `settings.toml`; a Profile page for backup and the master password), the selected account's folders (Outlook's counts: Drafts and Junk show everything in them, grey in brackets, the rest their unread count in the accent colour; names not bold), message list (when an update of the open folder brings or takes messages, new ones open in their place and gone ones fade and close where they were, a date heading coming or going with its rows when they all do; 250 ms, none when motion is reduced, none on opening a folder or in search results; gone rows close from their height as last drawn, as gpui-helper's `MotionReveal` knows a height only from its own last frame), reading pane (messages in tabs, drawn as Spark Commander's terminal tabs: GPUI Kit's small tab bar, no icons, the desktop's own close button (Breeze's drawn one where the toolkit draws it, else ×) placed as on that desktop; each message in one tab only: a click, middle click or double click on one already open shows its tab; a new tab only for another message than the first tab's, an empty first tab taking it instead; middle click on a row opens one behind, a double click or the row's menu (Open in new tab) opens and shows it, a row dragged onto the reading pane opens there, a "Drop here to open in a new tab" strip showing while it is dragged; the tab bar shows once a second tab is open, growing in (200 ms) and closing (150 ms) with a fade, as the list's rows with gpui-helper's `MotionReveal`, eased out, none when motion is reduced, the first tab always the list's message, which a click in the list brings forward; each tab keeps how far it was read, its body drawn again when shown; × or middle click on a tab, Ctrl+W, close it, the neighbour showing; Ctrl+Tab and Ctrl+Shift+Tab go round; a tab closes when its message leaves its folder; the toolbar's Read / Unread and marking as read act on the tab shown; tabs belong to the account and come back after a restart), 

### Phase 1 — Read-only mail (IMAP)
Started: `MailBackend` trait (folders, latest 200 messages, plain-text body), `sm-imap` (password login, SPECIAL-USE roles, unread counts by STATUS, nothing marked read), `sm-engine` (one task per account, sign-in prompt, the profile and its secrets vault), the window fed by its events. `sm-store` keeps the last folder tree, message lists, opened bodies, calendar weeks and contacts in SQLite (`account`, `folder`, `message`, `message_body`, `calendar`, `event`, `contact`, `sync_state`); the engine sends the stored copy first, then the synced one. Special folders found by name when the server does not mark them; iCloud's Notes folder hidden. Each account runs separate workers (folder list, message list and bodies on a second IMAP connection, calendar, contacts); unread counts are pipelined STATUS commands, message lists fetch only From/Subject/Date, and opening a message downloads only its text part. Commands go out at once (`TCP_NODELAY`: a command written in pieces otherwise waited for the server's acknowledgement, 40 ms on every command). `SIRONAMAIL_TIMING=1` prints each step's time on stderr: IMAP sign-in and every command with its server, every Graph request, token renewals, and each action's total with its account.

- Manual account setup, then autoconfig. Manual setup started: **+** in the activity bar and the cog's Add account… open the account dialog over the window that asked. The cog's Accounts… opens the Account Manager: a table of the accounts in `accounts.toml`'s order (provider logo and name, address, a tick per tab (Mail, Calendar, Contacts; the columns, the Services step's choices and the switches in `accounts.toml` follow the tab list, so a new tab needs its switch, description and provider rules in one place, `account_dialog::switches`), status: Connected, Connecting…, Sign-in needed, Signing in…, Failed with its reason as tooltip, Not opened yet for an account without mail, Off), a row picked by click and edited by double click, a ⋮ menu per row (Edit…, Automatic replies… for Gmail, Remove…), and Add account…, Edit…, Remove…, Move up, Move down and Close under it. A tick the provider can't have is greyed out with the reason as tooltip (AOL's Calendar and Contacts, Yahoo's Contacts, Other's without a server). Ticks and moves are written at once (`mail = false` in `accounts.toml`; `move_account` swaps the two tables and their positions, so comments go with their account) and the accounts start again a second after the last change, not during a send. An account with Mail off starts no mail connection (the engine drops everything but calendar, contacts and sending for it); one with nothing on leaves the activity bar; the view tabs show only what the open account has; the window moves off an account or view just turned off, and says so when no account brings anything. Adding is a wizard in four steps (Provider, Connect, Services, Finish; a stepper over the page, Back, Next and Cancel in the desktop's order, Enter going on, a double click on a provider too, each step checked before the next and a problem found at Finish taking it back to its step): the provider from a list with its logo (Google, Microsoft, Apple iCloud, Yahoo Mail, AOL Mail, Fastmail, Other; logos served from `assets/logos` by the app's own asset source before GPUI Kit's icons, Apple's and Other's in the text's colour; Yahoo's, AOL's and Fastmail's stand-in letter tiles until their press-kit files, as Simple Icons removed them at the brands' request), then the address and sign-in, then Mail, Calendar and Contacts, at least one (`mail = false`, `calendar = false`, `contacts = false` in `accounts.toml`, Outlook's too; Other's take their CalDAV and CardDAV addresses there), then name, colour and icon; editing shows the last three on one page with Save; Gmail and Outlook take the app registration's client ID (and Google's secret), filled from another account of the same provider, and sign in in the browser afterwards; iCloud an app-specific password and, for calendars and contacts, the Apple Account when it differs; Yahoo, AOL and Fastmail an app password, their IMAP, SMTP, CalDAV and CardDAV servers known (AOL offers no CalDAV or CardDAV, so its Calendar and Contacts are off; Yahoo's CardDAV is abandoned (DAVx⁵ calls it discontinued), so its Contacts is off; untested against them); Yahoo's "Draft" and "Bulk Mail" taken as Drafts and Junk when unflagged; Other the address and password, then its servers looked up in Thunderbird's order (`sm-engine` `autoconfig`: `autoconfig.<domain>` over HTTPS, the domain's `.well-known/autoconfig`, Thunderbird's ISPDB, then the first MX host's parent domains in the ISPDB, without a public suffix list; the first IMAP and SMTP server over TLS with a password, `%EMAILADDRESS%`-style user names, and CalDAV/CardDAV when the file has them; IMAP at Gmail or Microsoft 365, or MX at Google or outlook.com, switches to their sign-in), filled in for checking with where they came from, and asked by hand when nothing is found (IMAP and SMTP server with port, STARTTLS guessed from 25 and 587, TLS otherwise, and user name); for all, the account's name, the name on sent mail, a colour (eight) and an icon: ten Lucide ones, the provider's logo in white, up to three letters ("G", "iC"), a picture from a file (PNG, JPEG, ICO, GIF or WebP) or the website's own icon at the address's domain (its page's icon links, then `apple-touch-icon.png` and `favicon.ico`, asked of that site only; SVG-only icons not yet), both fitted into 64 px and kept as PNG in the profile's `icons` folder under their content's hash (`icon = "text:iC"`, `"logo:gmail"`, `"picture:<hash>.png"` in `accounts.toml`), shown on a white tile. The address is fixed once added (it keys the store, the vault and the session). `accounts.toml` is edited in place with `toml_edit`, so hand-written comments, other accounts and their order stay; colours are written in hex. A change of name, colour or icon shows at once; any other change, an addition or a removal starts the accounts again from the profile in the same window (engine and window state rebuilt as at start, the session kept by address, composers kept and sending from the account their From names; the old engine ends on a thread of its own), which waits while a message is being sent. Removing asks first ("Remove …?", red Remove), then forgets the account's sealed secret, its old keyring entry and everything the store kept for it. Settings › About names the providers' trademarks and says Sirona Mail is not affiliated with them. Not yet: checking the servers before saving, guessing servers by probing (`imap.<domain>`, `mail.<domain>`) and Microsoft's Autodiscover when the lookup finds nothing, a choice of how much mail the first synchronization brings. Proton: only through Proton Mail Bridge (paid plans; local IMAP and SMTP with its own certificate, no CalDAV or CardDAV), so an Other account once its certificate can be trusted. Tuta: no IMAP, SMTP, CalDAV or public API, by design; not possible
- OAuth2 for Gmail and Microsoft 365 IMAP; credentials in the profile's encrypted vault. Gmail done: "Sign in with Google" opens the system browser with PKCE and a `127.0.0.1` redirect; one request asks for mail, calendar, contacts and Gmail's settings; the refresh token goes to the profile's encrypted vault, access tokens are shared by the account's workers, renewed five minutes before they expire and once more when a server refuses one; IMAP signs in with XOAUTH2, CalDAV/CardDAV with a bearer token sent only to the configured host. Gmail's `[Gmail]` folder is flattened and ordered like Gmail on the web (Inbox, Starred, Important, Sent, Drafts, All Mail, Spam, Trash, then labels). The OAuth client ID comes from `accounts.toml` until a released build carries its own verified one
- Folder list, message list with virtualization, threading
- SQLite store, incremental sync, IDLE. New mail: each account has one more connection that waits in the inbox (IMAP IDLE, renewed every 5 minutes, as home routers drop quiet connections; a server without IDLE is asked every 5 minutes instead; Outlook through Graph every 2 minutes, as Graph tells of new mail only to a web server); when it hears of a change the app refreshes the folder counts and the inbox, whose new rows open in place. Its errors stay quiet (the other connections report them), it waits 5 s, doubling to 5 minutes, and starts again at once on a new password or a retry. Refreshing the folder that is already open asks NOOP for what changed instead of opening it again. Gmail stays on IMAP (decided 2026-12-03): Google's REST quota since May 2026 is 6,000 units a minute per user, with a message's headers at 20 units and a whole message at 60, so a first look at 200 messages would take two thirds of a minute's allowance; IMAP has no such limit. Instead, Gmail's label counts are asked only for what its web page counts (Inbox, Drafts, Spam and the user's labels; All Mail, Important, Starred, Sent and Trash were the slow part), and search takes Gmail's own words (`from:`, `has:attachment`, `older_than:1y`) through `X-GM-RAW`. Not yet: CONDSTORE (Gmail has no QRESYNC to report deletions, so it adds commands whenever something changed; worth it only for big folders that did not), QRESYNC elsewhere, Graph delta queries
- Gmail settings through the Gmail API (`sm-gmail`), the only REST calls to Gmail, each a few quota units: the addresses Gmail lets the account send as (`settings/sendAs`, unverified ones left out), asked once per start; the composer's From becomes a choice of them, Gmail's default first, each with its name (accounts.toml's `sender` first for the account's own address, Gmail's name first for the others, then the computer user's) and its signature as plain text under a `-- ` line, swapped with the address while it is still at the end of the text. Automatic replies (Gmail's vacation responder, `settings/vacation`) in the Account Manager's ⋮ › Automatic replies… for Gmail accounts: on/off, first and last day (whole days in local time), subject, message, only to contacts; read afresh on opening, the dialog closing once Gmail took it, its reason shown otherwise. Saving needs the `gmail.settings.basic` permission, now asked for at sign-in; an older sign-in gets "Sign in with Google again …". A reply written in Gmail as HTML is shown as text and saved back as plain text. Not yet: Outlook's automatic replies (Graph `mailboxSettings`), creating send-as addresses
- Read / unread: an opened mail is marked read after the seconds set in Settings (0 = at once, or never), counted from when it is first shown rendered, not from the click (a heavy mail can take seconds to load and draw; resizing or "Show pictures" does not restart it), the toolbar's Read / Unread switches it; the list, folder and activity-bar counts change at once, IMAP `UID STORE ±FLAGS.SILENT (\Seen)` (the folder SELECTed only then, EXAMINEd otherwise), the local store when the server accepted it, or kept for later while it cannot be reached (see the offline queue below)
- HTML viewer (Blitz): HTML part preferred, embedded `cid:` images fetched with it, wide mail shrunk to fit, links open in the browser with the address shown on hover, pictures from the internet blocked until "Show pictures", or always shown by a setting; each picture downloaded once per run (kept in memory up to 128 MB, failures too, so a hanging tracker is asked once), 16 downloads at a time from one queue, the mail drawn after at most 150 ms (enough for pictures kept on disk) and drawn again as slower pictures arrive, at most every 400 ms, keeping the scroll position and the text selection, (a tracking pixel answering in 8.5 s held the Samsung mail for 10 s on every open and resize); pictures also kept on disk in the profile's `pictures/` (files named by the SHA-256 of their address, folder readable by the user only, 512 MB, the least recently used removed at start; failed downloads not kept), so a restart opens mail as fast; dark colours only for mail with its own dark-mode styles; in dark mode a "Light mail" toggle in the Mail toolbar draws every mail light (its dark-mode styles left out, plain-text mail black on white, the whole reading area white, the same size as in dark mode), kept in `settings.toml` and across messages and restarts, the toggle hidden in light mode; mail that names no font shown as Gmail's web page shows it, 13 px Arial with 1.5 line spacing (mail written in Gmail relies on that; the browser default, 16 px serif, made it look unlike Gmail); percentage widths and paddings on table cells turned into pixels before layout (Blitz gets them wrong, which broke MJML hero images); Blitz's `floats` feature on (it is off by default: floated and `align="left"` tables, the usual two-column mail layout, stacked into one column without it); `<link>` stylesheets and web fonts left out, as Gmail does (a web font loaded only in its regular weight showed headings without bold); mail with an XHTML doctype still parsed as HTML, as every mail client does (Blitz would switch to its XML parser, where an unclosed `<meta>` or a pasted `<html>` fragment scrambles the layout); eased mouse-wheel scrolling that honours reduced motion; text selection by mouse drag, a double click taking the word (letters and digits across inline tags, not into the next line or paragraph; a space run or a single sign otherwise), Ctrl+A and Ctrl+C, a right-click menu with Copy and its shortcut (Spark Commander's viewer menu: AppKit's own on macOS, gpui-helper's drawn menu in the desktop's look on Linux and Windows; greyed out with nothing selected), from the text positions Blitz lays out (plain-text mail goes through the same viewer in the app's font and colours). Later: triple-click paragraph selection, selecting while scrolling, remembering "Show pictures" per sender
- Rendering checks: a local corpus of real mail in `secrets/mail-corpus/` (never in the repository; `export.py` copies HTML mail from a profile's cache). `cargo run --release -p sm-html --example corpus -- secrets/mail-corpus [--accept]` draws every mail with Blitz and lists those that look different from the approved images, so a renderer change is checked against all of them, not only the mail it was made for. `compare.py` there draws the corpus with Chromium (Gmail's engine), Blitz and Servo, offline, and scores each against Chromium. First result (24 mails, 2026-12-02, pictures not loaded): Blitz 4.8 %, Servo 4.1 % of pixels unlike Chromium, the gaps mostly how each engine draws a picture that did not load; Servo's embedding alone is 119 MB on disk against Blitz's 20 MB. Blitz stays the renderer until a corpus run says otherwise
- Attachments, Apple Mail's way: listed with the body (name, type, size; kept in the store's `attachment` table), downloaded only when opened or saved, each into its own folder in the profile's `attachments/` (named by the SHA-256 of account, folder, message and part) under the name it was sent with, made safe (no path separators, control or Windows-reserved characters, no leading dot, at most 200 bytes), read-only so an app that opens it saves changes elsewhere, opened again from there without downloading; 1 GB, the oldest downloads removed at start. Shown as chips under the message header (type icon, name, size, a Save… button); a click opens the file in its usual app, except files that run code (`.exe`, `.msi`, `.bat`, `.js`, `.sh`, `.desktop` and the like, as Outlook blocks them), which only Save…; the save dialog is the system's. Downloads go through the account's folder worker, so a large one does not hold up opening messages. IMAP: every non-text part, and inline pictures the HTML does not use, with names decoded from their MIME headers (RFC 2047 and 2231), fetched in the same request as the text, saved byte for byte (base64 and quoted-printable decoded); Graph: file and attached-item attachments (the latter as `.eml`), not links to cloud files, saved from `/$value`. Later: drag out, preview, opening a message's whole attachment set, a message that is a single attachment
- Full-text search, always within the open tab: Mail searches mail, Calendar events, Contacts contacts; results are never mixed across tabs. Each tab keeps its own search box and query under the tabs. Done so far: Mail asks the server (IMAP `UID SEARCH`, every word must match anywhere in the message, non-ASCII words sent as UTF-8 literals) in the open folder, newest 200 hits, typing waits 400 ms; Calendar loads one year back and one year ahead once and filters titles and locations, a hit opens its week; Contacts filters name, organisation, addresses and phone numbers. Later: all folders at once, a local `tantivy` index for offline search

### Phase 2 — Compose and send
- SMTP send, outbox with offline queue
- Composer, reply/reply-all/forward, attachments. Started: "New mail" (Ctrl+N) opens a composer window of its own (Thunderbird's and Apple Mail's way; it keeps no state in the main window, and several can be open), From the open account (the computer user's full name, or `sender` in `accounts.toml`), To, Cc, Bcc on demand, Subject, a plain-text body; addresses as typed (`Name <a@b>`, commas or semicolons), a wrong one named and its line focused; "Send without a subject?" asked; files added by Attach file (the desktop's file chooser) or dropped on the window, shown as chips with type icon, size and remove; Ctrl+Enter sends; the window closes once the server took the message, a failure stays in it with the server's reason; closing a written message asks "Discard this message?", as there are no drafts yet. Each account sends on a worker of its own, so a large upload holds up nothing else; the files are read when the message goes out. IMAP accounts send through SMTP (`sm-smtp`: the message built by `mail-builder`, Message-ID on the sender's domain, not the computer's name; Bcc only in the envelope; sent by `lettre` with the system's root certificates, the IMAP password or OAuth token, XOAUTH2 for Gmail; Gmail's and iCloud's servers known, others named by `smtp = { host, port, security = "tls" | "starttls", username }` in `accounts.toml`); then the copy goes to Sent by `APPEND`, unless the server filed one itself (Gmail always does; otherwise the Sent folder is searched for the Message-ID first, as iCloud may do it too); a failed copy is told, the message being out. Graph sends through a draft (`POST /me/messages`, attachments under 3 MB in one request each, larger ones by an upload session in 3.125 MB pieces without the token, then `/send`, which keeps the copy in Sent Items), the draft deleted when a step fails. Reply, Reply all and Forward (toolbar and reading pane, on the message shown, once its body is in): To and Cc from Reply-To or From and the original's To and Cc, the account's own addresses left out of Reply all, a reply to one's own message going to its recipients; "Re:" or "Fwd:" unless already there; the cursor above the signature and the quote ("On <date>, <sender> wrote:" and "> " lines; Forward's header block and text), the original's attachments forwarded as removable chips; closing asks only once something changed. The reply headers (From, Reply-To, To, Cc, Message-ID, References) come with the body (IMAP `HEADER.FIELDS` in the same fetch, Graph's fields) and are kept with it in the store (`headers`, schema 5; bodies kept before are fetched again). SMTP sets In-Reply-To and References; IMAP fetches the forwarded parts itself at sending; Graph sends through its own `createReply`, `createReplyAll` or `createForward` draft (threaded, its attachments copied), patched with the composer's recipients, subject and text, the attachments not kept and inline ones removed. Tested against local stand-ins for SMTP, IMAP and Graph only. Next: drafts, recipient suggestions from contacts, choosing the From account in the composer, replying from the alias the mail came to, marking the original answered, HTML replies
- Drafts and Sent saved via IMAP
- Flags, move, delete, archive (offline-capable). Done, online: Delete (to Trash; in Trash for good, asked first), Archive (Archive, or Gmail's All Mail), Report (to Junk; "Not junk" there, back to the Inbox), Move (the toolbar's folder list, or rows dragged onto a folder in the side pane), Flag (all, unless all are flagged; a red flag on the row; IMAP `\Flagged`, Graph `flag`, kept in the store). They act on the tab shown, else on the list's selection: Ctrl+click adds or takes one, Shift+click a range, Ctrl+A all, several selected show their count in the first tab; the right-click menu acts on the row, or on the selection it is part of. Delete or Backspace and E (archive) in the list or the message; Up and Down open the next or previous message, Shift with them grows the selection from where it started, Home and End go to the first and last (the row scrolled into view; the list's rows are the scroller's own children for that). Rows go at once (the list's animation), the next message opening in place of the one shown; a toast says where they went with Undo for 5 s, after which the server is told (IMAP `UID MOVE`, else `COPY`, `\Deleted` and `UID EXPUNGE` with UIDPLUS or `EXPUNGE`; Graph `move`, `DELETE` and the flag's `PATCH` 20 to a `$batch`, throttled ones asked again after their `Retry-After`); lists coming meanwhile leave them out, the store forgets them once moved, and a refusal brings them back with the reason. Closing the window sends the waiting moves first and closes on the answers, at most 3 s. Opening the folder mail was moved to sends the waiting move at once (its toast goes), so the folder's list, asked after it on the same connection, brings the mail; it is not shown there before the server has it, as IMAP gives it a new id only then. Offline queue: a read, flag, move, delete or label change the server cannot be reached for (connection refused or dropped, no address, no answer in 20 s to an IMAP connect, Graph and token requests that cannot connect or time out; `Error::Offline`, apart from refusals) is kept in the store's `waiting` table, the store and the window carrying on as if it was done; later changes wait behind it, in order; they are sent first when the account's message connection is next used, or every minute while some wait, then the folder counts and the inbox are asked again; one the server refuses then is dropped (a refused move says so); they survive a restart. Moved mail shows in its new folder once the server has it. Gmail's labels (accounts with All Mail and no Archive folder): Archive takes the Inbox label away (`UID STORE -X-GM-LABELS (\Inbox)`), so outside the Inbox the mail stays where it is, with "Archived."; the toolbar's Label adds one of the user's labels (`+X-GM-LABELS`), the mail staying, and in a label offers "Remove “name”", which moves it to All Mail (Gmail takes that label away) with Undo. Not yet: Gmail labels shown on the rows or ticked in the menu, the moved mail shown in its new folder while offline

### Phase 3 — Calendar (CalDAV)
Started early, read only, iCloud first: `CalendarBackend` trait, `sm-dav` discovery (current-user-principal, calendar-home-set), event calendars, calendar-query by week plus multiget, recurrences expanded on the client; week view with all-day row and overlapping events side by side. Each calendar in the side pane has a tick in its colour; unticking leaves its events out of the week and the search, remembered per account (`hidden` in `session.toml`). A click on an event opens its card beside it, as Outlook's peek (GPUI Kit's popover with an arrow; to the right of Monday to Thursday, to the left of Friday to Sunday, under all-day events; Escape or a click outside closes it, the chip darker while it is open): title and when in one line, Join for an online meeting (Graph's `onlineMeeting.joinUrl`, CalDAV's `CONFERENCE` or `X-GOOGLE-CONFERENCE`, else the first Teams, Meet, Zoom, Jitsi, Webex, Whereby or GoTo link in the place or notes), Repeats, place, calendar, the organizer and each attendee with their reply (Accepted, Tentative, Declined, No reply; twelve, then how many more), and the notes as text (Graph asked for text bodies). Events carry their server id (a CalDAV resource's address, a Graph event's id) for editing; the store keeps the details (schema 8 rebuilds the event cache, refetched once). Search also looks in the notes. New event (the next full hour today, else 9:00 on the shown Monday), a double-click on an hour or on the all-day row, and Edit or Delete on the card open the editor (title, calendar, all day, start and end with GPUI Kit's date picker and time field, place, notes; moving the start moves the end with it). Events without invited people are edited (invitations come with their step, as a change there reaches others). Repeating events: the editor's Repeat offers every day, weekday, week, month or year (a rule it cannot show, such as every second week or one with an end, is kept as it is); Edit, Delete or a drag on an event of a series asks whether for this event or all events. For one event, CalDAV adds a copy with RECURRENCE-ID (or changes the one there) and a delete adds EXDATE; Graph changes or deletes the occurrence. For all, CalDAV changes the series and the events changed one by one; Graph its series master. A new time or rule for all moves the series as the shown event moved, in local time, and drops the events changed or left out one by one, as Outlook does. New and changed times go out in the computer's zone with its VTIMEZONE, so a weekly 9:00 stays at 9:00 across summer time. An event (or a whole series) moves to another calendar: CalDAV puts its file there and deletes it here; Graph, which cannot move events, makes a copy there and deletes this one. On the week grid an event drags to another time or day, its lower edge to another end, and a drag over empty hours opens the editor for that time; all in quarter hours, the place shown while dragging. The card opens on click rather than press so that a press can start a drag. Schema 10 keeps each event's rule, refetching the cached weeks once. A save sends only what changed: CalDAV rewrites those properties in the event's own file and keeps the rest (alarms, the zone of unchanged times, unknown properties), bumping SEQUENCE; Graph gets a PATCH of the changed fields, times in the computer's zone. Each event keeps the server's version (CalDAV's ETag, Graph's `@odata.etag`) and a save or delete goes `If-Match` it, so a change made elsewhere meanwhile is refused (412; Graph's 409 too) and the week is fetched again; a delete of an event already gone counts as done. Calendars the account cannot write to (CalDAV's `current-user-privilege-set`, Graph's `canEdit`) are not offered and their events have no Edit or Delete (schema 9 keeps both, refetching the cached weeks once). Calendars are managed from the side pane: + beside MY CALENDARS adds one, a right-click on a writable one offers Edit… (name and colour) and Delete… (asked first); the colours are Graph's nine presets for every account (`sm_core::CALENDAR_COLORS`), so Outlook keeps exactly the one picked. CalDAV adds with MKCALENDAR (events only) under the calendar home, renames and recolours with PROPPATCH (`displayname`, Apple's `calendar-color`; a 207 that refuses a property counts as failed) and deletes the collection; Google's CalDAV makes no calendars, so Google accounts go through the Calendar API with the same sign-in (`calendars` to add, rename and delete, the colour in the user's `calendarList`); Graph posts, patches and deletes `me/calendars`. A change sends only what differs, then the week and calendars are fetched again. Not yet tried against real servers; a server's refusal (a default calendar that cannot go, say) shows as its reason. The + also subscribes to an `.ics` link (https, http or webcal) or adds a country's holidays (Google's public holiday calendars, 37 countries that answer): the link is fetched once through the account's calendar worker before it is kept, so a wrong one is told at once and the feed's own name (`X-WR-CALNAME`) names it when none is typed. Subscriptions are kept on this computer with the account in `accounts.toml` (`subscriptions = [{ name, url, color }]`), not on the server, so the accounts start again after a change; the worker fetches each feed with the account's calendars, again once it is an hour old, keeping the last text while it can't (20 MB at most), and shows it as a read-only calendar whose id is its link behind `subscribed:`; a feed's events are told apart by their UID. Right-click on one: Edit… (name and colour) and Unsubscribe…; the sample accounts keep none. Reminders: an event's reminder is minutes before its start (`reminder`), read from its first VALARM over CalDAV (a duration or a fixed time; one after the start counts as at the start) and from `isReminderOn`/`reminderMinutesBeforeStart` over Graph; changing it in the event dialog (None, at the start, 5 minutes … 1 week; new timed events 15 minutes, as Outlook) replaces the event's alarms with one DISPLAY alarm, or sends the two Graph fields. While the app runs it fetches every account's next two days each quarter of an hour and every 30 seconds shows a system notification (title; days, times and place) for each event whose reminder has come, until five minutes after its start, once per run; clicking it brings the window up on that account's calendar. Not yet: snooze and dismiss buttons, reminders while the app is closed, reminders of tasks. Invitations (iMIP): a message's `text/calendar` part (IMAP: fetched with the text, also when it is an `invite.ics` attachment; Graph: from the MIME of an `eventMessage` only) is kept with the body and shown as a card above it: the event, its place and organizer, and for METHOD:REQUEST Accept / Tentative / Decline, for CANCEL Remove from calendar, for REPLY who answered how. Answering: CalDAV looks for the event's UID in the writable calendars (`calendar-query` with a UID `prop-filter`); found, my ATTENDEE's PARTSTAT is changed there and the server tells the organizer (Google, iCloud, Fastmail, Nextcloud schedule themselves); not found, the invitation goes into the first writable calendar with my answer (not when declined) and the organizer gets an iMIP REPLY by mail: `text/plain` and `text/calendar; method=REPLY` as alternatives, the event with only my ATTENDEE line, sent and filed in Sent as any mail. An account without calendars only mails. Graph finds the event by `iCalUId` and calls `accept`, `tentativelyAccept` or `decline` with `sendResponse`; a cancellation deletes it. Not yet: the answer is remembered only while the app runs (the card does not read my PARTSTAT back), a comment with the answer, proposing a new time, inviting people from the event dialog. Signatures and From: an account's own `signature` (plain text, set in its dialog) goes below new mail after "-- " from any of its addresses, and wins over Gmail's; `aliases` (also in the dialog, "Name <address>" or the address, comma-separated) are more addresses to send from. The composer's From offers the account's addresses (its own, Gmail's send-as, its aliases), then each other account's own; choosing one swaps the signature while it is still as inserted and sends through that account. A reply or forward starts from the own address the mail came to (To or Cc). Sending a reply or forward over IMAP marks the original `\Answered` or `$Forwarded` (Outlook does it itself). Drafts: the composer saves what was written to the account's Drafts folder every 30 seconds while it changes and when its window closes (closing no longer asks); IMAP APPENDs it `\Seen \Draft`, finds it by Message-ID and drops the copy before; Graph makes a fresh draft as for sending and deletes the one before (patching would attach the files again). The trash button asks, then deletes the draft. A message in Drafts shows Edit draft, which opens it in the composer (without adding the signature again); sending it, or saving it again, replaces the saved copy. Not yet: a draft's own attachments are not taken up again, and a reply taken up from Drafts is no longer threaded to its original. Recipient suggestions: typing two letters in To, Cc or Bcc lists up to six people whose name or address has a word starting so — every account's contacts first, then everyone in the From, To and Cc of the mail read here (most often seen first, from the local store); Enter or a click takes one. Spell check: the kit's input already underlines what a `SpellChecker` rejects and offers its guesses and Learn Spelling in the context menu; Sirona's `spelling.rs` gives it the system Hunspell dictionaries (the locale's language, then English) through `spellbook`, loaded off the UI thread, and keeps learned words in the profile's `words.txt`. Quoted lines, what follows the signature mark, and addresses, links and words with digits are not checked.

Desktop presence. New mail: when an Inbox list comes back with unread messages it did not have before, each becomes a system notification (sender, subject, preview), or one "N new messages" when there are more than three; the first list of a folder only sets what was there, and nothing is shown for the Inbox being looked at in the active window. Clicking it brings the window up on that message (tags `mail:{account}:{id}`, beside the reminders' `reminder:` ones). Unread count: the Inboxes' unread total goes out as Unity's `com.canonical.Unity.LauncherEntry` Update signal for `sironamail.desktop`, which KDE's task manager and GNOME's docks show; zbus 5 was already in the build through GPUI. macOS and Windows show no count yet. `mailto:`: the desktop file takes `%u` and claims `x-scheme-handler/mailto`; a link on the command line opens a filled-in composer (To, Cc, Subject, Body; Bcc ignored on purpose). The profile's lock makes a second launch fail, so the running one listens on a Unix socket `door` in the profile and a second launch hands its link over (or an empty line, to only bring the window up) and exits. Windows has no such hand-over yet.

List filters: the funnel in the list's header picks All, Unread, Flagged, Has files or To me, and then shows the filter's name. The open message stays in the list while it is read, so reading in Unread doesn't pull it away. To do this the list carries two more facts per message: whether it has files (Graph's hasAttachments; on IMAP a multipart/mixed Content-Type, as most clients guess it) and its To and Cc addresses (To me is one of this account's own addresses there). Store v13 adds the columns; cached lists stay for offline use and the next fetch fills them in.

Folders: right-click a folder for New folder…, Rename…, Delete folder, and Empty folder on Trash and Junk; the + by FOLDERS makes one at the top. A folder is dragged onto another to go into it, or onto the FOLDERS heading to go to the top. The server's own folders (Inbox, Sent, Drafts, Trash, Junk, Archive) keep their name and place. Delete moves the folder into Trash, as Outlook and Thunderbird do; only one already in Trash, or an account with no Trash, deletes for good, and on Gmail a label is deleted outright since its mail stays in All Mail. All go through one `MailBackend::change_folder(FolderChange)`: IMAP asks `LIST "" ""` for the delimiter, writes names in modified UTF-7, subscribes what it creates and deletes inner folders first, and empties with `\Deleted` and EXPUNGE; Graph uses mailFolders (childFolders, PATCH displayName, move to msgfolderroot for the top, DELETE) and empties with permanentDelete in batches. Folder changes are not queued offline; offline they fail with a note.

- Calendar discovery and sync
- Day/week/month views
- Recurrence and exceptions, timezones
- Event create/edit/delete, repeats (this event or all), moves between calendars, drag on the grid; invitations next
- Meeting invitations (iMIP)

### Phase 4 — Contacts (CardDAV)
Started early, read only: `ContactBackend` trait, address books by addressbook-home-set, cards by multiget, groups skipped; Contacts view with contact list and card; the list draws only the rows on screen (rows of fixed height in rems), so a large address book keeps the tab switch smooth.

- Address book sync, contact editor
- Recipient autocomplete from contacts and history

### Phase 5 — Microsoft 365 (Graph)
Started for Outlook.com and Microsoft 365 alike, reading and, as Phase 2 tells, sending: an account with `oauth = { provider = "microsoft", client_id = "…" }` and no `imap` goes through `sm-graph` (Graph v1.0 over `reqwest`). "Sign in with Microsoft" uses the `common` tenant, PKCE and a `http://localhost:<port>` redirect (the Entra app registration: public client, "Accounts in any organizational directory and personal Microsoft accounts", redirect URI `http://localhost`, delegated `offline_access User.Read Mail.ReadWrite Mail.Send Calendars.ReadWrite Contacts.ReadWrite`); a renewal sends the scopes again and keeps the new refresh token Microsoft returns each time. Folders with their children, Outlook's special folders found by their well-known names in one `$batch`, the ones Graph throttles asked again as for every batch (it runs only about four requests at once per mailbox; a throttled Inbox once lost its role and showed among the other folders) (Inbox, Junk Email, Drafts, Sent Items, Deleted Items, Archive in Outlook.com's order; Outbox and Sync Issues with its subfolders hidden, as Outlook on the web; Notes is not a mail folder, so Graph does not list it); the newest 200 messages; bodies as Graph stores them, inline pictures the HTML uses fetched one by one, other attachments listed and downloaded when opened; read flag by `PATCH isRead`; search by `$search` in the open folder; calendars with their colours, events by `calendarView` (Microsoft expands repeats), all-day ones as local days; contacts of the default folder. `@odata.nextLink` pages followed; a refused token renewed once; throttling (429, 503) waited out as `Retry-After` says, three times. Tested against a local stand-in for Graph; not yet against Microsoft.

Message ids are text in the shared model and the store (Graph's and EWS's ids are; IMAP's UIDs are kept as their digits), the store's cache migrated in place.

- Mail, calendar, contacts via Graph with delta sync
- Categories, focused inbox if feasible

### Phase 6 — On-prem Exchange (EWS)
- EWS backend on `ews-rs`; the same backend serves grommunio (see `FEATURES.md`)
- Autodiscover

### Phase 7 — Security and extras
- S/MIME and OpenPGP
- TNEF decoding
- JMAP backend
- Rules/filters, signatures, templates
- Installers: MSI/MSIX (Windows), Flatpak + RPM/DEB (Linux), DMG (macOS), using the icons in `assets/icons` and `packaging/linux/sironamail.desktop`

---

## 8. Risks and Hard Parts

- Sync correctness (offline edits, conflicts, server quirks) is the largest effort.
- Recurrence exceptions and timezone handling across CalDAV, Graph and EWS.
- Blitz is a beta: pinned to exact versions, upgraded deliberately; layout gaps in unusual mail.
- Rich-text composer quality.
- GPUI API changes driven by Zed; pin the version and upgrade deliberately.
- Microsoft API changes (EWS retirement in Exchange Online, Graph throttling).

---

## 9. License Enforcement

`Cargo.toml`:

```toml
[package]
license = "GPL-3.0-or-later"
```

Setup:

```bash
cargo install cargo-deny
cargo deny init
```

`deny.toml`:

```toml
[licenses]
allow = [
  "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "ISC", "Zlib",
  "Unicode-3.0", "CC0-1.0", "MPL-2.0",
  "LGPL-2.0-or-later", "LGPL-2.1-or-later", "LGPL-3.0-or-later",
  "GPL-3.0-only", "GPL-3.0-or-later", "AGPL-3.0-or-later"
]
```

CI step:

```bash
cargo deny check licenses
```

---

## 10. Working Conventions

- Generated code is comment-free.
- Database tables use singular names.
- Guidance is given command by command.
- Suggestions must fit the architecture in this document; propose changes to it explicitly rather than working around it.
- This file is the living reference: update decisions here as they are made.

---

## 11. Open Questions

- macOS as a first-class target from Phase 1, or later
- JMAP priority (earlier if self-hosted servers support it)
- Rich-text composer: a webview editor cannot embed under Wayland (as for reading mail); the choice is between GPUI Kit's `Editor`/text components grown into a rich-text editor and an HTML editing layer of our own
