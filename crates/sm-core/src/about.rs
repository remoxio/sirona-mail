// About Sirona Mail: what it is, and what it is made with.

pub const NAME: &str = "Sirona Mail";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const TAGLINE: &str = "Mail, calendar and contacts for your accounts, on your desktop.";
pub const WEBSITE: &str = "https://github.com/remoxio/sirona-mail";
// Its licence's name, and its text.
pub const LICENCE: (&str, &str) =
    ("GNU General Public License 3.0 or later", "https://www.gnu.org/licenses/gpl-3.0.html");
pub const TRADEMARKS: &str = "Google and Gmail are trademarks of Google LLC. Microsoft and Outlook are trademarks of the Microsoft group of companies. Apple and iCloud are trademarks of Apple Inc., registered in the U.S. and other countries. Yahoo, AOL and Fastmail are trademarks of their owners. Their names and logos only show which service an account is on; Sirona Mail is not affiliated with or endorsed by them.";

// Whether a release tag ("v1.2.0") is a later version than `current`; pre-releases and odd tags are not.
pub fn newer(current: &str, tag: &str) -> bool {
    let parse = |version: &str| -> Option<Vec<u64>> {
        version.trim_start_matches('v').split('.').map(|part| part.parse().ok()).collect()
    };
    matches!((parse(current), parse(tag)), (Some(current), Some(tag)) if tag > current)
}

#[test]
fn compares_versions_by_number() {
    assert!(newer("0.9.0", "v0.10.0") && newer("1.2", "1.2.1"));
    assert!(!newer("1.2.0", "v1.2.0") && !newer("1.2.0", "1.1.9") && !newer("1.0.0", "v2.0.0-beta"));
}

// Another project's work in it: its name, what it does here, its licence and site.
pub struct Part {
    pub name: &'static str,
    pub what: &'static str,
    pub licence: &'static str,
    pub website: &'static str,
}

const fn part(name: &'static str, what: &'static str, licence: &'static str, website: &'static str) -> Part {
    Part { name, what, licence, website }
}

// Shipped parts besides libraries; Cargo.lock has every crate.
pub const SHIPPED: &[Part] = &[
    part("Lucide", "The icons.", "ISC", "https://lucide.dev"),
    part("Simple Icons", "The Apple logo on the account list.", "CC0 1.0", "https://simpleicons.org"),
];

pub const LIBRARIES: &[Part] = &[
    part("GPUI", "Draws the windows.", "Apache 2.0", "https://github.com/zed-industries/zed"),
    part(
        "GPUI Kit",
        "Buttons, lists, menus and dialogs.",
        "Apache 2.0",
        "https://github.com/longbridge/gpui-component",
    ),
    part("Blitz", "Shows HTML mail.", "MIT or Apache 2.0", "https://github.com/DioxusLabs/blitz"),
    part(
        "Vello CPU, Parley",
        "Paints HTML mail and lays out its text.",
        "MIT or Apache 2.0",
        "https://github.com/linebender",
    ),
    part("async-imap", "Talks to IMAP servers.", "MIT or Apache 2.0", "https://github.com/chatmail/async-imap"),
    part("lettre", "Sends mail over SMTP.", "MIT", "https://github.com/lettre/lettre"),
    part(
        "mail-parser, mail-builder",
        "Reads and writes messages.",
        "MIT or Apache 2.0",
        "https://github.com/stalwartlabs/mail-parser",
    ),
    part(
        "calcard",
        "Reads and writes calendars and contact cards.",
        "MIT or Apache 2.0",
        "https://github.com/stalwartlabs/calcard",
    ),
    part(
        "roxmltree",
        "Reads CalDAV and CardDAV answers.",
        "MIT or Apache 2.0",
        "https://github.com/RazrFalcon/roxmltree",
    ),
    part(
        "reqwest",
        "Talks to Microsoft Graph, Gmail and web calendars.",
        "MIT or Apache 2.0",
        "https://github.com/seanmonstar/reqwest",
    ),
    part("rustls", "Encrypts every connection.", "Apache 2.0, ISC or MIT", "https://github.com/rustls/rustls"),
    part(
        "hickory-resolver",
        "Finds an address's mail servers.",
        "MIT or Apache 2.0",
        "https://github.com/hickory-dns/hickory-dns",
    ),
    part(
        "rusqlite, SQLite",
        "Keeps mail for offline reading.",
        "MIT; public domain",
        "https://github.com/rusqlite/rusqlite",
    ),
    part(
        "spellbook",
        "Checks spelling with Hunspell dictionaries.",
        "MPL 2.0",
        "https://github.com/helix-editor/spellbook",
    ),
    part(
        "keyring",
        "Keeps passwords in the system's keyring.",
        "MIT or Apache 2.0",
        "https://github.com/open-source-cooperative/keyring-rs",
    ),
    part(
        "RustCrypto",
        "Locks the profile with a master password.",
        "MIT or Apache 2.0",
        "https://github.com/RustCrypto",
    ),
    part("zbus", "Talks to the Linux desktop.", "MIT", "https://github.com/z-galaxy/zbus"),
    part(
        "chrono, jiff",
        "Dates and time zones.",
        "MIT or Apache 2.0; Unlicense or MIT",
        "https://github.com/BurntSushi/jiff",
    ),
    part("tokio", "Runs the network work.", "MIT", "https://github.com/tokio-rs/tokio"),
    part("serde", "Reads and writes settings.", "MIT or Apache 2.0", "https://github.com/serde-rs/serde"),
];
