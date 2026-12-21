use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};
use sm_core::Attachment;

use crate::write_atomic;

pub(crate) const MAX_FILES: u64 = 1024 * 1024 * 1024;
const MAX_NAME: usize = 200;
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

// Sender-chosen name: keep it in its folder and Windows-safe.
pub fn safe_name(name: &str) -> String {
    let replaced: String =
        name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let mut name = replaced.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    if name.len() > MAX_NAME {
        let extension = Path::new(&name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let extension = if extension.len() < 20 { extension } else { String::new() };
        let mut stem = name[..name.len() - extension.len()].to_string();
        while stem.len() + extension.len() > MAX_NAME {
            stem.pop();
        }
        name = format!("{}{extension}", stem.trim_end_matches(['.', ' ']));
    }
    let stem = name.split('.').next().unwrap_or_default();
    if RESERVED.iter().any(|reserved| reserved.eq_ignore_ascii_case(stem)) {
        name = format!("_{name}");
    }
    if name.is_empty() { "attachment".into() } else { name }
}

// One folder per attachment keeps the original name.
pub fn attachment_file(files: &Path, address: &str, folder: &str, id: &str, attachment: &Attachment) -> PathBuf {
    let key = [address, folder, id, &attachment.id].join("\0");
    files.join(format!("{:x}", Sha256::digest(key.as_bytes()))).join(safe_name(&attachment.name))
}

// Read-only so edits aren't saved into the cache.
pub fn save(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(file.parent().unwrap_or(file))?;
    write_atomic(file, bytes, true)?;
    let mut permissions = fs::metadata(file)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(file, permissions)
}

// shortcut: evicts the oldest download, not LRU; track opens if needed.
pub fn prune(files: &Path, limit: u64) {
    let mut found: Vec<(SystemTime, u64, PathBuf)> = fs::read_dir(files)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|folder| fs::read_dir(folder.path()).into_iter().flatten().flatten())
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    found.sort();
    let mut total: u64 = found.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in found {
        if total <= limit {
            break;
        }
        // Windows refuses to delete a read-only file.
        #[cfg(windows)]
        if let Ok(meta) = fs::metadata(&path) {
            let mut permissions = meta.permissions();
            permissions.set_readonly(false);
            let _ = fs::set_permissions(&path, permissions);
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
            let _ = path.parent().map(fs::remove_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_names_inside_their_folder_and_legal_everywhere() {
        let named = |name: &str| safe_name(name);
        assert_eq!(named("árlista 2026.pdf"), "árlista 2026.pdf");
        assert_eq!(named("../../.bashrc"), "_.._.bashrc");
        assert_eq!(named(".."), "attachment");
        assert_eq!(named(r"C:\Windows\x.exe"), "C__Windows_x.exe");
        assert_eq!(named("a\u{0}b\nc.txt"), "a_b_c.txt");
        assert_eq!(named("report.pdf. . "), "report.pdf");
        assert_eq!(named("con.txt"), "_con.txt");
        assert_eq!(named("  "), "attachment");
        let long = named(&format!("{}.docx", "é".repeat(300)));
        assert!(long.len() <= MAX_NAME && long.ends_with("é.docx"), "{long}");
    }

    #[test]
    fn saves_one_folder_per_attachment_and_drops_the_oldest_past_the_limit() {
        let files = std::env::temp_dir().join(format!("sm-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&files);
        let attachment = |id: &str| Attachment { id: id.into(), name: "a.pdf".into(), mime: String::new(), size: 0 };
        let (old, new) = (
            attachment_file(&files, "a@x", "INBOX", "7", &attachment("2")),
            attachment_file(&files, "a@x", "INBOX", "7", &attachment("3")),
        );
        assert_ne!(old.parent(), new.parent());
        assert_eq!(old.file_name().unwrap(), "a.pdf");
        save(&old, b"old!").unwrap();
        save(&new, b"new!").unwrap();
        assert!(fs::metadata(&old).unwrap().permissions().readonly());
        let file = fs::File::open(&old).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        prune(&files, 4);
        assert!(!old.exists() && !old.parent().unwrap().exists());
        assert_eq!(fs::read(&new).unwrap(), b"new!");
        let _ = fs::remove_dir_all(&files);
    }
}
