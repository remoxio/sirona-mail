# Sirona Mail

A desktop mail, calendar and contacts client in Rust and GPUI, for Linux, Windows and macOS. Licensed GPL-3.0-or-later.
Plans and decisions: [docs/PROJECT-PLAN.md](docs/PROJECT-PLAN.md).

## Run

```sh
cargo run
```

Without an accounts file the window shows sample accounts.

Mail is read, written and printed in Chromium, off-screen (gpui-helper's gpui-web, on CEF). Building needs CMake and Ninja; the first build downloads Chromium into `target/cef`. On macOS it runs only from an app bundle: `packaging/macos/package.sh` builds `target/release/Sirona Mail.app`. On Windows copy the files of `target/cef/*/cef_windows_x86_64` (or gpui-web's `slim.sh` of them) beside `sironamail.exe`.

The app icon is in `assets/icons` (Linux hicolor sizes, Windows `.ico`, macOS `.icns`). On Linux the desktop finds it through a `.desktop` entry named after the app id `sironamail`; for a development build:

```sh
cp -rn assets/icons/hicolor ~/.local/share/icons/
sed -e "s|^Exec=.*|Exec=$PWD/target/debug/sironamail|" -e '$aNoDisplay=true' packaging/linux/sironamail.desktop \
  > ~/.local/share/applications/sironamail.desktop
```

## Accounts

Add an account with **+** in the side bar, or with Add account… on the cog's menu: the provider, then its sign-in, then which of mail, calendar and contacts to bring, then its name, colour and icon. Accounts… on the same menu lists every account with its status: ticks turn its Mail, Calendar and People on or off (greyed out where the provider doesn't offer them), Move up and Move down set the side bar's order, and Edit… (name, colour, icon, the name on sent mail, password, servers) and Remove… act on the picked one. An account with nothing on leaves the side bar, and the Mail, Calendar and People tabs show only what the open account has. Settings (Ctrl+,) is on that menu too. Google, Microsoft, iCloud, Yahoo, AOL and Fastmail need only the address and their sign-in. For any other provider the servers are looked up as Thunderbird does: the domain's own autoconfig file, then Thunderbird's provider database (only the domain is sent), then the domain's mail servers, which also sends a company domain hosted at Google or Microsoft to their sign-in. Only when nothing is found does it ask for the IMAP and SMTP servers, and for calendars and contacts the CalDAV and CardDAV addresses. Removing an account forgets its saved sign-in and the mail kept on this computer; the mail stays on the server.

The accounts are kept in `accounts.toml` in the configuration folder, which can also be edited by hand (the app keeps its comments and the order of the accounts):

| System | File |
|---|---|
| Linux | `~/.config/sironamail/accounts.toml` |
| macOS | `~/Library/Application Support/sironamail/accounts.toml` |
| Windows | `%APPDATA%\sironamail\accounts.toml` |

```toml
[[account]]
name = "Gmail"
address = "you@gmail.com"
color = 0xD93025
icon = "at-sign"
imap = { host = "imap.gmail.com", port = 993, username = "you@gmail.com" }
caldav = { url = "https://apidata.googleusercontent.com/caldav/v2/you@gmail.com/user", username = "you@gmail.com" }
carddav = { url = "https://www.googleapis.com/.well-known/carddav", username = "you@gmail.com" }
oauth = { provider = "google", client_id = "…apps.googleusercontent.com", client_secret = "GOCSPX-…" }

[[account]]
name = "iCloud"
address = "you@icloud.com"
color = 0x30B0C7
icon = "cloud"
imap = { host = "imap.mail.me.com", port = 993, username = "you" }
caldav = { url = "https://caldav.icloud.com/", username = "you@icloud.com" }
carddav = { url = "https://contacts.icloud.com/", username = "you@icloud.com" }
```

- `color` is the account's colour in the side bar, `icon` any [Lucide](https://lucide.dev/icons) icon name.
- IMAP uses TLS unless `tls = false` is given (for a local test server only).
- iCloud's IMAP user name is the part of the address before `@`; if that is refused, the full address.
- `caldav` and `carddav` are optional and bring the account's calendars and contacts. For iCloud their user name is the email you sign in to your Apple Account with, which can differ from the iCloud Mail address.
- `calendar = false` or `contacts = false` leaves the account's calendars or contacts out (for Outlook too, whose come with its sign-in).
- Yahoo (`imap.mail.yahoo.com`), AOL (`imap.aol.com`) and Fastmail (`imap.fastmail.com`) take the full address as user name; their SMTP servers are known, as Gmail's and iCloud's. AOL offers no calendar or contacts server to other apps, and Yahoo's contacts server is abandoned, so People is off for both.
- One password per account serves mail, calendar and contacts.
- The password is asked for in the window and kept in the system's keyring (KWallet or GNOME Keyring, macOS Keychain, Windows Credential Manager) once the server accepts it.
- iCloud needs an app-specific password: account.apple.com › Sign-In and Security › App-Specific Passwords. So do Yahoo and AOL (Account security › Generate app password) and Fastmail (Settings › Privacy & Security › App passwords).
- Accounts with `oauth` sign in through the browser instead ("Sign in with Google"); the keyring keeps the sign-in, not a password.

### Google sign-in

Until a released build carries its own verified Google client, each user creates one (free) in the [Google Cloud console](https://console.cloud.google.com/):

1. Create a project.
2. APIs & Services › Library: enable **Gmail API**, **CalDAV API** and **Google Contacts CardDAV API**.
3. Google Auth Platform › Branding: app name "Sirona Mail" and your email. Audience: **External**, and add your Gmail address under **Test users**.
4. Clients › Create client › Application type **Desktop app**. Copy the client ID and client secret into the account's `oauth` line.
5. Start Sirona Mail, click **Sign in with Google**, choose the account and allow mail, calendar, contacts and Gmail's settings.

Mail itself goes over IMAP; the Gmail API is used only for what IMAP cannot do, a few requests now and then: the addresses Gmail lets you send as (the composer's **From** offers them, each with the name and signature set in Gmail) and the automatic replies (Accounts… › the account's **⋮** › **Automatic replies…**). A sign-in from before the settings permission was asked for keeps working for mail; saving automatic replies then asks to sign in with Google once more.

While the app is in "Testing", Google ends the sign-in after 7 days and asks again. Audience › **Publish app** keeps it signed in; Google then shows a "Google hasn't verified this app" warning on the sign-in page (Advanced › Go to Sirona Mail), which is fine for your own use. A Google Workspace admin can instead pick **Internal**, which has neither limit.
- Outlook.com and Microsoft 365 no longer accept passwords over IMAP; they come with the Microsoft Graph backend.

Folders, message lists, opened messages, calendar weeks and contacts are kept in a local SQLite database, so the window opens with the last known state while the accounts sync in the background:

| System | Database |
|---|---|
| Linux | `~/.local/share/sironamail/sironamail.db` |
| macOS | `~/Library/Application Support/sironamail/sironamail.db` |
| Windows | `%APPDATA%\sironamail\sironamail.db` |

Deleting the file is safe; it is filled again on the next start.

HTML mail is drawn by Chromium inside the window, cut off from the network: no scripts of a mail run, and pictures from the internet stay hidden until "Show pictures" is clicked (images embedded in the message are shown).

Everything is read only for now: messages stay unread on the server when opened here, and calendars and contacts are not changed.

## Tests

```sh
cargo test
```

The IMAP backend's test against a real server runs with GreenMail:

```sh
docker run -d --rm --name sironamail-greenmail -p 3143:3143 \
  -e GREENMAIL_OPTS='-Dgreenmail.setup.test.imap -Dgreenmail.hostname=0.0.0.0 -Dgreenmail.users=test:pass@localhost' \
  greenmail/standalone
cargo test -p sm-imap -- --ignored
```
