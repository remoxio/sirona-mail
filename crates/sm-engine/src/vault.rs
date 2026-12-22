use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::profile::write_atomic;

const APP: &str = "sironamail";
const FORMAT: u32 = 1;
const MEMORY_KIB: u32 = 65536;
const ITERATIONS: u32 = 3;
const PARALLELISM: u32 = 1;
pub const MIN_PASSWORD: usize = 8;

type DataKey = Zeroizing<[u8; 32]>;

pub trait KeyStore: Send + Sync {
    // Err: the store could not be asked (not running, locked, prompt cancelled), unlike Ok(None).
    fn get(&self, user: &str) -> Result<Option<String>, String>;
    fn set(&self, user: &str, value: &str) -> Result<(), String>;
    fn delete(&self, user: &str);
}

pub struct SystemKeys;

impl KeyStore for SystemKeys {
    fn get(&self, user: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(crate::KEYRING_SERVICE, user).map_err(|error| error.to_string())?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn set(&self, user: &str, value: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(crate::KEYRING_SERVICE, user).map_err(|error| error.to_string())?;
        entry.set_password(value).map_err(|error| error.to_string())
    }

    fn delete(&self, user: &str) {
        if let Ok(entry) = keyring::Entry::new(crate::KEYRING_SERVICE, user) {
            let _ = entry.delete_credential();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    Open,
    Locked,
    Reset,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MasterError {
    Wrong,
    TooShort,
    Failed,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    master: Option<Master>,
    #[serde(default)]
    secrets: BTreeMap<String, String>,
}

impl File {
    fn empty() -> Self {
        Self { format: FORMAT, ..Self::default() }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Master {
    salt: String,
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
    key: String,
}

struct State {
    file: File,
    key: Option<DataKey>,
}

pub struct Vault {
    path: PathBuf,
    entry: String,
    keys: Box<dyn KeyStore>,
    state: Mutex<State>,
    open: watch::Sender<bool>,
    // False while the password store can't be read: secrets live in memory and the file is left alone.
    on_disk: bool,
}

fn label(what: &str) -> String {
    format!("{APP}/{what}")
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes
}

pub(crate) fn seal(key: &[u8; 32], aad: &str, plain: &[u8]) -> String {
    let nonce = random::<24>();
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let sealed = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: aad.as_bytes() })
        .expect("short values always encrypt");
    format!("v1:{}", STANDARD.encode([&nonce[..], &sealed].concat()))
}

pub(crate) fn unseal(key: &[u8; 32], aad: &str, value: &str) -> Option<Zeroizing<Vec<u8>>> {
    let bytes = STANDARD.decode(value.strip_prefix("v1:")?).ok()?;
    let (nonce, sealed) = bytes.split_at_checked(24)?;
    let nonce: [u8; 24] = nonce.try_into().ok()?;
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    cipher.decrypt(&XNonce::from(nonce), Payload { msg: sealed, aad: aad.as_bytes() }).ok().map(Zeroizing::new)
}

fn to_key(bytes: &[u8]) -> Option<DataKey> {
    Some(Zeroizing::new(bytes.try_into().ok()?))
}

fn derive(password: &str, master: &Master) -> Option<DataKey> {
    let salt = STANDARD.decode(&master.salt).ok()?;
    let params = argon2::Params::new(master.memory_kib, master.iterations, master.parallelism, Some(32)).ok()?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = Zeroizing::new([0; 32]);
    argon.hash_password_into(password.as_bytes(), &salt, &mut key[..]).ok()?;
    Some(key)
}

// A key from a short shared code, with the vault's own Argon2id settings.
pub(crate) fn code_key(code: &str, salt: &[u8]) -> Option<DataKey> {
    let master = Master {
        salt: STANDARD.encode(salt),
        memory_kib: MEMORY_KIB,
        iterations: ITERATIONS,
        parallelism: PARALLELISM,
        key: String::new(),
    };
    derive(code, &master)
}

fn unwrap_key(password: &str, master: &Master) -> Option<DataKey> {
    let master_key = derive(password, master)?;
    to_key(&unseal(&master_key, &label("data-key"), &master.key)?)
}

impl Vault {
    pub fn open(path: PathBuf, profile_id: &str, keys: Box<dyn KeyStore>) -> (Self, Opened) {
        let entry = format!("profile-key:{profile_id}");
        let (file, mut opened) = match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<File>(&text) {
                Ok(file) => (file, Opened::Open),
                Err(_) => (File::empty(), Opened::Reset),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (File::empty(), Opened::Open),
            Err(_) => (File::empty(), Opened::Reset),
        };
        let (mut key, mut on_disk) = (None, true);
        if let Some(check) = &file.check {
            let stored = keys.get(&entry);
            if let Err(problem) = &stored {
                eprintln!("the system password store could not be read: {problem}");
                on_disk = file.master.is_some();
            }
            key = stored
                .ok()
                .flatten()
                .and_then(|text| STANDARD.decode(text).ok())
                .and_then(|bytes| to_key(&bytes))
                .filter(|key| unseal(key, &label("check"), check).is_some());
            if key.is_none() {
                opened = if file.master.is_some() { Opened::Locked } else { Opened::Reset };
            }
        }
        // Set aside, never erased: the secrets may open again once the password store does.
        let file = if opened == Opened::Reset {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            if on_disk {
                let _ = std::fs::rename(&path, path.with_extension(format!("toml.unopened-{}", stamp.as_secs())));
            }
            File::empty()
        } else {
            file
        };
        let vault = Self {
            path,
            entry,
            keys,
            state: Mutex::new(State { file, key }),
            open: watch::Sender::new(opened != Opened::Locked),
            on_disk,
        };
        (vault, opened)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, file: &File) -> bool {
        if !self.on_disk {
            return true;
        }
        let written = toml::to_string(file)
            .map_err(|error| error.to_string())
            .and_then(|text| write_atomic(&self.path, text.as_bytes(), true).map_err(|error| error.to_string()));
        if let Err(problem) = &written {
            eprintln!("{}: {problem}", self.path.display());
        }
        written.is_ok()
    }

    fn key(&self, state: &mut State) -> DataKey {
        if let Some(key) = &state.key {
            return key.clone();
        }
        let key = Zeroizing::new(random::<32>());
        if self.on_disk
            && let Err(problem) = self.keys.set(&self.entry, &STANDARD.encode(*key))
        {
            eprintln!("the profile key could not be saved in the system password store: {problem}");
        }
        state.file.check = Some(seal(&key, &label("check"), format!("{APP} vault").as_bytes()));
        state.key = Some(key.clone());
        key
    }

    pub async fn ready(&self) {
        let _ = self.open.subscribe().wait_for(|open| *open).await;
    }

    pub fn locked(&self) -> bool {
        !*self.open.borrow()
    }

    pub fn has_master(&self) -> bool {
        self.state().file.master.is_some()
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let stored = {
            let state = self.state();
            let found = state.key.as_ref().zip(state.file.secrets.get(name));
            found.and_then(|(key, value)| unseal(key, &label(&format!("secret/{name}")), value))
        };
        if let Some(plain) = stored {
            return String::from_utf8(plain.to_vec()).ok();
        }
        let legacy = self.keys.get(name).ok().flatten()?;
        if self.set(name, &legacy) {
            self.keys.delete(name);
        }
        Some(legacy)
    }

    pub fn set(&self, name: &str, secret: &str) -> bool {
        if self.locked() {
            return false;
        }
        let mut state = self.state();
        let key = self.key(&mut state);
        let sealed = seal(&key, &label(&format!("secret/{name}")), secret.as_bytes());
        state.file.secrets.insert(name.to_string(), sealed);
        self.write(&state.file)
    }

    // Also the system store, used by older versions.
    pub fn forget(&self, name: &str) {
        let mut state = self.state();
        if state.file.secrets.remove(name).is_some() {
            self.write(&state.file);
        }
        drop(state);
        self.keys.delete(name);
    }

    pub fn unlock(&self, password: &str) -> Result<(), MasterError> {
        let master = self.state().file.master.clone().ok_or(MasterError::Wrong)?;
        let key = unwrap_key(password, &master).ok_or(MasterError::Wrong)?;
        if let Err(problem) = self.keys.set(&self.entry, &STANDARD.encode(*key)) {
            eprintln!("the profile key could not be saved in the system password store: {problem}");
        }
        self.state().key = Some(key);
        self.open.send_replace(true);
        Ok(())
    }

    pub fn forget_secrets(&self) {
        let mut state = self.state();
        state.file = File::empty();
        state.key = None;
        self.keys.delete(&self.entry);
        self.write(&state.file);
        drop(state);
        self.open.send_replace(true);
    }

    pub fn set_master(&self, current: Option<&str>, new: Option<&str>) -> Result<(), MasterError> {
        if self.locked() {
            return Err(MasterError::Wrong);
        }
        if new.is_some_and(|new| new.chars().count() < MIN_PASSWORD) {
            return Err(MasterError::TooShort);
        }
        if let Some(master) = self.state().file.master.clone() {
            unwrap_key(current.unwrap_or_default(), &master).ok_or(MasterError::Wrong)?;
        }
        let master = match new {
            Some(new) => {
                let key = self.key(&mut self.state());
                let mut master = Master {
                    salt: STANDARD.encode(random::<16>()),
                    memory_kib: MEMORY_KIB,
                    iterations: ITERATIONS,
                    parallelism: PARALLELISM,
                    key: String::new(),
                };
                let master_key = derive(new, &master).ok_or(MasterError::Failed)?;
                master.key = seal(&master_key, &label("data-key"), &key[..]);
                Some(master)
            }
            None => None,
        };
        let mut state = self.state();
        state.file.master = master;
        if self.write(&state.file) { Ok(()) } else { Err(MasterError::Failed) }
    }

    pub fn forget_on_this_computer(&self) {
        if self.has_master() {
            self.keys.delete(&self.entry);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::*;

    #[derive(Clone, Default)]
    pub(crate) struct MemoryKeys(Arc<Mutex<HashMap<String, String>>>);

    impl KeyStore for MemoryKeys {
        fn get(&self, user: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(user).cloned())
        }

        fn set(&self, user: &str, value: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(user.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, user: &str) {
            self.0.lock().unwrap().remove(user);
        }
    }

    struct BrokenKeys;

    impl KeyStore for BrokenKeys {
        fn get(&self, _: &str) -> Result<Option<String>, String> {
            Err("not running".into())
        }

        fn set(&self, _: &str, _: &str) -> Result<(), String> {
            Err("not running".into())
        }

        fn delete(&self, _: &str) {}
    }

    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sironamail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open(dir: &std::path::Path, keys: &MemoryKeys) -> (Vault, Opened) {
        Vault::open(dir.join("secrets.toml"), "test", Box::new(keys.clone()))
    }

    #[test]
    fn keeps_secrets_encrypted_and_bound_to_their_name() {
        let (dir, keys) = (scratch("vault-names"), MemoryKeys::default());
        let (vault, opened) = open(&dir, &keys);
        assert_eq!(opened, Opened::Open);
        assert!(vault.set("you@example.com", "hunter2-secret"));
        assert_eq!(vault.get("you@example.com").as_deref(), Some("hunter2-secret"));
        let text = std::fs::read_to_string(dir.join("secrets.toml")).unwrap();
        assert!(!text.contains("hunter2"));
        let moved = text.replace("\"you@example.com\"", "\"other@example.com\"");
        std::fs::write(dir.join("secrets.toml"), moved).unwrap();
        let (vault, opened) = open(&dir, &keys);
        assert_eq!(opened, Opened::Open);
        assert_eq!(vault.get("other@example.com"), None);
        let (vault, _) = open(&dir, &keys);
        assert!(vault.set("you@example.com", "again"));
        assert_eq!(open(&dir, &keys).0.get("you@example.com").as_deref(), Some("again"));
    }

    #[test]
    fn forgets_one_secret_and_its_old_keyring_entry() {
        let (dir, keys) = (scratch("vault-forget"), MemoryKeys::default());
        let (vault, _) = open(&dir, &keys);
        vault.set("gone@example.com", "one");
        vault.set("kept@example.com", "two");
        keys.set("gone@example.com", "legacy").unwrap();
        vault.forget("gone@example.com");
        let (vault, _) = open(&dir, &keys);
        assert_eq!(vault.get("gone@example.com"), None);
        assert_eq!(vault.get("kept@example.com").as_deref(), Some("two"));
    }

    #[test]
    fn without_a_master_password_a_new_computer_starts_over() {
        let dir = scratch("vault-reset");
        let (vault, _) = open(&dir, &MemoryKeys::default());
        vault.set("you@example.com", "secret");
        let fresh = MemoryKeys::default();
        let (vault, opened) = open(&dir, &fresh);
        assert_eq!(opened, Opened::Reset);
        assert_eq!(vault.get("you@example.com"), None);
        assert!(vault.set("you@example.com", "new"));
        assert_eq!(open(&dir, &fresh).0.get("you@example.com").as_deref(), Some("new"));
    }

    #[test]
    fn the_master_password_unlocks_a_restored_profile_once() {
        let dir = scratch("vault-master");
        let (vault, _) = open(&dir, &MemoryKeys::default());
        vault.set("you@example.com", "secret");
        assert_eq!(vault.set_master(None, Some("short")), Err(MasterError::TooShort));
        vault.set_master(None, Some("correct horse")).unwrap();
        let fresh = MemoryKeys::default();
        let (vault, opened) = open(&dir, &fresh);
        assert_eq!(opened, Opened::Locked);
        assert!(!vault.set("you@example.com", "clobbered"));
        assert_eq!(vault.unlock("wrong horse"), Err(MasterError::Wrong));
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| runtime.block_on(vault.ready()));
            vault.unlock("correct horse").unwrap();
            waiting.join().unwrap();
        });
        assert_eq!(vault.get("you@example.com").as_deref(), Some("secret"));
        let (again, opened) = open(&dir, &fresh);
        assert_eq!((opened, again.get("you@example.com").as_deref()), (Opened::Open, Some("secret")));
    }

    #[test]
    fn changes_removes_and_forgets_the_master_password() {
        let (dir, keys) = (scratch("vault-change"), MemoryKeys::default());
        let (vault, _) = open(&dir, &keys);
        vault.set("you@example.com", "secret");
        vault.set_master(None, Some("first password")).unwrap();
        assert_eq!(vault.set_master(Some("nope"), Some("second password")), Err(MasterError::Wrong));
        vault.set_master(Some("first password"), Some("second password")).unwrap();
        let (moved, _) = open(&dir, &MemoryKeys::default());
        assert_eq!(moved.unlock("first password"), Err(MasterError::Wrong));
        moved.unlock("second password").unwrap();
        assert_eq!(moved.get("you@example.com").as_deref(), Some("secret"));
        vault.forget_on_this_computer();
        assert_eq!(open(&dir, &keys).1, Opened::Locked);
        let (vault, _) = open(&dir, &keys);
        vault.unlock("second password").unwrap();
        vault.set_master(Some("second password"), None).unwrap();
        assert!(!vault.has_master());
        assert_eq!(open(&dir, &MemoryKeys::default()).1, Opened::Reset);
    }

    #[test]
    fn moves_older_per_account_entries_into_the_vault() {
        let (dir, keys) = (scratch("vault-legacy"), MemoryKeys::default());
        keys.set("you@example.com", "from the keyring").unwrap();
        let (vault, _) = open(&dir, &keys);
        assert_eq!(vault.get("you@example.com").as_deref(), Some("from the keyring"));
        assert_eq!(keys.get("you@example.com"), Ok(None));
        assert_eq!(open(&dir, &keys).0.get("you@example.com").as_deref(), Some("from the keyring"));
    }

    #[test]
    fn an_unreadable_password_store_leaves_the_secrets_file_alone() {
        let (dir, keys) = (scratch("vault-broken"), MemoryKeys::default());
        open(&dir, &keys).0.set("you@example.com", "secret");
        let before = std::fs::read(dir.join("secrets.toml")).unwrap();
        let (vault, opened) = Vault::open(dir.join("secrets.toml"), "test", Box::new(BrokenKeys));
        assert_eq!(opened, Opened::Reset);
        assert!(vault.set("you@example.com", "typed again"));
        assert_eq!(vault.get("you@example.com").as_deref(), Some("typed again"));
        assert_eq!(std::fs::read(dir.join("secrets.toml")).unwrap(), before);
        assert_eq!(open(&dir, &keys).0.get("you@example.com").as_deref(), Some("secret"));
    }

    #[test]
    fn a_damaged_secrets_file_is_set_aside_not_overwritten() {
        let dir = scratch("vault-damaged");
        std::fs::write(dir.join("secrets.toml"), b"format = 1\n\xff\xfe").unwrap();
        let (vault, opened) = open(&dir, &MemoryKeys::default());
        assert_eq!(opened, Opened::Reset);
        assert!(vault.set("you@example.com", "new"));
        let aside = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains("unopened"));
        assert!(aside);
    }
}
