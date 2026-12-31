// The composer's formatting around the editor: fonts, colours, links, pictures, and the HTML that goes out.

use serde::{Deserialize, Serialize};

// The whole message's font, as a text box draws one: a name of FONTS and a size in points; none is the reader's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Font {
    pub family: Option<String>,
    pub size: Option<u32>,
}

// Outlook's and Gmail's usual fonts, each with what a computer without it shows instead.
pub const FONTS: [(&str, &str); 9] = [
    ("Aptos", "Aptos, Calibri, Carlito, Arial, sans-serif"),
    ("Arial", "Arial, Helvetica, 'Liberation Sans', sans-serif"),
    ("Calibri", "Calibri, Carlito, Arial, sans-serif"),
    ("Cambria", "Cambria, Caladea, Georgia, serif"),
    ("Courier New", "'Courier New', Courier, 'Liberation Mono', monospace"),
    ("Georgia", "Georgia, serif"),
    ("Tahoma", "Tahoma, Verdana, sans-serif"),
    ("Times New Roman", "'Times New Roman', Times, 'Liberation Serif', serif"),
    ("Verdana", "Verdana, Geneva, sans-serif"),
];
pub const SIZES: [u32; 9] = [8, 9, 10, 11, 12, 14, 16, 18, 24];

impl Font {
    pub fn is_reader(&self) -> bool {
        self.family.is_none() && self.size.is_none()
    }

    pub fn css(&self) -> String {
        let family = self.family.as_deref().and_then(|name| FONTS.iter().find(|(known, _)| *known == name));
        let family = family.map(|(_, stack)| format!("font-family:{stack}"));
        let size = self.size.map(|size| format!("font-size:{size}pt"));
        family.into_iter().chain(size).collect::<Vec<_>>().join(";")
    }
}

// What a message's own font is on, so that a draft's is known again.
const WRAPPER: &str = "<body><div class=\"message\" style=\"";

// The font `message_html` wrapped its message in.
pub fn font_of(html: &str) -> Font {
    let Some(css) = html.split_once(WRAPPER).and_then(|(_, rest)| rest.split_once('"')).map(|(css, _)| css) else {
        return Font::default();
    };
    let css = unescape(css);
    let mut font = Font::default();
    for rule in css.split(';') {
        match rule.split_once(':') {
            Some(("font-family", stack)) => {
                font.family = FONTS.iter().find(|(_, known)| *known == stack).map(|(name, _)| name.to_string())
            }
            Some(("font-size", size)) => font.size = size.strip_suffix("pt").and_then(|size| size.parse().ok()),
            _ => {}
        }
    }
    font
}

pub const TEXT_COLORS: [u32; 8] = [0xC00000, 0xE36C09, 0x00A651, 0x0070C0, 0x002060, 0x7030A0, 0x7F7F7F, 0x000000];
pub const HIGHLIGHTS: [u32; 5] = [0xFFFF00, 0x92D050, 0x00B0F0, 0xFF99CC, 0xFFC000];

// Plain text as the editor's lines.
pub fn paragraphs(text: &str) -> String {
    text.split('\n')
        .map(|line| match line.is_empty() {
            true => "<div><br></div>".to_string(),
            false => format!("<div>{}</div>", escape(line)),
        })
        .collect()
}

// The "-- " mail programs know a signature by.
const MARK: &str = "<div class=\"mark\">-- </div>";

const ORIGINAL: &str = "<div class=\"original\">";

// A quoted original of plain text, which a signature goes above.
pub fn original(text: &str) -> String {
    format!("{ORIGINAL}{}</div>", paragraphs(text))
}

// Marked, so that another can take its place.
pub fn signature(html: &str) -> String {
    match html.is_empty() {
        true => String::new(),
        false => format!("<div class=\"signature\">{MARK}{html}</div>"),
    }
}

// The editor's HTML as a message: its styles in the head, wrapped in its font; None when nothing but text was written.
pub fn message_html(fragment: &str, font: &Font) -> Option<String> {
    let text = [MARK, ORIGINAL, "<div>", "<div class=\"signature\">", "</div>", "<br>"];
    let plain = text.iter().fold(fragment.to_string(), |html, tag| html.replace(tag, ""));
    if !plain.contains('<') && font.is_reader() {
        return None;
    }
    let (styles, body) = match fragment.strip_prefix("<style>").and_then(|rest| rest.split_once("</style>")) {
        Some((styles, body)) => (format!("<head><style>{styles}</style></head>"), body),
        None => (String::new(), fragment),
    };
    Some(match font.is_reader() {
        true => format!("<html>{styles}<body>{body}</body></html>"),
        false => format!("<html>{styles}{WRAPPER}{}\">{body}</div></body></html>", escape(&font.css())),
    })
}

// A message written here back in the editor: without the font wrapper, which `font_of` reads.
pub fn unwrapped(html: &str) -> String {
    let Some((before, rest)) =
        html.split_once(WRAPPER).and_then(|(before, rest)| Some((before, rest.split_once("\">")?.1)))
    else {
        return html.to_string();
    };
    match rest.rfind("</div></body>") {
        Some(end) => format!("{before}<body>{}{}", &rest[..end], &rest[end + 6..]),
        None => format!("{before}<body>{rest}"),
    }
}

// Pictures written into the HTML itself, which Gmail and Outlook don't show, as files sent with the message:
// each one's name and content once, and the HTML pointing at them.
pub fn pictures_out(html: &str) -> (String, Vec<(String, Vec<u8>)>) {
    const START: &str = "\"data:image/";
    let (mut out, mut rest) = (String::new(), html);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(at) = rest.find(START) {
        let (before, found) = rest.split_at(at);
        out.push_str(before);
        let end = found[1..].find('"').map_or(found.len(), |end| end + 2);
        let (whole, after) = found.split_at(end);
        rest = after;
        let picture = whole[START.len()..].trim_end_matches('"').split_once(";base64,").and_then(|(kind, data)| {
            let bytes = mail_parser::decoders::base64::base64_decode(data.as_bytes())?;
            let kind = kind.split(['+', ';']).next().filter(|kind| kind.chars().all(|c| c.is_ascii_alphanumeric()))?;
            let mut hasher = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(&bytes, &mut hasher);
            Some((format!("image-{:x}.{kind}", std::hash::Hasher::finish(&hasher)), bytes))
        });
        match picture {
            Some((name, bytes)) => {
                out.push_str(&format!("\"{}\"", picture_src(&name)));
                if files.iter().all(|(known, _)| *known != name) {
                    files.push((name, bytes));
                }
            }
            None => out.push_str(whole),
        }
    }
    (out + rest, files)
}

// A picture written into the HTML itself.
pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

// A picture's Content-ID: its file name in characters a URL keeps.
pub fn picture_id(name: &str) -> String {
    name.chars()
        .map(|letter| if letter.is_ascii_alphanumeric() || ".-_".contains(letter) { letter } else { '_' })
        .collect()
}

// Where the HTML finds a picture sent with the message.
pub fn picture_src(name: &str) -> String {
    format!("cid:{}", picture_id(name))
}

// Whether the HTML shows the file in place, not as an attachment.
pub fn shows(html: Option<&str>, name: &str) -> bool {
    html.is_some_and(|html| html.contains(&format!("\"cid:{}\"", picture_id(name))))
}

// What a typed link points at: an address gets mailto:, a bare host https://.
pub fn link_target(typed: &str) -> Option<String> {
    let typed = typed.trim();
    match typed {
        "" => None,
        _ if typed.contains("://") || typed.starts_with("mailto:") => Some(typed.to_string()),
        _ if typed.contains('@') && !typed.contains('/') => Some(format!("mailto:{typed}")),
        _ => Some(format!("https://{typed}")),
    }
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub(crate) fn unescape(text: &str) -> String {
    let named = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&nbsp;", "\u{a0}")];
    let text = named.iter().fold(text.to_string(), |text, (from, to)| text.replace(from, to));
    // Numbered ones (&#39;, &#x2019;), then &amp; last so that "&amp;lt;" stays "&lt;".
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("&#") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|end| *end <= 10);
        let digits = end.map(|end| &rest[2..end]);
        let code = digits.and_then(|digits| match digits.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => digits.parse().ok(),
        });
        match (end, code.and_then(char::from_u32)) {
            (Some(end), Some(letter)) => {
                out.push(letter);
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_stays_plain_and_the_font_wraps_the_rest() {
        let text = paragraphs("hi\n") + &signature("<div>Ada</div>");
        assert_eq!(message_html(&text, &Font::default()), None);
        let styled = message_html("<style>.q p{color:red}</style><div><b>hi</b></div>", &Font::default()).unwrap();
        assert_eq!(styled, "<html><head><style>.q p{color:red}</style></head><body><div><b>hi</b></div></body></html>");
        let font = Font { family: Some("Courier New".into()), size: Some(14) };
        let html = message_html("<div>plain</div>", &font).unwrap();
        let css = "style=\"font-family:'Courier New', Courier, 'Liberation Mono', monospace;font-size:14pt\">";
        assert!(html.contains(css), "{html}");
        assert_eq!(font_of(&html), font);
        assert_eq!(unwrapped(&html), "<html><body><div>plain</div></body></html>");
        // Someone's own styled line is not the wrapper.
        let own = "<html><body><div style=\"font-size:9pt\">x</div></body></html>";
        assert_eq!((font_of(own), unwrapped(own).as_str()), (Font::default(), own));
    }

    #[test]
    fn text_becomes_lines() {
        assert_eq!(paragraphs("a<b\n\nc"), "<div>a&lt;b</div><div><br></div><div>c</div>");
    }

    #[test]
    fn pictures_in_the_html_go_along_as_files() {
        let html =
            "<img src=\"data:image/png;base64,aGk=\"><img src=\"data:image/png;base64,aGk=\"><i>\"data:image/x\"</i>";
        let (html, files) = pictures_out(html);
        assert_eq!((files.len(), files[0].1.as_slice()), (1, b"hi".as_slice()));
        assert!(shows(Some(&html), &files[0].0) && html.ends_with("<i>\"data:image/x\"</i>"), "{html}");
    }

    #[test]
    fn shows_pictures_in_place() {
        let html = format!("<p><img src=\"{}\"></p>", picture_src("my logo.png"));
        assert!(shows(Some(&html), "my logo.png") && !shows(Some(&html), "other.png"));
    }

    #[test]
    fn makes_links() {
        assert_eq!(link_target("ada@x.org").as_deref(), Some("mailto:ada@x.org"));
        assert_eq!(link_target("x.org/a").as_deref(), Some("https://x.org/a"));
        assert_eq!(link_target(" http://x.org ").as_deref(), Some("http://x.org"));
        assert_eq!(link_target("  "), None);
    }
}
