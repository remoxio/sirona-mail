use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use sm_core::l10n::tr;
use sm_core::t;
use sm_engine::{
    AccountConfig, DavSettings, EwsSettings, Found, ImapSettings, JmapSettings, OAuthSettings, Pop3Settings, Provider,
    Security, SmtpSettings,
};

use crate::{MailWindow, VIEWS, View, account_icon};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Gmail,
    Outlook,
    Icloud,
    Yahoo,
    Aol,
    Fastmail,
    Other,
}

const KINDS: [Kind; 7] =
    [Kind::Gmail, Kind::Outlook, Kind::Icloud, Kind::Yahoo, Kind::Aol, Kind::Fastmail, Kind::Other];
const COLORS: [u32; 8] = [0x0F6CBD, 0xD93025, 0x30B0C7, 0x188038, 0xE8710A, 0x8E24AA, 0xD81B60, 0x5F6368];
pub fn color_at(at: usize) -> u32 {
    COLORS[at % COLORS.len()]
}

const ICONS: [&str; 10] =
    ["mail", "at-sign", "cloud", "briefcase", "building-2", "house", "user", "globe", "star", "heart"];
const LABEL: f32 = 136.;
// Editing shows all but the first on one page.
const STEPS: [(&str, &str); 4] = [
    ("account.step.provider.title", "account.step.provider.about"),
    ("account.step.connect.title", "account.step.connect.about"),
    ("account.step.services.title", "account.step.services.about"),
    ("account.step.finish.title", "account.step.finish.about"),
];
const PROVIDER: usize = 0;
const CONNECT: usize = 1;
const SERVICES: usize = 2;
const FINISH: usize = 3;

#[derive(Clone, Copy, PartialEq)]
enum Incoming {
    Imap,
    Pop3,
    Jmap,
    Ews,
}

const INCOMING: [(Incoming, &str); 4] =
    [(Incoming::Imap, "IMAP"), (Incoming::Pop3, "POP3"), (Incoming::Jmap, "JMAP"), (Incoming::Ews, "Exchange")];
const WIZARD_HEIGHT: f32 = 470.;

pub const LOGOS: [(&str, &[u8]); 6] = [
    ("logos/gmail.svg", include_bytes!("../../../assets/logos/gmail.svg")),
    ("logos/microsoft.svg", include_bytes!("../../../assets/logos/microsoft.svg")),
    ("logos/apple.svg", include_bytes!("../../../assets/logos/apple.svg")),
    ("logos/yahoo.svg", include_bytes!("../../../assets/logos/yahoo.svg")),
    ("logos/aol.svg", include_bytes!("../../../assets/logos/aol.svg")),
    ("logos/fastmail.svg", include_bytes!("../../../assets/logos/fastmail.svg")),
];

pub fn gmail(account: &AccountConfig) -> bool {
    Kind::of(account) == Kind::Gmail
}

impl Kind {
    fn of(account: &AccountConfig) -> Self {
        match (account.oauth.as_ref().map(|oauth| oauth.provider), account.imap.as_ref()) {
            (Some(Provider::Google), _) => Kind::Gmail,
            (Some(Provider::Microsoft), _) => Kind::Outlook,
            (_, Some(imap)) => KINDS
                .into_iter()
                .find(|kind| kind.servers().is_some_and(|(host, ..)| host == imap.host))
                .unwrap_or(Kind::Other),
            _ => Kind::Other,
        }
    }

    // Name, description, logo, logo in text colour.
    fn shown(self) -> (SharedString, SharedString, &'static str, bool) {
        match self {
            Kind::Gmail => ("Google".into(), t!("account.provider.google.about").into(), "logos/gmail.svg", false),
            Kind::Outlook => {
                ("Microsoft".into(), t!("account.provider.microsoft.about").into(), "logos/microsoft.svg", false)
            }
            Kind::Icloud => {
                ("Apple iCloud".into(), t!("account.provider.icloud.about").into(), "logos/apple.svg", true)
            }
            Kind::Yahoo => ("Yahoo Mail".into(), t!("account.provider.yahoo.about").into(), "logos/yahoo.svg", false),
            Kind::Aol => ("AOL Mail".into(), "AOL Mail".into(), "logos/aol.svg", false),
            Kind::Fastmail => {
                ("Fastmail".into(), t!("account.provider.fastmail.about").into(), "logos/fastmail.svg", false)
            }
            Kind::Other => {
                (t!("account.provider.other").into(), t!("account.provider.other.about").into(), "icons/mail.svg", true)
            }
        }
    }

    // Default account name; Other uses the domain.
    fn label(self) -> &'static str {
        match self {
            Kind::Gmail => "Gmail",
            Kind::Outlook => "Outlook",
            Kind::Icloud => "iCloud",
            Kind::Yahoo => "Yahoo",
            Kind::Aol => "AOL",
            Kind::Fastmail => "Fastmail",
            Kind::Other => "",
        }
    }

    fn name_hint(self) -> String {
        match self {
            Kind::Other => t!("account.field.name.placeholder"),
            _ => self.label().into(),
        }
    }

    fn looks(self) -> (u32, &'static str) {
        match self {
            Kind::Gmail => (0xD93025, "at-sign"),
            Kind::Outlook => (0x0F6CBD, "briefcase"),
            Kind::Icloud => (0x30B0C7, "cloud"),
            Kind::Yahoo => (0x8E24AA, "mail"),
            Kind::Aol => (0x0F6CBD, "mail"),
            Kind::Fastmail => (0x0F6CBD, "mail"),
            Kind::Other => (0x5F6368, "mail"),
        }
    }

    // IMAP, CalDAV, CardDAV; SMTP is in sm_smtp::known.
    #[allow(clippy::type_complexity)]
    fn servers(self) -> Option<(&'static str, Option<&'static str>, Option<&'static str>)> {
        let (imap, calendars, contacts) = match self {
            Kind::Icloud => ("imap.mail.me.com", "https://caldav.icloud.com/", "https://contacts.icloud.com/"),
            // Its contacts server is abandoned (DAVx⁵, Thunderbird).
            Kind::Yahoo => return Some(("imap.mail.yahoo.com", Some("https://caldav.calendar.yahoo.com/"), None)),
            Kind::Aol => return Some(("imap.aol.com", None, None)),
            Kind::Fastmail => ("imap.fastmail.com", "https://caldav.fastmail.com/", "https://carddav.fastmail.com/"),
            _ => return None,
        };
        Some((imap, Some(calendars), Some(contacts)))
    }

    // Whether the provider lets other apps have the tab; Other's calendars and contacts need its servers.
    fn offers(self, view: View) -> bool {
        match (view, self.servers()) {
            (View::Mail, _) => true,
            (View::Calendar, Some((_, calendars, _))) => calendars.is_some(),
            (View::People, Some((.., contacts))) => contacts.is_some(),
            (View::Tasks, Some((_, calendars, _))) => calendars.is_some(),
            // Exchange's own: an "other" account on EWS.
            (View::Notes, servers) => servers.is_none() && self == Kind::Other,
            (View::Calendar | View::People | View::Tasks, None) => true,
        }
    }

    fn app_password(self) -> String {
        match self {
            Kind::Icloud => t!("account.password.icloud"),
            Kind::Yahoo => t!("account.password.yahoo"),
            Kind::Aol => t!("account.password.aol"),
            _ => t!("account.password.fastmail"),
        }
    }
}

// The account's switch for each tab, in VIEWS' order; a new tab gets one here.
pub fn switches(account: &AccountConfig) -> [bool; VIEWS.len()] {
    [account.mail, account.calendar, account.contacts, account.tasks, account.notes]
}

pub fn set_switches(account: &mut AccountConfig, on: [bool; VIEWS.len()]) {
    [account.mail, account.calendar, account.contacts, account.tasks, account.notes] = on;
}

fn described(view: View) -> String {
    match view {
        View::Mail => t!("account.service.mail.about"),
        View::Calendar => t!("account.service.calendar.about"),
        View::People => t!("account.service.contacts.about"),
        View::Tasks => t!("account.service.tasks.about"),
        View::Notes => t!("account.service.notes.about"),
    }
}

// How a module is named in `AccountConfig::unoffered`.
pub fn module_name(view: View) -> Option<&'static str> {
    match view {
        View::Tasks => Some("tasks"),
        View::Notes => Some("notes"),
        _ => None,
    }
}

// Why the account's module can't be on, if it can't.
pub fn lacks(account: &AccountConfig, view: View) -> Option<String> {
    let kind = Kind::of(account);
    // Exchange's EWS serves them all.
    let ews = account.ews.is_some();
    let server = match view {
        View::Calendar | View::Tasks => ews || account.caldav.is_some(),
        View::People => ews || account.carddav.is_some(),
        View::Notes => ews,
        View::Mail => true,
    };
    match () {
        _ if !kind.offers(view) => Some(t!("account.service.not_offered")),
        _ if module_name(view).is_some_and(|name| account.unoffered.iter().any(|off| off == name)) => {
            Some(t!("account.service.unoffered"))
        }
        _ if kind == Kind::Other && !server => Some(t!("account.service.no_server")),
        _ => None,
    }
}

pub fn logo(account: &AccountConfig) -> AnyElement {
    match Kind::of(account).shown() {
        (.., logo, true) => Icon::default().path(logo).size_4().into_any_element(),
        (.., logo, false) => img(logo).size_4().into_any_element(),
    }
}

// "Microsoft", "Fastmail"; for others the server.
pub fn service_name(account: &AccountConfig) -> SharedString {
    let host = account.imap.as_ref().map(|imap| imap.host.clone());
    let host = host.or_else(|| account.pop3.as_ref().map(|pop3| pop3.host.clone()));
    let url = account.ews.as_ref().map(|ews| &ews.url).or(account.jmap.as_ref().map(|jmap| &jmap.url));
    match (Kind::of(account), host.or(url.cloned())) {
        (Kind::Other, Some(server)) => server.into(),
        (kind, _) => kind.shown().0,
    }
}

#[derive(Clone, Copy)]
enum Field {
    Address,
    Name,
    Sender,
    Password,
    GoogleId,
    GoogleSecret,
    MicrosoftId,
    AppleId,
    Imap,
    ImapPort,
    Smtp,
    SmtpPort,
    Username,
    Caldav,
    Carddav,
    Aliases,
}

const FIELD_COUNT: usize = Field::Aliases as usize + 1;

impl MailWindow {
    // Sample accounts can't be edited.
    pub fn edit_account(&mut self, index: Option<usize>, parent: &mut Window, cx: &mut Context<Self>) {
        let configs = match sm_engine::load_accounts(&self.profile) {
            Ok(configs) => configs,
            Err(problem) => return parent.push_notification(Notification::error(problem), cx),
        };
        let address = index.and_then(|index| self.accounts.get(index)).map(|account| account.address.clone());
        let editing = address.and_then(|address| configs.iter().find(|config| config.address == address).cloned());
        if index.is_some() && editing.is_none() {
            return;
        }
        let (mail, home) = (cx.weak_entity(), self.home);
        let title = if editing.is_some() { t!("account.edit.title") } else { t!("account.add.title") };
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| AccountDialog::new(mail, home, &configs, editing, window, cx))
        };
        let save = |view: &Entity<AccountDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.next(window, cx));
            false
        };
        dialog_window::show(title, size(px(560.), px(610.)), parent, cx, build, save);
    }

    // A change of looks alone needs no restart.
    fn keep_account(
        &mut self,
        account: &AccountConfig,
        password: &str,
        restart: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if restart && self.sending(cx) {
            return Err(t!("account.problem.sending_save"));
        }
        if !password.is_empty() && self.vault.locked() {
            return Err(t!("account.problem.locked"));
        }
        sm_engine::put_account(&self.profile, account)?;
        if !password.is_empty() && !self.vault.set(&account.address, password) {
            return Err(t!("account.problem.password_not_saved"));
        }
        match self.configs.iter_mut().find(|config| config.address == account.address) {
            Some(config) => *config = account.clone(),
            None => self.configs.push(account.clone()),
        }
        if !restart && let Some(index) = self.account_of(&account.address) {
            let shown = &mut self.accounts[index];
            (shown.name, shown.color, shown.icon) = (account.name.clone(), account.color, account.icon.clone());
            cx.notify();
        }
        Ok(())
    }

    pub fn accounts_saved(&mut self, added: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(None, window, cx);
        // Open the added account.
        if let Some(index) = added.and_then(|address| self.account_of(&address)) {
            (self.selected, self.resume) = ((index, Vec::new()), None);
        }
    }

    // Asked over `parent`, done on the main window.
    pub fn ask_remove(&mut self, index: usize, parent: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.accounts.get(index) else { return };
        let address = account.address.clone();
        let text = t!("account.remove.text", address = address);
        let (mail, home) = (cx.weak_entity(), self.home);
        dialog_window::question(
            t!("account.remove.title", name = account.name),
            text,
            t!("account.remove.confirm"),
            true,
            parent,
            cx,
            move |_, cx| {
                let (mail, address) = (mail.clone(), address.clone());
                home.run(cx, move |window, cx| {
                    let _ = mail.update(cx, |mail, cx| mail.forget_account(address, window, cx));
                });
            },
        );
    }

    fn forget_account(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending(cx) {
            let note = Notification::warning(t!("account.problem.sending_remove"));
            return window.push_notification(note, cx);
        }
        match sm_engine::remove_account(&self.profile, &address) {
            Ok(()) => self.reload(Some(address), window, cx),
            Err(problem) => window.push_notification(Notification::error(problem), cx),
        }
    }
}

pub struct AccountDialog {
    mail: WeakEntity<MailWindow>,
    home: Main,
    // None while adding.
    editing: Option<AccountConfig>,
    kind: Kind,
    step: usize,
    fields: [Entity<InputState>; FIELD_COUNT],
    // Each tab's switch, in VIEWS' order.
    services: [bool; VIEWS.len()],
    color: u32,
    icon: String,
    problem: Option<SharedString>,
    note: Option<SharedString>,
    // Other's domain whose servers were looked up, and the SMTP login found when it differs.
    looked: Option<String>,
    looking: bool,
    // What failed the server check; saving it unchanged keeps it anyway.
    failed: Option<(AccountConfig, String)>,
    smtp_user: Option<String>,
    // How Other's mail is read.
    incoming: Incoming,
    // Keeps Enter working on pages without inputs.
    focus: FocusHandle,
    signature: Entity<TextareaState>,
    // Up to three letters as the icon, and how a picture or site icon went.
    letters: Entity<InputState>,
    icon_note: Option<SharedString>,
    _letters: Subscription,
}

// Error and the step it belongs to.
type Problem = (usize, String);

impl AccountDialog {
    fn new(
        mail: WeakEntity<MailWindow>,
        home: Main,
        configs: &[AccountConfig],
        editing: Option<AccountConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = editing.as_ref().map_or(Kind::Gmail, Kind::of);
        let given = |provider: Provider| {
            let mine =
                editing.as_ref().and_then(|account| account.oauth.clone()).filter(|oauth| oauth.provider == provider);
            // Reuse another account's app registration.
            mine.or_else(|| {
                configs.iter().filter_map(|config| config.oauth.clone()).find(|oauth| oauth.provider == provider)
            })
        };
        let (google, microsoft) = (given(Provider::Google), given(Provider::Microsoft));
        let account = editing.as_ref();
        let imap = account.and_then(|account| account.imap.as_ref());
        let pop3 = account.and_then(|account| account.pop3.as_ref());
        let jmap = account.and_then(|account| account.jmap.as_ref());
        let ews = account.and_then(|account| account.ews.as_ref());
        let protocol = match (pop3, jmap, ews) {
            (Some(_), ..) => Incoming::Pop3,
            (_, Some(_), _) => Incoming::Jmap,
            (.., Some(_)) => Incoming::Ews,
            _ => Incoming::Imap,
        };
        let incoming = imap.map(|imap| (&imap.host, imap.port, &imap.username));
        let incoming = incoming.or(pop3.map(|pop3| (&pop3.host, pop3.port, &pop3.username)));
        let incoming = incoming.or(jmap.map(|jmap| (&jmap.url, 0, &jmap.username)));
        let incoming = incoming.or(ews.map(|ews| (&ews.url, 0, &ews.username)));
        let smtp = account.and_then(|account| account.smtp.as_ref());
        let url = |dav: Option<&DavSettings>| dav.map(|dav| dav.url.clone());
        let caldav = account.and_then(|account| account.caldav.as_ref());
        let carddav = account.and_then(|account| account.carddav.as_ref());
        let start = |field: Field| -> (Option<String>, String) {
            match field {
                Field::Address => (account.map(|account| account.address.clone()), "you@example.com".into()),
                Field::Name => (account.map(|account| account.name.clone()), kind.name_hint()),
                Field::Sender => (
                    account.and_then(|account| account.sender.clone()),
                    whoami::realname().unwrap_or_else(|_| t!("account.field.sender.placeholder")),
                ),
                Field::Password => {
                    (None, if account.is_some() { t!("account.field.password.unchanged") } else { String::new() })
                }
                Field::GoogleId => {
                    (google.as_ref().map(|oauth| oauth.client_id.clone()), "….apps.googleusercontent.com".into())
                }
                Field::GoogleSecret => (google.clone().and_then(|oauth| oauth.client_secret), "GOCSPX-…".into()),
                Field::MicrosoftId => {
                    (microsoft.clone().map(|oauth| oauth.client_id), "00000000-0000-0000-0000-000000000000".into())
                }
                Field::AppleId => (caldav.map(|dav| dav.username.clone()), t!("account.field.apple.placeholder")),
                Field::Imap => (incoming.map(|(host, ..)| host.clone()), "imap.example.com".into()),
                Field::ImapPort => {
                    (incoming.filter(|(_, port, _)| *port > 0).map(|(_, port, _)| port.to_string()), "993".into())
                }
                Field::Smtp => (smtp.map(|smtp| smtp.host.clone()), "smtp.example.com".into()),
                Field::SmtpPort => (smtp.map(|smtp| smtp.port.to_string()), "465".into()),
                Field::Username => (incoming.map(|(.., user)| user.clone()), t!("account.field.username.placeholder")),
                Field::Caldav => (url(caldav), t!("account.field.caldav.placeholder")),
                Field::Carddav => (url(carddav), t!("account.field.carddav.placeholder")),
                Field::Aliases => {
                    (account.map(|account| account.aliases.join(", ")), t!("account.field.aliases.placeholder"))
                }
            }
        };
        let fields = std::array::from_fn(|at| {
            let field = FIELDS[at];
            let (value, placeholder) = start(field);
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value.unwrap_or_default())
                    .masked(matches!(field, Field::Password | Field::GoogleSecret))
            })
        });
        let (color, icon) = match account {
            Some(account) => (account.color, account.icon.clone()),
            None => (kind.looks().0, kind.looks().1.into()),
        };
        // Other needs a server URL to be on.
        let on = |wanted: bool, dav: Option<&DavSettings>| wanted && (kind != Kind::Other || dav.is_some());
        let services = match account {
            Some(account) => {
                let mut services = switches(account);
                services[View::Calendar as usize] = on(account.calendar, caldav);
                services[View::People as usize] = on(account.contacts, carddav);
                services
            }
            None => VIEWS.map(|(view, ..)| kind.offers(view)),
        };
        let step = if account.is_some() { CONNECT } else { PROVIDER };
        let focus = cx.focus_handle();
        let signature = cx.new(|cx| TextareaState::new(window, cx));
        let written = account.map(|account| account.signature.clone()).unwrap_or_default();
        signature.update(cx, |signature, cx| signature.set_value(written, window, cx));
        let typed = account_icon::letters(&icon).unwrap_or_default().to_string();
        let letters = cx.new(|cx| InputState::new(window, cx).placeholder("Aa").default_value(typed));
        let _letters = cx.subscribe(&letters, |this: &mut Self, letters, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let typed: String = letters.read(cx).value().trim().chars().take(account_icon::MOST_LETTERS).collect();
            if !typed.is_empty() {
                this.icon = format!("text:{typed}");
                cx.notify();
            }
        });
        let this = Self {
            mail,
            home,
            editing,
            kind,
            step,
            fields,
            services,
            color,
            icon,
            problem: None,
            note: None,
            looked: None,
            looking: false,
            failed: None,
            smtp_user: None,
            incoming: protocol,
            focus,
            signature,
            letters,
            icon_note: None,
            _letters,
        };
        if this.editing.is_some() {
            this.input(Field::Name).update(cx, |input, cx| input.focus(window, cx));
        }
        this
    }

    fn usable(&self, view: View) -> bool {
        self.services[view as usize]
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.fields[field as usize]
    }

    fn text(&self, field: Field, cx: &App) -> String {
        self.input(field).read(cx).value().trim().to_string()
    }

    // Account, password, and whether a restart is needed.
    fn account(&self, cx: &App) -> Result<(AccountConfig, String, bool), Problem> {
        let some = |text: String| (!text.is_empty()).then_some(text);
        let connect = |text: &str| Err((CONNECT, text.to_string()));
        let address = match &self.editing {
            Some(account) => account.address.clone(),
            None => match self.address(cx) {
                Some(address) => address,
                None => return connect(&t!("account.problem.address")),
            },
        };
        let domain = address.rsplit_once('@').map_or("", |(_, domain)| domain).to_string();
        let password = self.input(Field::Password).read(cx).value().to_string();
        let adding = self.editing.is_none();
        let mut account = self.editing.clone().unwrap_or_else(|| AccountConfig {
            name: String::new(),
            address: address.clone(),
            color: self.color,
            icon: self.icon.clone(),
            imap: None,
            pop3: None,
            jmap: None,
            ews: None,
            caldav: None,
            carddav: None,
            oauth: None,
            smtp: None,
            sender: None,
            mail: true,
            calendar: true,
            contacts: true,
            tasks: true,
            notes: true,
            unoffered: Vec::new(),
            subscriptions: Vec::new(),
            signature: String::new(),
            aliases: Vec::new(),
            rules: Vec::new(),
            owner: None,
            place: String::new(),
        });
        let fallback = if self.kind == Kind::Other { domain } else { self.kind.label().into() };
        account.name = some(self.text(Field::Name, cx)).unwrap_or(fallback);
        (account.color, account.icon) = (self.color, self.icon.clone());
        account.sender = some(self.text(Field::Sender, cx));
        set_switches(&mut account, self.services);
        // Edited, perhaps signed in again: the server is asked once more.
        account.unoffered.clear();
        let dav =
            |url: &str, username: &str| Some(DavSettings { url: url.into(), username: username.into(), oauth: false });
        let imap = |host: &str, port: u16, username: &str| {
            let tls = account.imap.as_ref().is_none_or(|imap| imap.tls);
            Some(ImapSettings { host: host.into(), port, tls, username: username.into(), oauth: false, root: None })
        };
        match self.kind {
            Kind::Gmail => {
                let (Some(id), Some(secret)) =
                    (some(self.text(Field::GoogleId, cx)), some(self.text(Field::GoogleSecret, cx)))
                else {
                    return connect(&t!("account.problem.google_app"));
                };
                account.oauth =
                    Some(OAuthSettings { provider: Provider::Google, client_id: id, client_secret: Some(secret) });
                if adding {
                    account.imap = imap("imap.gmail.com", 993, &address);
                    let calendars = format!("https://apidata.googleusercontent.com/caldav/v2/{address}/user");
                    account.caldav = dav(&calendars, &address);
                    account.carddav = dav("https://www.googleapis.com/.well-known/carddav", &address);
                }
            }
            Kind::Outlook => {
                let Some(id) = some(self.text(Field::MicrosoftId, cx)) else {
                    return connect(&t!("account.problem.microsoft_app"));
                };
                account.oauth =
                    Some(OAuthSettings { provider: Provider::Microsoft, client_id: id, client_secret: None });
            }
            Kind::Icloud | Kind::Yahoo | Kind::Aol | Kind::Fastmail => {
                let Some((host, calendars, contacts)) = self.kind.servers() else { unreachable!("listed in servers") };
                if adding && password.is_empty() {
                    return connect(&self.kind.app_password());
                }
                // iCloud IMAP wants the local part; DAV the Apple Account.
                let (login, apple) = match self.kind {
                    Kind::Icloud => (
                        address.split('@').next().unwrap_or_default().to_string(),
                        some(self.text(Field::AppleId, cx)).unwrap_or_else(|| address.clone()),
                    ),
                    _ => (address.clone(), address.clone()),
                };
                if adding {
                    account.imap = imap(host, 993, &login);
                }
                account.caldav = calendars.and_then(|url| dav(url, &apple));
                account.carddav = contacts.and_then(|url| dav(url, &apple));
            }
            Kind::Other => {
                let port = |field: Field, default: u16| match self.text(field, cx) {
                    text if text.is_empty() => Ok(default),
                    text => text.parse::<u16>().map_err(|_| (CONNECT, t!("account.problem.port", text = text))),
                };
                let Some(host) = some(self.text(Field::Imap, cx)) else {
                    return connect(&match self.incoming {
                        Incoming::Imap => t!("account.problem.imap_server"),
                        Incoming::Pop3 => t!("account.problem.pop3_server"),
                        Incoming::Jmap => t!("account.problem.jmap_server"),
                        Incoming::Ews => t!("account.problem.ews_server"),
                    });
                };
                if adding && password.is_empty() {
                    return connect(&t!("account.problem.password"));
                }
                let given = some(self.text(Field::Username, cx));
                let username = given.clone().unwrap_or_else(|| address.clone());
                let kept = match self.incoming {
                    Incoming::Imap => imap(&host, port(Field::ImapPort, 993)?, &username),
                    _ => None,
                };
                (account.imap, account.pop3, account.jmap, account.ews) = (kept, None, None, None);
                match self.incoming {
                    Incoming::Imap => {}
                    Incoming::Pop3 => {
                        let port = port(Field::ImapPort, 995)?;
                        // 110 is the plain port.
                        account.pop3 = Some(Pop3Settings { host, port, tls: port != 110, username: username.clone() });
                    }
                    Incoming::Jmap => {
                        let url = JmapSettings::session_url(&host);
                        account.jmap = Some(JmapSettings { url, username: given.unwrap_or_default(), account: None });
                    }
                    Incoming::Ews => {
                        let url = EwsSettings::service_url(&host);
                        account.ews = Some(EwsSettings { url, username: username.clone(), mailbox: None });
                    }
                }
                let smtp_port = port(Field::SmtpPort, 465)?;
                // Guess security from the port unless the port is unchanged.
                let security = match account.smtp.as_ref().filter(|smtp| smtp.port == smtp_port) {
                    Some(smtp) => smtp.security,
                    None if [25, 587].contains(&smtp_port) => Security::Starttls,
                    None => Security::Tls,
                };
                let smtp_user = account.smtp.as_ref().and_then(|smtp| smtp.username.clone()).or(self.smtp_user.clone());
                account.smtp = some(self.text(Field::Smtp, cx)).map(|host| SmtpSettings {
                    host,
                    port: smtp_port,
                    security,
                    username: smtp_user,
                });
                // Off means no server URL.
                let server = |on: bool, field: Field, problem: String| match (on, some(self.text(field, cx))) {
                    (false, _) => Ok(None),
                    (true, Some(url)) => Ok(dav(&url, &username)),
                    (true, None) => Err((SERVICES, problem)),
                };
                // Exchange serves both itself.
                let dav = self.incoming != Incoming::Ews;
                account.caldav =
                    server(dav && self.services[View::Calendar as usize], Field::Caldav, t!("account.problem.caldav"))?;
                account.carddav =
                    server(dav && self.services[View::People as usize], Field::Carddav, t!("account.problem.carddav"))?;
                (account.calendar, account.contacts) =
                    self.editing.as_ref().map_or((true, true), |before| (before.calendar, before.contacts));
            }
        }
        account.signature = self.signature.read(cx).value().trim_end().to_string();
        account.aliases = match sm_core::parse_addresses(&self.text(Field::Aliases, cx)) {
            Ok(list) => list.iter().map(crate::respond::shown).collect(),
            Err(problem) => return Err((FINISH, t!("account.problem.aliases", reason = problem))),
        };
        if adding && !VIEWS.iter().any(|(view, ..)| self.usable(*view)) {
            return Err((SERVICES, t!("account.problem.no_service")));
        }
        let looks_only = self.editing.as_ref().is_some_and(|before| {
            let mut same = before.clone();
            (same.name, same.color, same.icon) = (account.name.clone(), account.color, account.icon.clone());
            (same.signature, same.aliases) = (account.signature.clone(), account.aliases.clone());
            same == account
        });
        Ok((account, password.clone(), !looks_only || !password.is_empty()))
    }

    fn address(&self, cx: &App) -> Option<String> {
        match sm_core::parse_addresses(&self.text(Field::Address, cx)).as_deref() {
            Ok([mailbox]) => Some(mailbox.address.clone()),
            _ => None,
        }
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.looking {
            return;
        }
        if self.editing.is_some() || self.step == FINISH {
            return self.save(window, cx);
        }
        if self.step == CONNECT
            && self.kind == Kind::Other
            && let Some(address) = self.address(cx)
            && let Some((_, domain)) = address.rsplit_once('@')
            && self.looked.as_deref() != Some(&domain.to_lowercase())
        {
            return self.look_up(address.clone(), domain.to_lowercase(), window, cx);
        }
        if self.step > PROVIDER
            && let Err((step, problem)) = self.account(cx)
            && step <= self.step
        {
            self.problem = Some(problem.into());
            return cx.notify();
        }
        self.go(self.step + 1, window, cx);
    }

    fn look_up(&mut self, address: String, domain: String, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(task) = self.mail.update(cx, |mail, _| mail.engine.find_servers(address)) else { return };
        (self.looking, self.problem) = (true, None);
        self.note = Some(t!("account.lookup.looking", domain = domain).into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let found = task.await.ok().flatten();
            let _ = this.update_in(cx, |this, window, cx| this.found(domain, found, window, cx));
        })
        .detach();
    }

    fn found(&mut self, domain: String, found: Option<(Found, &str)>, window: &mut Window, cx: &mut Context<Self>) {
        let note = match found {
            None => t!("account.lookup.none", domain = domain),
            Some((Found::Google, source)) => {
                self.pick_kind(Kind::Gmail, window, cx);
                t!("account.lookup.google", domain = domain, source = source)
            }
            Some((Found::Microsoft, source)) => {
                self.pick_kind(Kind::Outlook, window, cx);
                t!("account.lookup.microsoft", domain = domain, source = source)
            }
            Some((Found::Exchange(url), source)) => {
                self.incoming = Incoming::Ews;
                for (field, value) in [
                    (Field::Imap, url),
                    (Field::Username, self.input(Field::Address).read(cx).value().trim().to_string()),
                ] {
                    self.input(field).update(cx, |input, cx| input.set_value(value, window, cx));
                }
                t!("account.lookup.exchange", domain = domain, source = source)
            }
            Some((Found::Servers { imap, smtp, caldav, carddav }, source)) => {
                let mut put = |field: Field, value: String| {
                    self.input(field).update(cx, |input, cx| input.set_value(value, window, cx));
                };
                put(Field::Imap, imap.host);
                put(Field::ImapPort, imap.port.to_string());
                put(Field::Username, imap.username);
                put(Field::Smtp, smtp.as_ref().map(|smtp| smtp.host.clone()).unwrap_or_default());
                put(Field::SmtpPort, smtp.as_ref().map(|smtp| smtp.port.to_string()).unwrap_or_default());
                put(Field::Caldav, caldav.clone().unwrap_or_default());
                put(Field::Carddav, carddav.clone().unwrap_or_default());
                self.smtp_user = smtp.and_then(|smtp| smtp.username);
                self.services[View::Calendar as usize] = caldav.is_some();
                self.services[View::People as usize] = carddav.is_some();
                t!("account.lookup.found", source = source)
            }
        };
        (self.looking, self.looked, self.note) = (false, Some(domain), Some(note.into()));
        cx.notify();
    }

    fn go(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        (self.step, self.problem, self.note) = (step, None, None);
        let first = match step {
            CONNECT => Some(Field::Address),
            FINISH => Some(Field::Name),
            _ => None,
        };
        match first {
            Some(field) => self.input(field).update(cx, |input, cx| input.focus(window, cx)),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.looking {
            return;
        }
        if let Ok((account, password, _)) = self.account(cx)
            && account.imap.is_some()
            && account.oauth.is_none()
            && !password.is_empty()
            && self.failed.as_ref() != Some(&(account.clone(), password.clone()))
        {
            let task = self.mail.update(cx, |mail, _| mail.engine.check_account(account.clone(), password.clone()));
            let Ok(task) = task else { return };
            (self.looking, self.problem, self.note) = (true, None, Some(t!("account.check.checking").into()));
            cx.notify();
            cx.spawn_in(window, async move |this, cx| {
                let checked = task.await.unwrap_or_else(|error| Err(error.to_string()));
                let _ = this.update_in(cx, |this, window, cx| {
                    (this.looking, this.note) = (false, None);
                    match checked {
                        Ok(()) => this.keep(window, cx),
                        Err(problem) => {
                            this.problem = Some(t!("account.check.failed", reason = problem).into());
                            this.failed = Some((account, password));
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            return;
        }
        self.keep(window, cx);
    }

    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let checked = self.account(cx).and_then(|(account, password, restart)| {
            let kept = self.mail.update(cx, |mail, cx| mail.keep_account(&account, &password, restart, cx));
            let kept = kept.map_err(|_| t!("account.problem.window_closed")).flatten();
            kept.map(|()| (account, restart)).map_err(|problem| (self.step, problem))
        });
        let (account, restart) = match checked {
            Ok(saved) => saved,
            Err((step, problem)) => {
                if self.editing.is_none() {
                    self.step = step;
                }
                self.problem = Some(problem.into());
                return cx.notify();
            }
        };
        dialog_window::close(window, cx);
        if restart {
            let (mail, added) = (self.mail.clone(), self.editing.is_none().then_some(account.address));
            self.home.run(cx, move |window, cx| {
                let _ = mail.update(cx, |mail, cx| mail.accounts_saved(added, window, cx));
            });
        }
    }

    fn pick_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let name = kind.name_hint();
        self.input(Field::Name).update(cx, |input, cx| input.set_placeholder(name, window, cx));
        // Looks follow the provider until changed by hand.
        if (self.color, self.icon.as_str()) == self.kind.looks() {
            (self.color, self.icon) = (kind.looks().0, kind.looks().1.into());
        }
        self.services = VIEWS.map(|(view, ..)| kind.offers(view));
        self.kind = kind;
        (self.problem, self.note) = (None, None);
        cx.notify();
    }

    fn stepper(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let steps = STEPS.iter().enumerate().flat_map(|(at, (label, _))| {
            let reached = at <= self.step;
            let mark = match at < self.step {
                true => Icon::new(IconName::Check).size_3().into_any_element(),
                false => (at + 1).to_string().into_any_element(),
            };
            let dot = div()
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_xs()
                .map(|dot| match reached {
                    true => dot.bg(theme.primary).text_color(theme.primary_foreground),
                    false => dot.border_1().border_color(theme.border).text_color(theme.muted_foreground),
                })
                .child(mark);
            let step = h_flex()
                .flex_none()
                .gap_2()
                .child(dot)
                .child(div().when(at == self.step, |label| label.font_semibold()).child(tr(label)))
                .when(!reached, |step| step.text_color(theme.muted_foreground));
            let line = (at > 0).then(|| div().flex_1().min_w(px(12.)).h_px().bg(theme.border).into_any_element());
            line.into_iter().chain([step.into_any_element()])
        });
        h_flex().w_full().gap_2().children(steps.collect::<Vec<_>>())
    }

    fn providers(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (line, chosen_bg, hover) = (theme.border, theme.primary.opacity(0.12), theme.foreground.opacity(0.04));
        let rows = KINDS.iter().enumerate().map(|(at, kind)| {
            let (kind, (name, about, logo, plain)) = (*kind, kind.shown());
            let chosen = kind == self.kind;
            let logo = match plain {
                true => Icon::default().path(logo).size_6().into_any_element(),
                false => img(logo).size_6().into_any_element(),
            };
            h_flex()
                .id(("provider", at))
                .gap_3()
                .px_3()
                .py(px(5.))
                .cursor_pointer()
                .when(at > 0, |row| row.border_t_1().border_color(line))
                .map(|row| match chosen {
                    true => row.bg(chosen_bg),
                    false => row.hover(|style| style.bg(hover)),
                })
                .child(
                    Radio::new(("provider-pick", at))
                        .checked(chosen)
                        .on_click(cx.listener(move |this, _: &bool, window, cx| this.pick_kind(kind, window, cx))),
                )
                .child(div().size_6().flex_none().flex().items_center().justify_center().child(logo))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().font_semibold().child(name))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(about)),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.pick_kind(kind, window, cx);
                    if event.click_count() == 2 {
                        this.next(window, cx);
                    }
                }))
        });
        v_flex().border_1().border_color(line).rounded(px(6.)).overflow_hidden().children(rows.collect::<Vec<_>>())
    }

    fn swatches(&self, cx: &Context<Self>) -> impl IntoElement {
        let ring = cx.theme().foreground;
        h_flex().gap_1().children(COLORS.iter().enumerate().map(|(at, color)| {
            let color = *color;
            div()
                .id(("account-color", at))
                .size(px(28.))
                .p(px(2.))
                .rounded_full()
                .border_2()
                .border_color(if color == self.color { ring } else { transparent_black() })
                .cursor_pointer()
                .child(div().size_full().rounded_full().bg(rgb(color)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = color;
                    cx.notify();
                }))
        }))
    }

    fn icons(&self, cx: &Context<Self>) -> impl IntoElement {
        let hover = cx.theme().foreground.opacity(0.06);
        let logo = (self.kind != Kind::Other).then(|| {
            let (.., path, _) = self.kind.shown();
            format!("logo:{}", path.trim_start_matches("logos/").trim_end_matches(".svg"))
        });
        // The built-in ones, the provider's logo, and a picture once one is chosen, with its one-colour mark.
        let kept = account_icon::pair(&self.icon).map(|(picture, mark)| [picture, mark]).into_iter().flatten();
        let kept = kept.filter(|icon| {
            account_icon::picture(icon).or_else(|| account_icon::mark(icon)).is_some_and(|path| path.exists())
        });
        let choices: Vec<String> = ICONS.iter().map(|name| name.to_string()).chain(logo).chain(kept).collect();
        let slots = choices.into_iter().enumerate().map(|(at, name)| {
            let chosen = name == self.icon;
            let picture = account_icon::picture(&name).is_some();
            div()
                .id(("account-icon", at))
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .map(|slot| match chosen {
                    true if picture => slot.bg(white()).border_2().border_color(rgb(self.color)),
                    true => slot.bg(rgb(self.color)).text_color(white()),
                    false => slot.hover(|style| style.bg(hover)),
                })
                .child(account_icon::draw(&name, px(if picture { 22. } else { 16. })))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.icon = name.clone();
                    cx.notify();
                }))
        });
        let typed = account_icon::letters(&self.icon).is_some();
        let own = h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(64.))
                    .rounded(px(6.))
                    .when(typed, |slot| slot.border_2().border_color(rgb(self.color)))
                    .child(Input::new(&self.letters).small()),
            )
            .child(
                Button::new("icon-picture")
                    .small()
                    .outline()
                    .label(t!("account.icon.picture"))
                    .on_click(cx.listener(|this, _, window, cx| this.pick_picture(window, cx))),
            )
            .child(
                Button::new("icon-site")
                    .small()
                    .outline()
                    .label(t!("account.icon.site"))
                    .tooltip(t!("account.icon.site.tooltip"))
                    .on_click(cx.listener(|this, _, window, cx| this.fetch_site_icon(window, cx))),
            );
        let signs_in = self.editing.as_ref().is_some_and(|account| account.oauth.is_some());
        let own = own.when(signs_in, |own| {
            own.child(
                Button::new("icon-photo")
                    .small()
                    .outline()
                    .label(t!("account.icon.photo"))
                    .tooltip(t!("account.icon.photo.tooltip"))
                    .on_click(cx.listener(|this, _, window, cx| this.fetch_account_photo(window, cx))),
            )
        });
        v_flex().gap_2().child(h_flex().gap_1().flex_wrap().children(slots)).child(own).children(
            self.icon_note.clone().map(|note| div().text_xs().text_color(cx.theme().muted_foreground).child(note)),
        )
    }

    fn pick_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("account.icon.use").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let png = cx
                .background_spawn(async move { std::fs::read(path).ok().and_then(|bytes| sm_engine::icon_png(&bytes)) })
                .await;
            let _ = this.update(cx, |this, cx| this.use_picture(png, None, &t!("account.icon.not_picture"), cx));
        })
        .detach();
    }

    fn fetch_site_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.text(Field::Address, cx);
        let Some((_, domain)) = address.rsplit_once('@').filter(|(_, domain)| domain.contains('.')) else {
            self.icon_note = Some(t!("account.icon.address_first").into());
            return cx.notify();
        };
        let domain = domain.to_lowercase();
        let Ok(task) = self.mail.update(cx, |mail, _| mail.engine.find_site_icon(domain.clone())) else { return };
        self.icon_note = Some(t!("account.icon.looking", domain = domain).into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let png = task.await.ok().flatten();
            let missing = t!("account.icon.none", domain = domain);
            let mark = png.as_deref().and_then(sm_engine::icon_mark);
            let _ = this.update(cx, |this, cx| this.use_picture(png, mark, &missing, cx));
        })
        .detach();
    }

    fn fetch_account_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(address) = self.editing.as_ref().map(|account| account.address.clone()) else { return };
        let Ok(Some(task)) = self.mail.update(cx, |mail, _| mail.engine.find_account_photo(&address)) else { return };
        self.icon_note = Some(t!("account.icon.photo.looking").into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let png = task.await.ok().flatten();
            let _ = this.update(cx, |this, cx| this.use_picture(png, None, &t!("account.icon.photo.none"), cx));
        })
        .detach();
    }

    // Kept in the profile under its content's hash, so a new one is never an old one cached.
    fn use_picture(&mut self, png: Option<Vec<u8>>, mark: Option<String>, missing: &str, cx: &mut Context<Self>) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let kept = png.and_then(|png| {
            let folder = account_icon::pictures()?;
            let mut hasher = DefaultHasher::new();
            png.hash(&mut hasher);
            let stem = format!("{:016x}", hasher.finish());
            std::fs::create_dir_all(folder)
                .and_then(|()| std::fs::write(folder.join(format!("{stem}.png")), png))
                .ok()?;
            if let Some(mark) = mark {
                let _ = std::fs::write(folder.join(format!("{stem}.svg")), mark);
            }
            Some(format!("picture:{stem}.png"))
        });
        match kept {
            Some(icon) => (self.icon, self.icon_note) = (icon, None),
            None => self.icon_note = Some(missing.to_string().into()),
        }
        cx.notify();
    }
}

const FIELDS: [Field; FIELD_COUNT] = [
    Field::Address,
    Field::Name,
    Field::Sender,
    Field::Password,
    Field::GoogleId,
    Field::GoogleSecret,
    Field::MicrosoftId,
    Field::AppleId,
    Field::Imap,
    Field::ImapPort,
    Field::Smtp,
    Field::SmtpPort,
    Field::Username,
    Field::Caldav,
    Field::Carddav,
    Field::Aliases,
];

fn row(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    let label: SharedString = label.into();
    h_flex().gap_3().child(div().w(px(LABEL)).flex_none().child(label)).child(div().flex_1().min_w_0().child(content))
}

impl AccountDialog {
    fn field(&self, label: impl Into<SharedString>, field: Field) -> Div {
        row(label, Input::new(self.input(field)))
    }

    fn connect_page(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let server = |label: String, host: Field, port: Field| {
            row(
                label,
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(self.input(host))))
                    .child(div().w(px(80.)).child(Input::new(self.input(port)))),
            )
        };
        let hint = |text: String| row("", div().text_xs().text_color(muted).whitespace_normal().child(text));
        let password =
            if self.editing.is_none() { t!("account.field.password") } else { t!("account.field.password.new") };
        let address = match &self.editing {
            Some(account) => row(t!("account.field.address"), div().child(account.address.clone())),
            None => self.field(t!("account.field.address"), Field::Address),
        };
        let sign_in = match self.kind {
            Kind::Gmail => v_flex()
                .gap_2()
                .child(self.field(t!("account.field.client_id"), Field::GoogleId))
                .child(self.field(t!("account.field.client_secret"), Field::GoogleSecret))
                .child(hint(t!("account.hint.google"))),
            Kind::Outlook => v_flex()
                .gap_2()
                .child(self.field(t!("account.field.client_id"), Field::MicrosoftId))
                .child(hint(t!("account.hint.microsoft"))),
            Kind::Icloud => v_flex()
                .gap_2()
                .child(self.field(password, Field::Password))
                .child(hint(self.kind.app_password()))
                .child(self.field(t!("account.field.apple"), Field::AppleId))
                .child(hint(t!("account.hint.apple"))),
            Kind::Yahoo | Kind::Aol | Kind::Fastmail => {
                v_flex().gap_2().child(self.field(password, Field::Password)).child(hint(self.kind.app_password()))
            }
            Kind::Other => v_flex().gap_2().child(self.field(password, Field::Password)).when(
                self.editing.is_some() || self.looked.is_some(),
                |page| {
                    let choice = RadioGroup::horizontal("incoming")
                        .children(INCOMING.map(|(_, label)| label))
                        .selected_index(INCOMING.iter().position(|(incoming, _)| *incoming == self.incoming))
                        .on_click(cx.listener(|this, at: &usize, window, cx| {
                            (this.incoming, this.problem) = (INCOMING[*at].0, None);
                            let (host, port) = match this.incoming {
                                Incoming::Imap => ("imap.example.com", "993"),
                                Incoming::Pop3 => ("pop.example.com", "995"),
                                Incoming::Jmap => ("api.fastmail.com", ""),
                                Incoming::Ews => ("mail.example.com", ""),
                            };
                            this.input(Field::Imap).update(cx, |input, cx| input.set_placeholder(host, window, cx));
                            this.input(Field::ImapPort).update(cx, |input, cx| input.set_placeholder(port, window, cx));
                            cx.notify();
                        }));
                    let page = page.child(row(t!("account.field.incoming"), choice));
                    match self.incoming {
                        Incoming::Jmap => page
                            .child(self.field(t!("account.field.jmap"), Field::Imap))
                            .child(hint(t!("account.hint.jmap")))
                            .child(self.field(t!("account.field.username"), Field::Username))
                            .child(hint(t!("account.hint.token"))),
                        Incoming::Ews => page
                            .child(self.field(t!("account.field.ews"), Field::Imap))
                            .child(hint(t!("account.hint.ews")))
                            .child(self.field(t!("account.field.username"), Field::Username))
                            .child(hint(t!("account.hint.ews_username"))),
                        incoming => page
                            .when(incoming == Incoming::Pop3, |page| page.child(hint(t!("account.hint.pop3"))))
                            .child(server(
                                if incoming == Incoming::Pop3 {
                                    t!("account.field.pop3")
                                } else {
                                    t!("account.field.imap")
                                },
                                Field::Imap,
                                Field::ImapPort,
                            ))
                            .child(server(t!("account.field.smtp"), Field::Smtp, Field::SmtpPort))
                            .child(self.field(t!("account.field.username"), Field::Username)),
                    }
                },
            ),
        };
        v_flex().gap_2().child(address).child(sign_in)
    }

    fn services_page(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let about = |text: SharedString| div().pl(px(24.)).text_xs().text_color(muted).whitespace_normal().child(text);
        let rows = VIEWS.into_iter().map(|(view, ..)| {
            let refused = self.editing.as_ref().is_some_and(|account| {
                module_name(view).is_some_and(|name| account.unoffered.iter().any(|off| off == name))
            });
            let offered = self.kind.offers(view) && (view != View::Notes || self.incoming == Incoming::Ews) && !refused;
            let check = Checkbox::new(("service", view as usize))
                .label(crate::view_title(view))
                .checked(self.usable(view) && offered)
                .disabled(!offered)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    (this.services[view as usize], this.problem) = (*on, None);
                    cx.notify();
                }));
            let text: SharedString = match offered {
                false if refused => t!("account.service.unoffered").into(),
                false => t!("account.service.not_offered").into(),
                true => described(view).into(),
            };
            let field = match view {
                View::Calendar => Some(Field::Caldav),
                View::People => Some(Field::Carddav),
                _ => None,
            };
            let server = field
                .filter(|_| self.kind == Kind::Other && self.incoming != Incoming::Ews && self.services[view as usize])
                .map(|field| div().pl(px(24.)).child(Input::new(self.input(field))));
            v_flex().gap_1().child(check).child(about(text)).children(server)
        });
        v_flex().gap_3().children(rows)
    }

    fn finish_page(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = match self.kind {
            Kind::Gmail => t!("account.finish.note.google"),
            Kind::Outlook => t!("account.finish.note.microsoft"),
            _ => t!("account.finish.note"),
        };
        v_flex()
            .gap_2()
            .child(self.field(t!("account.field.name"), Field::Name))
            .child(self.field(t!("account.field.sender"), Field::Sender))
            .child(row(t!("account.field.colour"), self.swatches(cx)))
            .child(row(t!("account.field.icon"), self.icons(cx)))
            .child(self.field(t!("account.field.aliases"), Field::Aliases))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(div().w(px(LABEL)).flex_none().pt_1().child(t!("account.field.signature")))
                    .child(div().flex_1().min_w_0().h(px(72.)).child(Textarea::new(&self.signature).h_full())),
            )
            .when(self.editing.is_none(), |page| {
                page.child(row("", div().pt_2().text_xs().text_color(muted).whitespace_normal().child(note)))
            })
    }
}

impl Render for AccountDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem =
            self.problem.clone().map(|problem| div().text_color(cx.theme().danger).whitespace_normal().child(problem));
        let note =
            self.note.clone().map(|note| div().text_color(cx.theme().muted_foreground).whitespace_normal().child(note));
        let cancel = Button::new("account-cancel")
            .outline()
            .label(t!("account.button.cancel"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        if self.editing.is_some() {
            let line = || div().h_px().my_1().bg(cx.theme().border);
            let save = Button::new("account-save")
                .primary()
                .label(t!("account.button.save"))
                .min_w(px(80.))
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
            let pages = v_flex()
                .id("account-pages")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap_2()
                .pr_2()
                .child(self.connect_page(cx))
                .child(line())
                .child(self.services_page(cx))
                .child(line())
                .child(self.finish_page(cx));
            return v_flex()
                .size_full()
                .gap_2()
                .text_sm()
                .child(pages)
                .children(problem.map(|problem| row("", problem)))
                .child(div().pt_2().child(responses(cx, [(Role::Main, save), (Role::Dismiss, cancel)])))
                .into_any_element();
        }
        let page = match self.step {
            PROVIDER => self.providers(cx).into_any_element(),
            CONNECT => self.connect_page(cx).into_any_element(),
            SERVICES => self.services_page(cx).into_any_element(),
            _ => self.finish_page(cx).into_any_element(),
        };
        let back = Button::new("account-back")
            .outline()
            .label(t!("account.button.back"))
            .min_w(px(80.))
            .disabled(self.step == PROVIDER)
            .on_click(cx.listener(|this, _, window, cx| this.go(this.step.saturating_sub(1), window, cx)));
        let next = Button::new("account-next")
            .primary()
            .label(if self.step == FINISH { t!("account.button.finish") } else { t!("account.button.next") })
            .min_w(px(80.))
            .disabled(self.looking)
            .on_click(cx.listener(|this, _, window, cx| this.next(window, cx)));
        v_flex()
            .track_focus(&self.focus)
            .w_full()
            .text_sm()
            .child(
                v_flex()
                    .h(px(WIZARD_HEIGHT))
                    .gap_3()
                    .child(div().text_color(cx.theme().muted_foreground).child(tr(STEPS[self.step].1)))
                    .child(self.stepper(cx))
                    .child(div().id("account-page").flex_1().min_h_0().overflow_y_scroll().child(page))
                    .children(note)
                    .children(problem),
            )
            .child(
                div().pt_2().child(responses(cx, [(Role::Other, back), (Role::Main, next), (Role::Dismiss, cancel)])),
            )
            .into_any_element()
    }
}
