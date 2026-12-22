use std::fs::{self, File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sm_store::Store;

const FORMAT: u32 = 1;
const APP: &str = "sironamail";
pub const STORE_FILE: &str = "sironamail.db";
const MOVED_IN: [&str; 2] = ["accounts.toml", "settings.toml"];

#[derive(Serialize, Deserialize)]
struct ProfileFile {
    format: u32,
    id: String,
}

pub struct Profile {
    dir: PathBuf,
    id: String,
    _lock: File,
}

pub fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    let partial = path.with_extension("part");
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options.open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&partial, path)
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

fn locate(args: &[String]) -> Option<(PathBuf, bool)> {
    let flag = args.iter().enumerate().find_map(|(at, arg)| match arg.strip_prefix("--profile=") {
        Some(dir) => Some(dir.to_string()),
        None => args.get(at + 1).filter(|_| arg == "--profile").cloned(),
    });
    let chosen = flag.or_else(|| std::env::var("SIRONAMAIL_PROFILE").ok().filter(|dir| !dir.is_empty()));
    match chosen {
        Some(dir) => Some((std::path::absolute(dir).ok()?, false)),
        None => Some((dirs::data_dir()?.join(APP), true)),
    }
}

// Later launches of an open profile hand their link to it here.
const DOOR: &str = "door";

// shortcut: Unix sockets only; on Windows a second launch still says the profile is open.
#[cfg(unix)]
impl Profile {
    // Each later launch sends a line: its mailto link, or nothing to only come forward.
    pub fn listen(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        use std::io::{BufRead, BufReader};
        let path = self.dir.join(DOOR);
        // Left behind by a launch that ended without tidying; the lock says none is open.
        let _ = fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path)
            .map_err(|error| eprintln!("later launches can't reach this one: {error}"))
            .ok()?;
        let (send, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok() && send.send(line.trim().to_string()).is_err() {
                    break;
                }
            }
        });
        Some(asked)
    }
}

// True when a launch of this profile is open and took the link.
#[cfg(unix)]
pub fn knock(args: &[String]) -> bool {
    let Some((dir, _)) = locate(args) else { return false };
    let Ok(mut door) = std::os::unix::net::UnixStream::connect(dir.join(DOOR)) else { return false };
    let link = args.iter().find(|arg| arg.to_ascii_lowercase().starts_with("mailto:")).cloned().unwrap_or_default();
    door.write_all(format!("{link}\n").as_bytes()).is_ok()
}

#[cfg(not(unix))]
impl Profile {
    pub fn listen(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        None
    }
}

#[cfg(not(unix))]
pub fn knock(_: &[String]) -> bool {
    false
}

fn move_in(old: &Path, dir: &Path) {
    for name in MOVED_IN {
        let (from, to) = (old.join(name), dir.join(name));
        if from.exists() && !to.exists() && fs::rename(&from, &to).is_err() && fs::copy(&from, &to).is_ok() {
            let _ = fs::remove_file(&from);
        }
    }
    let _ = fs::remove_dir(old);
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text == "lock" || text.ends_with(".part") || text.starts_with(STORE_FILE) {
            continue;
        }
        let (target, kind) = (to.join(&name), entry.file_type()?);
        if kind.is_dir() {
            fs::create_dir_all(&target)?;
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

impl Profile {
    pub fn open(args: &[String]) -> Result<Self, String> {
        let (dir, default) = locate(args).ok_or("This system has no folder for app data.")?;
        let profile = Self::open_at(dir)?;
        if default && let Some(old) = dirs::config_dir() {
            move_in(&old.join(APP), &profile.dir);
        }
        Ok(profile)
    }

    pub fn open_at(dir: PathBuf) -> Result<Self, String> {
        let shown = dir.display().to_string();
        let failed = |error: std::io::Error| format!("{shown}: {error}");
        private_dir(&dir).map_err(failed)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("lock"))
            .map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err("This profile is already open in another Sirona Mail window.".into());
            }
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        let path = dir.join("profile.toml");
        let id = match fs::read_to_string(&path) {
            Ok(text) => {
                let file: ProfileFile =
                    toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
                if file.format > FORMAT {
                    return Err(
                        "This profile was made by a newer version of Sirona Mail. Update Sirona Mail to open it."
                            .into(),
                    );
                }
                file.id
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).expect("the system gives random bytes");
                let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                let text = toml::to_string(&ProfileFile { format: FORMAT, id: id.clone() }).expect("plain values");
                write_atomic(&path, text.as_bytes(), false).map_err(failed)?;
                id
            }
            Err(error) => return Err(failed(error)),
        };
        Ok(Self { dir, id, _lock: lock })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn backup(&self, store: Option<&Store>, into: &Path) -> Result<PathBuf, String> {
        let into = std::path::absolute(into).map_err(|error| error.to_string())?;
        if into.starts_with(&self.dir) {
            return Err("Choose a folder outside the profile.".into());
        }
        let name = format!("Sirona Mail backup {}", chrono::Local::now().format("%Y-%m-%d %H%M"));
        let target = (1..)
            .map(|count| into.join(if count == 1 { name.clone() } else { format!("{name} {count}") }))
            .find(|target| !target.exists())
            .expect("a free name");
        fs::create_dir_all(&target).map_err(|error| format!("{}: {error}", target.display()))?;
        let copied = self.copy_into(store, &target);
        if copied.is_err() {
            let _ = fs::remove_dir_all(&target);
        }
        copied.map(|()| target)
    }

    fn copy_into(&self, store: Option<&Store>, target: &Path) -> Result<(), String> {
        let database = self.file(STORE_FILE);
        let opened;
        let store = match store {
            Some(store) => Some(store),
            None if database.exists() => {
                opened = Store::open(&database).map_err(|error| error.to_string())?;
                Some(&opened)
            }
            None => None,
        };
        if let Some(store) = store {
            store.backup(&target.join(STORE_FILE)).map_err(|error| error.to_string())?;
        }
        copy_tree(&self.dir, target).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::tests::scratch;

    #[test]
    fn locks_names_and_refuses_newer_profiles() {
        let dir = scratch("profile-open");
        let profile = Profile::open_at(dir.clone()).unwrap();
        assert_eq!(profile.id().len(), 32);
        assert!(Profile::open_at(dir.clone()).err().unwrap().contains("already open"));
        drop(profile);
        let again = Profile::open_at(dir.clone()).unwrap();
        assert_eq!(again.id().len(), 32);
        drop(again);
        let id = toml::from_str::<ProfileFile>(&fs::read_to_string(dir.join("profile.toml")).unwrap()).unwrap().id;
        fs::write(dir.join("profile.toml"), format!("format = 2\nid = \"{id}\"\n")).unwrap();
        assert!(Profile::open_at(dir).err().unwrap().contains("newer version"));
    }

    #[test]
    fn moves_older_files_in_without_overwriting() {
        let (old, dir) = (scratch("profile-old"), scratch("profile-new"));
        fs::write(old.join("accounts.toml"), "old accounts").unwrap();
        fs::write(old.join("settings.toml"), "old settings").unwrap();
        fs::write(dir.join("settings.toml"), "kept").unwrap();
        move_in(&old, &dir);
        assert_eq!(fs::read_to_string(dir.join("accounts.toml")).unwrap(), "old accounts");
        assert_eq!(fs::read_to_string(dir.join("settings.toml")).unwrap(), "kept");
        assert!(old.join("settings.toml").exists());
    }

    #[test]
    fn backs_up_a_consistent_copy_without_runtime_files() {
        let (dir, out) = (scratch("profile-backup"), scratch("profile-backup-out"));
        let profile = Profile::open_at(dir.clone()).unwrap();
        let store = Store::open(&profile.file(STORE_FILE)).unwrap();
        store.set_folders("you@example.com", &[]).unwrap();
        fs::write(profile.file("secrets.toml"), "format = 1\n").unwrap();
        fs::create_dir_all(profile.file("pictures")).unwrap();
        fs::write(profile.file("pictures").join("abc"), "picture").unwrap();
        fs::write(profile.file("settings.part"), "half").unwrap();
        let door = profile.listen();
        assert!(cfg!(not(unix)) || door.is_some());
        assert!(profile.backup(Some(&store), &dir.join("inside")).is_err());
        let target = profile.backup(Some(&store), &out).unwrap();
        let mut names: Vec<String> =
            fs::read_dir(&target).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into()).collect();
        names.sort();
        assert_eq!(names, ["pictures", "profile.toml", "secrets.toml", "sironamail.db"]);
        let copy = Store::open(&target.join(STORE_FILE)).unwrap();
        assert_eq!(copy.folders("you@example.com").unwrap(), Some(Vec::new()));
        assert_eq!(fs::read_to_string(target.join("pictures").join("abc")).unwrap(), "picture");
    }
}
