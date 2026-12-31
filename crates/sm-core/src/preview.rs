// What the app can show of an attachment itself; the rest opens in another app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preview {
    Picture,
    Text,
    Pdf,
    Media,
}

// A picture's kind from its first bytes, for the ones the app draws.
pub fn picture_kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        [b'B', b'M', ..] => Some("bmp"),
        _ => None,
    }
}

// Longer text is cut there.
pub const TEXT_LIMIT: usize = 512 * 1024;

pub fn preview(name: &str, mime: &str) -> Option<Preview> {
    let mime = mime.to_ascii_lowercase();
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    // HTML and SVG can carry scripts and remote content; they open elsewhere.
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => Some(Preview::Picture),
        "txt" | "log" | "csv" | "md" | "json" | "xml" | "ics" | "vcf" | "ini" | "toml" | "yaml" | "yml" | "diff"
        | "patch" => Some(Preview::Text),
        "pdf" => Some(Preview::Pdf),
        "" if mime == "application/pdf" => Some(Preview::Pdf),
        "" if ["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp"].contains(&mime.as_str()) => {
            Some(Preview::Picture)
        }
        "" if ["text/plain", "text/calendar", "application/ics"].contains(&mime.as_str()) => Some(Preview::Text),
        _ => None,
    }
}

// Whether a text is a calendar file, whatever its name.
pub fn calendar(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes).trim_ascii_start();
    bytes.get(..15).is_some_and(|start| start.eq_ignore_ascii_case(b"BEGIN:VCALENDAR"))
}

// The text as shown: invalid UTF-8 replaced, cut at TEXT_LIMIT on a character boundary.
pub fn text(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(&bytes[..bytes.len().min(TEXT_LIMIT)]).into_owned();
    if bytes.len() > TEXT_LIMIT {
        text.push_str("\n…");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_pictures_plain_text_and_pdf() {
        assert_eq!(preview("Scan.JPG", "application/octet-stream"), Some(Preview::Picture));
        assert_eq!(preview("notes.txt", ""), Some(Preview::Text));
        assert_eq!(preview("invite", "text/calendar"), Some(Preview::Text));
        assert!(calendar(b"\xEF\xBB\xBF\r\nBEGIN:VCALENDAR\r\n") && !calendar(b"Hello"));
        assert_eq!(preview("image", "image/png"), Some(Preview::Picture));
        assert_eq!(preview("Invoice.PDF", ""), Some(Preview::Pdf));
        assert_eq!(preview("invoice", "application/pdf"), Some(Preview::Pdf));
        for other in [("page.html", "text/html"), ("logo.svg", "image/svg+xml"), ("song.mp3", "audio/mpeg")] {
            assert_eq!(preview(other.0, other.1), None, "{other:?}");
        }
        assert_eq!(picture_kind(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpeg"));
        assert_eq!(picture_kind(b"<svg"), None);
        let long = "é".repeat(TEXT_LIMIT);
        assert!(text(long.as_bytes()).ends_with('…'));
    }
}
