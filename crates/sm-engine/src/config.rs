// Accounts and settings as kept in the profile.
use crate::*;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AccountConfig {
    pub name: String,
    pub address: String,
    pub color: u32,
    pub icon: String,
    // None for Microsoft (Graph).
    pub imap: Option<ImapSettings>,
    // Instead of IMAP: only the Inbox, marks kept on this computer.
    #[serde(default)]
    pub pop3: Option<Pop3Settings>,
    #[serde(default)]
    pub jmap: Option<JmapSettings>,
    // Exchange Web Services: mail, calendar and contacts in one.
    #[serde(default)]
    pub ews: Option<EwsSettings>,
    pub caldav: Option<DavSettings>,
    pub carddav: Option<DavSettings>,
    pub oauth: Option<OAuthSettings>,
    // Known for Gmail, iCloud, Yahoo, AOL and Fastmail.
    pub smtp: Option<SmtpSettings>,
    // Defaults to the OS user's full name.
    pub sender: Option<String>,
    // Off leaves the mail, calendars or contacts out.
    #[serde(default = "on")]
    pub mail: bool,
    #[serde(default = "on")]
    pub calendar: bool,
    #[serde(default = "on")]
    pub contacts: bool,
    // Tasks and notes come from the calendar's server.
    #[serde(default = "on")]
    pub tasks: bool,
    #[serde(default = "on")]
    pub notes: bool,
    // Modules the server refused ("tasks", "notes"); asked again after the account is edited.
    #[serde(default)]
    pub unoffered: Vec<String>,
    // `.ics` links shown with the account's calendars, read only.
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    // Plain text below new mail, from any of the account's addresses.
    #[serde(default)]
    pub signature: String,
    // More addresses to send from: "Name <address>" or the address.
    #[serde(default)]
    pub aliases: Vec<String>,
    // Run by the app, for servers that keep no rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    // Another's or a shared mailbox, opened with this account's sign-in; its servers are the owner's.
    #[serde(default)]
    pub owner: Option<String>,
    // Where the owner's server keeps it: the IMAP folder or JMAP account (see sm_core::SharedMailbox).
    #[serde(default)]
    pub place: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Subscription {
    pub name: String,
    pub url: String,
    pub color: Option<u32>,
}

// A subscription's calendar id: its link behind this mark, apart from the server's own.
pub const SUBSCRIBED: &str = "subscribed:";

impl AccountConfig {
    // Calendars, tasks or notes: what the calendar's server is asked for.
    pub fn calendar_server(&self) -> bool {
        self.calendar || self.tasks || self.notes
    }
}

pub(crate) fn on() -> bool {
    true
}

#[derive(Deserialize)]
pub(crate) struct AccountsFile {
    #[serde(default)]
    account: Vec<AccountConfig>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandBar {
    Toolbar,
    // Office's: tabs of large buttons in captioned groups.
    Ribbon,
    // One row of buttons under the tabs.
    Simplified,
}

// A ribbon on Windows, as Outlook's; elsewhere a toolbar, as Mail's on macOS and GNOME's and KDE's apps.
impl Default for CommandBar {
    fn default() -> Self {
        if cfg!(windows) { CommandBar::Simplified } else { CommandBar::Toolbar }
    }
}

// What the mail toolbar's buttons show: text alone on macOS and KDE, under the icons on KDE.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarStyle {
    Icons,
    // Their names too, while the window has room for them.
    #[default]
    IconsAndText,
    Text,
    TextUnder,
}

// How much a part covers the desktop behind it, in percent, and whether that shows blurred.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Backdrop {
    pub opacity: u8,
    pub blur: bool,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self { opacity: 80, blur: true }
    }
}

// Room around each mail in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Roomy,
}

// Where an opened mail shows: beside the list, under it, over it, or in a window of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingPane {
    #[default]
    Right,
    Bottom,
    Off,
    Popout,
}

pub use sm_core::Sort;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub mark_read: bool,
    pub read_after: u32,
    pub show_pictures: bool,
    // Senders, or "@domain"s, whose pictures always show.
    pub picture_senders: Vec<String>,
    // Mail from these goes to Junk as it arrives.
    pub blocked_senders: Vec<String>,
    // Trash and Junk mail goes for good after this many days there; 0 keeps it.
    pub empty_after: u32,
    // Seconds a sent message waits for Undo.
    pub undo_send: u32,
    pub templates: Vec<sm_core::templates::Template>,
    // Mail drawn light while the app is dark.
    pub light_mail: bool,
    pub conversations: bool,
    pub sort: Sort,
    // Oldest, or Z, on top.
    pub sort_reversed: bool,
    // Days after Monday weeks start: 0 Monday, 5 Saturday, 6 Sunday.
    pub first_day: u8,
    // Hours from and to; the rest of the day is shaded.
    pub work_hours: (u32, u32),
    // Text size in percent of the desktop's.
    pub text_scale: u32,
    pub density: Density,
    pub reading_pane: ReadingPane,
    // Minutes in one row of the day and week views.
    pub time_scale: u32,
    // Week numbers beside the small month and the month view.
    pub week_numbers: bool,
    // People listed and sorted by last name: "Lovelace, Ada".
    pub last_name_first: bool,
    // Contacts' ids, listed above the others.
    pub favourite_contacts: Vec<String>,
    // A line of each mail's text under its subject in the list.
    pub preview: bool,
    // Asks GitHub for the newest release at start.
    pub check_updates: bool,
    // The Inboxes' unread count on the taskbar or dock icon.
    pub unread_badge: bool,
    // An icon in the system tray.
    pub tray: bool,
    // A menu bar over the window (Linux and Windows; macOS has its own).
    pub menu_bar: bool,
    // The mail viewer's zoom in percent.
    pub mail_zoom: u32,
    // Starts at sign-in, by the desktop's autostart entry.
    pub autostart: bool,
    // The desktop's when none.
    pub toolbar: Option<ToolbarStyle>,
    // The toolbar, or a ribbon in its place.
    pub command_bar: CommandBar,
    // Only the ribbon's tabs; a tab click shows it until a click elsewhere.
    pub ribbon_collapsed: bool,
    // The module rail with names beside the icons.
    pub rail_wide: bool,
    // New messages and replies in a window of their own, not a tab beside the mail.
    pub compose_in_window: bool,
    // The reading pane's tabs under it, as Outlook on the web's.
    pub tabs_bottom: bool,
    // The rail over the desktop, wide and narrow, where the desktop can show through.
    pub rail_backdrop: Backdrop,
    pub narrow_rail_backdrop: Backdrop,
    // Toolbar icons in px, KDE's; the icon theme's when none.
    pub toolbar_icons: Option<u32>,
    // Its hours shown beside the local ones in the calendar.
    pub second_zone: Option<String>,
    // A language tag; the system's when none.
    pub language: Option<String>,
    // The company directory; its password is the vault's DIRECTORY_SECRET.
    pub directory: Option<sm_ldap::LdapSettings>,
    // The model server; its key is the vault's AI_SECRET.
    pub ai: sm_core::ai::AiSettings,
    // New messages' font, the last one picked.
    pub font: sm_core::rich::Font,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            mark_read: true,
            read_after: 0,
            show_pictures: false,
            picture_senders: Vec::new(),
            blocked_senders: Vec::new(),
            empty_after: 0,
            undo_send: 5,
            templates: Vec::new(),
            light_mail: false,
            conversations: true,
            sort: Sort::Date,
            sort_reversed: false,
            first_day: 0,
            work_hours: (8, 17),
            text_scale: 100,
            density: Density::Normal,
            reading_pane: ReadingPane::Right,
            time_scale: 30,
            week_numbers: false,
            last_name_first: false,
            favourite_contacts: Vec::new(),
            preview: true,
            check_updates: true,
            unread_badge: true,
            tray: false,
            menu_bar: false,
            mail_zoom: 100,
            autostart: false,
            toolbar: None,
            command_bar: CommandBar::default(),
            ribbon_collapsed: false,
            rail_wide: false,
            compose_in_window: false,
            tabs_bottom: false,
            rail_backdrop: Backdrop::default(),
            narrow_rail_backdrop: Backdrop::default(),
            toolbar_icons: None,
            second_zone: None,
            language: None,
            directory: None,
            ai: sm_core::ai::AiSettings::default(),
            font: sm_core::rich::Font::default(),
        }
    }
}

pub fn load_settings(profile: &Profile) -> Result<Settings, String> {
    read_settings(&profile.file("settings.toml"))
}

pub fn save_settings(profile: &Profile, settings: &Settings) -> Result<(), String> {
    write_settings(&profile.file("settings.toml"), settings)
}

pub(crate) fn read_settings(path: &std::path::Path) -> Result<Settings, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub(crate) fn write_settings(path: &std::path::Path, settings: &Settings) -> Result<(), String> {
    let text = toml::to_string(settings).map_err(|error| error.to_string())?;
    profile::write_atomic(path, text.as_bytes(), false).map_err(|error| format!("{}: {error}", path.display()))
}

// Snoozed mail by account address; kept apart from the store, which can be thrown away.
pub type Snoozes = std::collections::BTreeMap<String, Vec<sm_core::snooze::Snoozed>>;

// What the app keeps between runs, beside the settings: "snoozed.toml", "seen.toml".
pub fn load_state<T: serde::de::DeserializeOwned + Default>(profile: &Profile, name: &str) -> T {
    let text = std::fs::read_to_string(profile.file(name)).unwrap_or_default();
    toml::from_str(&text).unwrap_or_default()
}

pub fn save_state<T: Serialize>(profile: &Profile, name: &str, state: &T) -> Result<(), String> {
    let path = profile.file(name);
    let text = toml::to_string(state).map_err(|error| error.to_string())?;
    profile::write_atomic(&path, text.as_bytes(), false).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn open_store(profile: &Profile) -> Result<Store, String> {
    let path = profile.file(STORE_FILE);
    Store::open(&path).map_err(|error| format!("{}: {error}", path.display()))
}

pub(crate) fn microsoft(account: &AccountConfig) -> bool {
    account.oauth.as_ref().is_some_and(|oauth| oauth.provider == Provider::Microsoft)
}

pub(crate) fn parse_accounts(text: &str) -> Result<Vec<AccountConfig>, String> {
    let mut accounts = toml::from_str::<AccountsFile>(text).map_err(|error| error.to_string())?.account;
    let owners: Vec<AccountConfig> = accounts.iter().filter(|account| account.owner.is_none()).cloned().collect();
    // A shared mailbox whose owner is gone is left out.
    accounts.retain_mut(|account| {
        let Some(owner) = &account.owner else { return true };
        let Some(owner) = owners.iter().find(|found| &found.address == owner) else { return false };
        (account.imap, account.jmap, account.ews, account.oauth, account.smtp) =
            (owner.imap.clone(), owner.jmap.clone(), owner.ews.clone(), owner.oauth.clone(), owner.smtp.clone());
        (account.pop3, account.caldav, account.carddav) = (None, None, None);
        true
    });
    let reads = |account: &AccountConfig| {
        account.imap.is_some() || account.pop3.is_some() || account.jmap.is_some() || account.ews.is_some()
    };
    match accounts.iter().find(|account| !reads(account) && !microsoft(account)) {
        Some(account) => Err(format!(
            "{} needs imap, pop3, jmap or ews settings, or oauth with provider = \"microsoft\"",
            account.name
        )),
        None => Ok(accounts),
    }
}

pub fn load_accounts(profile: &Profile) -> Result<Vec<AccountConfig>, String> {
    let path = profile.file("accounts.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_accounts(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_mailbox_takes_its_owners_servers() {
        let text = "[[account]]\nname = \"Me\"\naddress = \"me@example.com\"\ncolor = 1\nicon = \"mail\"\n\
             imap = { host = \"imap.example.com\", port = 993, username = \"me\" }\n\n\
             [[account]]\nname = \"Support\"\naddress = \"support@example.com\"\ncolor = 1\nicon = \"mail\"\n\
             owner = \"me@example.com\"\nplace = \"Other Users/support\"\n\n\
             [[account]]\nname = \"Gone\"\naddress = \"gone@example.com\"\ncolor = 1\nicon = \"mail\"\nowner = \"x@example.com\"\n";
        let accounts = parse_accounts(text).unwrap();
        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[1].imap.as_ref().map(|imap| imap.username.as_str()), Some("me"));
        assert_eq!(accounts[1].place, "Other Users/support");
    }

    #[test]
    fn reads_pop3_and_jmap_accounts() {
        let pop3 = r#"pop3 = { host = "pop.example.com", port = 995, username = "old@example.com" }"#;
        let text = format!(
            "[[account]]\nname = \"Old\"\naddress = \"old@example.com\"\ncolor = 1\nicon = \"mail\"\n{pop3}\n\n\
             [[account]]\nname = \"Fast\"\naddress = \"fast@example.com\"\ncolor = 1\nicon = \"mail\"\n\
             jmap = {{ url = \"https://api.fastmail.com/jmap/session\" }}\n"
        );
        let accounts = parse_accounts(&text).unwrap();
        assert_eq!(accounts[0].pop3.as_ref().map(|pop3| pop3.port), Some(995));
        assert_eq!(accounts[1].jmap.as_ref().map(|jmap| jmap.username.as_str()), Some(""));
        assert!(parse_accounts(&text.replace(pop3, "")).unwrap_err().starts_with("Old needs"));
    }
}
