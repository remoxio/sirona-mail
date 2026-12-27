// Starting with the system: the freedesktop autostart entry.
use std::io;
use std::path::Path;

const FILE: &str = "sironamail.desktop";

// Quoted as the Desktop Entry spec asks.
pub fn entry(exe: &Path) -> String {
    let exe = exe.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('`', "\\`").replace('$', "\\$");
    format!(
        "[Desktop Entry]\nType=Application\nName=Sirona Mail\nExec=\"{exe}\"\nIcon=sironamail\nX-GNOME-Autostart-enabled=true\n"
    )
}

// `dir` is the user's autostart folder, `~/.config/autostart` on Linux.
pub fn set(dir: &Path, exe: &Path, on: bool) -> io::Result<()> {
    let file = dir.join(FILE);
    match on {
        true => std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&file, entry(exe))),
        false if file.exists() => std::fs::remove_file(file),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_removes_the_entry() {
        let dir = std::env::temp_dir().join(format!("sm-autostart-{}", std::process::id()));
        set(&dir, Path::new("/opt/Sirona Mail/sironamail"), true).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("Exec=\"/opt/Sirona Mail/sironamail\"\n"), "{text}");
        set(&dir, Path::new("/x"), false).unwrap();
        assert!(!dir.join(FILE).exists());
        set(&dir, Path::new("/x"), false).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
