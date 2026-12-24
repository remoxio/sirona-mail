// An account's mark: a Lucide icon by name, `logo:` a provider's, `text:` up to three letters,
// `picture:` a PNG kept in the profile's `icons` folder, `mark:` its one-colour SVG there, drawn as a glyph.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::component::Icon;
use gpui_kit::*;

static PICTURES: OnceLock<PathBuf> = OnceLock::new();
static MARKS: Mutex<Option<HashMap<String, Arc<[u8]>>>> = Mutex::new(None);

pub fn keep_pictures_in(folder: PathBuf) {
    let _ = PICTURES.set(folder);
}

pub fn pictures() -> Option<&'static PathBuf> {
    PICTURES.get()
}

pub const MOST_LETTERS: usize = 3;

pub fn letters(icon: &str) -> Option<&str> {
    icon.strip_prefix("text:")
}

pub fn picture(icon: &str) -> Option<PathBuf> {
    Some(pictures()?.join(icon.strip_prefix("picture:")?))
}

pub fn mark(icon: &str) -> Option<PathBuf> {
    Some(pictures()?.join(icon.strip_prefix("mark:")?))
}

// The picture and the mark made from one site icon share their name but for the extension.
pub fn pair(icon: &str) -> Option<(String, String)> {
    let name = icon.strip_prefix("picture:").or_else(|| icon.strip_prefix("mark:"))?;
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    Some((format!("picture:{stem}.png"), format!("mark:{stem}.svg")))
}

// Read once; drawing asks every frame.
fn mark_svg(icon: &str) -> Option<Arc<[u8]>> {
    let mut marks = MARKS.lock().ok()?;
    let marks = marks.get_or_insert_with(HashMap::new);
    if let Some(svg) = marks.get(icon) {
        return Some(svg.clone());
    }
    let svg: Arc<[u8]> = std::fs::read(mark(icon)?).ok()?.into();
    marks.insert(icon.to_string(), svg.clone());
    Some(svg)
}

// Drawn `size` high in the text colour; a picture as it is.
pub fn draw(icon: &str, size: Pixels) -> AnyElement {
    if let Some(path) = picture(icon) {
        return img(path).size(size).rounded(size / 4.).into_any_element();
    }
    if let Some(svg) = mark_svg(icon) {
        return Icon::default().data(&svg).size(size).into_any_element();
    }
    if let Some(letters) = letters(icon) {
        let scale = match letters.chars().count() {
            1 => 1.0,
            2 => 0.8,
            _ => 0.62,
        };
        return div()
            .text_size(size * scale)
            .font_weight(FontWeight::BOLD)
            .line_height(size)
            .child(letters.to_string())
            .into_any_element();
    }
    let path = match icon.strip_prefix("logo:") {
        Some(logo) => format!("logos/{logo}.svg"),
        None => format!("icons/{icon}.svg"),
    };
    Icon::default().path(path).size(size).into_any_element()
}
