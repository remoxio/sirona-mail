// Mails' web pictures: fetched for the pages that may show them, and kept on disk.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

const MAX_DOWNLOAD: u64 = 10 * 1024 * 1024;
const MAX_DISK: u64 = 512 * 1024 * 1024;

static CLIENT: LazyLock<Option<reqwest::blocking::Client>> = LazyLock::new(|| {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Mozilla/5.0")
        .referer(false)
        .build()
        .ok()
});

static DISK: OnceLock<PathBuf> = OnceLock::new();

pub fn keep_in(dir: PathBuf) {
    #[cfg(unix)]
    let made = std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700).create(&dir);
    #[cfg(not(unix))]
    let made = std::fs::create_dir_all(&dir);
    if made.is_ok() && DISK.set(dir.clone()).is_ok() {
        // shortcut: pruned at start only; prune after writes if it grows too much.
        std::thread::spawn(move || prune(&dir, MAX_DISK));
    }
}

fn picture_file(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!("{:x}", Sha256::digest(url.as_bytes())))
}

fn from_disk(url: &str) -> Option<Vec<u8>> {
    let file = picture_file(DISK.get()?, url);
    let bytes = std::fs::read(&file).ok()?;
    let _ = std::fs::File::options().write(true).open(&file).and_then(|opened| opened.set_modified(SystemTime::now()));
    Some(bytes)
}

fn to_disk(url: &str, bytes: &[u8]) {
    let Some(dir) = DISK.get() else { return };
    let file = picture_file(dir, url);
    let partial = file.with_extension("part");
    if std::fs::write(&partial, bytes).is_ok() {
        let _ = std::fs::rename(&partial, &file);
    }
}

fn prune(dir: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

fn download(url: &str) -> Option<Vec<u8>> {
    let response = CLIENT.as_ref()?.get(url).send().ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    response.take(MAX_DOWNLOAD).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

// Blocking: from the disk or the web.
pub fn picture(url: &str) -> Option<Vec<u8>> {
    let bytes = from_disk(url).or_else(|| {
        let bytes = download(url)?;
        to_disk(url, &bytes);
        Some(bytes)
    })?;
    (!bytes.is_empty()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn downloads_a_picture_once() {
        let dir = std::env::temp_dir().join(format!("sm-pictures-{}", std::process::id()));
        keep_in(dir.clone());
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.png", server.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let _ = stream.read(&mut [0; 2048]).unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nkept").unwrap();
        });
        assert_eq!(picture(&url).as_deref(), Some(&b"kept"[..]));
        served.join().unwrap();
        // The server is gone: this one comes from the disk.
        assert_eq!(picture(&url).as_deref(), Some(&b"kept"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drops_the_least_recently_used_pictures_past_the_limit() {
        let dir = std::env::temp_dir().join(format!("sm-pictures-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) =
            (picture_file(&dir, "https://example.com/old.png"), picture_file(&dir, "https://example.com/new.png"));
        std::fs::write(&old, [1; 600]).unwrap();
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        std::fs::write(&new, [2; 600]).unwrap();
        prune(&dir, 1000);
        assert!(!old.exists() && new.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
