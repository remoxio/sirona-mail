// About Sirona Mail: what it is, and what it is made with.

pub const NAME: &str = "Sirona Mail";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
// Keys of l10n messages, as are the parts' `what`.
pub const TAGLINE: &str = "about.tagline";
pub const WEBSITE: &str = "https://github.com/remoxio/sirona-mail";
// Its licence's name, and its text.
pub const LICENCE: (&str, &str) =
    ("GNU General Public License 3.0 or later", "https://www.gnu.org/licenses/gpl-3.0.html");
pub const TRADEMARKS: &str = "about.trademarks";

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

// The release's folder for this computer, as packaging/linux/package.sh names it; other systems have none yet.
pub fn release_folder(version: &str) -> Option<String> {
    let arch = std::env::consts::ARCH;
    (std::env::consts::OS == "linux").then(|| format!("sirona-mail-{version}-linux-{arch}"))
}
pub const CHECKSUMS: &str = "SHA256SUMS";

// The SHA-256 a `sha256sum` list gives `name`, in lower case.
pub fn checksum_for(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| sum.to_ascii_lowercase())
    })
}

#[test]
fn finds_a_files_checksum_in_the_list() {
    let sum = "A".repeat(64);
    let list = format!("{}  sironamail-aarch64-linux\n{sum} *sirona-mail-1.0-linux-x86_64.tar.gz\n", "b".repeat(64));
    assert_eq!(checksum_for(&list, "sirona-mail-1.0-linux-x86_64.tar.gz"), Some("a".repeat(64)));
    assert_eq!(checksum_for(&list, "sironamail"), None);
    assert_eq!(checksum_for("short  sironamail", "sironamail"), None);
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
    part("Lucide", "about.part.lucide", "ISC", "https://lucide.dev"),
    part("Simple Icons", "about.part.simple_icons", "CC0 1.0", "https://simpleicons.org"),
];

pub const LIBRARIES: &[Part] = &[
    part("GPUI", "about.part.gpui", "Apache 2.0", "https://github.com/zed-industries/zed"),
    part("GPUI Kit", "about.part.gpui_kit", "Apache 2.0", "https://github.com/longbridge/gpui-component"),
    part("Chromium", "about.part.chromium", "BSD and others", "https://www.chromium.org"),
    part("Chromium Embedded Framework", "about.part.cef", "BSD", "https://github.com/chromiumembedded/cef"),
    part("cef-rs", "about.part.cef_rs", "MIT or Apache 2.0", "https://github.com/tauri-apps/cef-rs"),
    part("async-imap", "about.part.async_imap", "MIT or Apache 2.0", "https://github.com/chatmail/async-imap"),
    part("lettre", "about.part.lettre", "MIT", "https://github.com/lettre/lettre"),
    part(
        "mail-parser, mail-builder",
        "about.part.mail_parser",
        "MIT or Apache 2.0",
        "https://github.com/stalwartlabs/mail-parser",
    ),
    part("calcard", "about.part.calcard", "MIT or Apache 2.0", "https://github.com/stalwartlabs/calcard"),
    part("roxmltree", "about.part.roxmltree", "MIT or Apache 2.0", "https://github.com/RazrFalcon/roxmltree"),
    part("reqwest", "about.part.reqwest", "MIT or Apache 2.0", "https://github.com/seanmonstar/reqwest"),
    part("rustls", "about.part.rustls", "Apache 2.0, ISC or MIT", "https://github.com/rustls/rustls"),
    part("hickory-resolver", "about.part.hickory", "MIT or Apache 2.0", "https://github.com/hickory-dns/hickory-dns"),
    part("rusqlite, SQLite", "about.part.rusqlite", "MIT; public domain", "https://github.com/rusqlite/rusqlite"),
    part("spellbook", "about.part.spellbook", "MPL 2.0", "https://github.com/helix-editor/spellbook"),
    part("keyring", "about.part.keyring", "MIT or Apache 2.0", "https://github.com/open-source-cooperative/keyring-rs"),
    part("RustCrypto", "about.part.rustcrypto", "MIT or Apache 2.0", "https://github.com/RustCrypto"),
    part("zbus", "about.part.zbus", "MIT", "https://github.com/z-galaxy/zbus"),
    part(
        "chrono, jiff",
        "about.part.chrono",
        "MIT or Apache 2.0; Unlicense or MIT",
        "https://github.com/BurntSushi/jiff",
    ),
    part("tokio", "about.part.tokio", "MIT", "https://github.com/tokio-rs/tokio"),
    part("serde", "about.part.serde", "MIT or Apache 2.0", "https://github.com/serde-rs/serde"),
];
