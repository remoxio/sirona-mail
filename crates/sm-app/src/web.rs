// What the pages in Chromium share: the reader's, the composer's and the one that prints.
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, Entity, Global, Hsla};
use gpui_web::{Pictures, WebView};
use serde::Deserialize;

// Chromium's own files.
pub struct Folder(pub PathBuf);

impl Global for Folder {}

pub fn open(html: &str, pictures: Pictures, cx: &mut App) -> Option<Entity<WebView>> {
    let folder = cx.global::<Folder>().0.clone();
    WebView::open(html, &folder, pictures, cx)
}

pub fn no_pictures() -> Pictures {
    Arc::new(|_: &str| None)
}

// A picture from the web, with its type.
pub fn picture(url: &str) -> Option<(String, Vec<u8>)> {
    let bytes = sm_pictures::picture(url)?;
    let kind = image::guess_format(&bytes).map_or("image/svg+xml", |format| format.to_mime_type());
    Some((kind.to_string(), bytes))
}

pub fn css(color: Hsla) -> String {
    let color = color.to_rgb();
    let part = |part: f32| (part * 255.).round() as u8;
    format!("rgb({},{},{})", part(color.r), part(color.g), part(color.b))
}

// What the formatting buttons show.
#[derive(Clone, Default, PartialEq, Deserialize)]
pub struct Caret {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub bullets: bool,
    pub numbers: bool,
    pub link: Option<String>,
    pub selected: String,
}

// What the editor's page tells.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum EditorReport {
    Caret(Caret),
    Body {
        html: String,
        text: String,
        // Put there by the app, not written.
        #[serde(default)]
        settled: bool,
        #[serde(default)]
        asked: bool,
    },
    Words {
        check: u64,
        lines: Vec<String>,
    },
}

// A script's call with its values as JSON.
macro_rules! call {
    ($name:literal $(, $value:expr)*) => {{
        let values: &[String] = &[$(serde_json::json!($value).to_string()),*];
        format!(concat!("sirona.", $name, "({})"), values.join(","))
    }};
}
pub(crate) use call;

#[cfg(test)]
mod tests {
    #[test]
    fn calls_with_json() {
        assert_eq!(call!("exec", "bold"), "sirona.exec(\"bold\")");
        assert_eq!(call!("theme", true, "a\"b"), "sirona.theme(true,\"a\\\"b\")");
        assert_eq!(call!("read"), "sirona.read()");
    }
}
