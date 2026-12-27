// remoxio-shared's file viewer: PDFium and mpv found, its words in the app's language.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use file_viewer::{Hooks, media, pdf};
use sm_core::preview::Preview;

static CACHE: OnceLock<PathBuf> = OnceLock::new();

pub fn init(cache: PathBuf) {
    let _ = CACHE.set(cache);
    file_viewer::set_hooks(Hooks {
        bundled,
        read_json: |_| Ok(serde_json::Value::Null),
        write_json: |_, _| Ok(()),
        cache_dir: || CACHE.get().cloned(),
    });
    relabel();
}

pub fn relabel() {
    file_viewer::l10n::set_language(sm_core::l10n::language());
}

// Shipped in `<dir>/` beside the program, else fetched into vendor/; mpv also the system's.
fn bundled(dir: &str, name: &Path) -> PathBuf {
    let exe = std::env::current_exe().ok().and_then(|exe| exe.canonicalize().ok());
    let shipped = exe.as_deref().and_then(Path::parent).map(|beside| beside.join(dir).join(name));
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let fetched = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor").join(dir).join(platform).join(name);
    let system = (dir == "mpv").then(|| system_library(name)).flatten();
    [shipped, Some(fetched.clone()), system].into_iter().flatten().find(|path| path.exists()).unwrap_or(fetched)
}

fn system_library(name: &Path) -> Option<PathBuf> {
    let dirs =
        ["/usr/lib64", "/usr/lib", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/opt/homebrew/lib"];
    dirs.iter().map(|dir| Path::new(dir).join(name)).find(|path| path.exists())
}

// What the attachment is shown as here, PDF and media only when their libraries are there.
pub fn preview(name: &str, mime: &str) -> Option<Preview> {
    match sm_core::preview::preview(name, mime) {
        Some(Preview::Pdf) if !pdf::available() => None,
        None if media::is_media(Path::new(name)) && media::available() => Some(Preview::Media),
        kind => kind,
    }
}
