// Accounts passed to another device as one line: QR code, file or pasted text.
// SIRONAMAIL1:<salt>:<sealed, deflated accounts.toml>, sealed with a key from a one-time code.
use std::collections::BTreeMap;
use std::io::{Read, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::Deserialize;

use crate::vault::{code_key, random, seal, unseal};
use crate::{AccountConfig, account_file, parse_accounts};

const HEAD: &str = "SIRONAMAIL1:";
const AAD: &str = "sironamail/share";
// No 0/O, 1/I/L or U: read aloud and typed without mistakes.
const LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";
const MOST: u64 = 1 << 20;

// Ten letters, about 49 bits; Argon2id makes each guess slow.
pub fn share_code() -> String {
    let picked: [u8; 10] = random();
    let letters: String = picked.iter().map(|byte| LETTERS[*byte as usize % LETTERS.len()] as char).collect();
    format!("{}-{}", &letters[..5], &letters[5..])
}

fn plain_code(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

// Slow (Argon2id): run it off the UI thread.
pub fn pack(accounts: &[AccountConfig], passwords: &BTreeMap<String, String>, code: &str) -> String {
    let text = account_file::accounts_text(accounts, passwords);
    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::best());
    deflate.write_all(text.as_bytes()).expect("writes to memory");
    let deflated = deflate.finish().expect("writes to memory");
    let salt: [u8; 16] = random();
    let key = code_key(&plain_code(code), &salt).expect("fixed Argon2 settings");
    format!("{HEAD}{}:{}", STANDARD.encode(salt), seal(&key, AAD, &deflated))
}

#[derive(Deserialize)]
struct Passwords {
    #[serde(default)]
    passwords: BTreeMap<String, String>,
}

pub type Unpacked = (Vec<AccountConfig>, BTreeMap<String, String>);

// Slow too. Takes the line with spaces or line breaks around or inside it.
pub fn unpack(shared: &str, code: &str) -> Result<Unpacked, String> {
    let shared: String = shared.split_whitespace().collect();
    let not_shared = || "This is not text shared from Sirona Mail.".to_string();
    let (salt, sealed) = shared.strip_prefix(HEAD).and_then(|rest| rest.split_once(':')).ok_or_else(not_shared)?;
    let salt = STANDARD.decode(salt).map_err(|_| not_shared())?;
    let key = code_key(&plain_code(code), &salt).ok_or_else(not_shared)?;
    let deflated = unseal(&key, AAD, sealed).ok_or("The code is wrong, or the text is not whole.")?;
    let mut text = String::new();
    DeflateDecoder::new(&deflated[..]).take(MOST).read_to_string(&mut text).map_err(|_| not_shared())?;
    let accounts = parse_accounts(&text)?;
    let passwords = toml::from_str::<Passwords>(&text).map_err(|error| error.to_string())?.passwords;
    Ok((accounts, passwords))
}

// The shared line as a QR code picture, when it fits in one.
pub fn qr_svg(shared: &str) -> Option<String> {
    let code = qrcode::QrCode::with_error_correction_level(shared.as_bytes(), qrcode::EcLevel::L).ok()?;
    Some(code.render::<qrcode::render::svg::Color>().min_dimensions(320, 320).quiet_zone(true).build())
}

// The shared accounts not here yet, by address, with their passwords.
pub fn missing((accounts, mut passwords): Unpacked, have: &[AccountConfig]) -> Unpacked {
    let here = |account: &AccountConfig| have.iter().any(|known| known.address.eq_ignore_ascii_case(&account.address));
    let new: Vec<AccountConfig> = accounts.into_iter().filter(|account| !here(account)).collect();
    passwords.retain(|address, _| new.iter().any(|account| account.address == *address));
    (new, passwords)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(address: &str) -> AccountConfig {
        let text = format!(
            "[[account]]\nname = \"Work\"\naddress = \"{address}\"\ncolor = 0x30B0C7\nicon = \"text:iC\"\nimap = {{ host = \"imap.example.com\", port = 993, username = \"{address}\" }}"
        );
        parse_accounts(&text).unwrap().remove(0)
    }

    #[test]
    fn unpacks_what_it_packed_with_the_code_only() {
        let accounts = [account("a@example.com"), account("b@example.com")];
        let passwords = BTreeMap::from([("a@example.com".to_string(), "secret".to_string())]);
        let code = share_code();
        assert_eq!(code.len(), 11);
        let shared = pack(&accounts, &passwords, &code);
        let (back, back_passwords) = unpack(&format!("  {shared}\n"), &code.to_lowercase().replace('-', " ")).unwrap();
        assert_eq!(back, accounts);
        assert_eq!(back_passwords, passwords);
        assert!(unpack(&shared, "AAAAA-AAAAA").unwrap_err().contains("code is wrong"));
        assert!(unpack("hello", &code).unwrap_err().contains("not text shared"));
        let (new, passwords) = missing(unpack(&shared, &code).unwrap(), &[account("A@example.com")]);
        assert_eq!(new, [account("b@example.com")]);
        assert!(passwords.is_empty());
        assert!(qr_svg(&shared).unwrap().starts_with("<?xml"));
    }
}
