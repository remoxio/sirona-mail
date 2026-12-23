// Formatted text for the composer: the text stays plain, styles sit on byte ranges of it.
// Lists are marks in the text itself ("• ", "1. "), quotes are "> " lines.

use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub link: Option<String>,
    // 0xRRGGBB.
    pub color: Option<u32>,
    pub highlight: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Text,
    Highlight,
}

// The swatches offered, as Outlook's: dark enough on white, and light highlights.
pub const TEXT_COLORS: [u32; 8] = [0xC00000, 0xE36C09, 0x00A651, 0x0070C0, 0x002060, 0x7030A0, 0x7F7F7F, 0x000000];
pub const HIGHLIGHTS: [u32; 5] = [0xFFFF00, 0x92D050, 0x00B0F0, 0xFF99CC, 0xFFC000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Underline,
    Strike,
}

impl Style {
    pub fn has(&self, mark: Mark) -> bool {
        match mark {
            Mark::Bold => self.bold,
            Mark::Italic => self.italic,
            Mark::Underline => self.underline,
            Mark::Strike => self.strike,
        }
    }

    pub fn set(&mut self, mark: Mark, on: bool) {
        match mark {
            Mark::Bold => self.bold = on,
            Mark::Italic => self.italic = on,
            Mark::Underline => self.underline = on,
            Mark::Strike => self.strike = on,
        }
    }

    pub fn paint(&self, paint: Paint) -> Option<u32> {
        match paint {
            Paint::Text => self.color,
            Paint::Highlight => self.highlight,
        }
    }

    pub fn set_paint(&mut self, paint: Paint, color: Option<u32>) {
        match paint {
            Paint::Text => self.color = color,
            Paint::Highlight => self.highlight = color,
        }
    }

    fn is_plain(&self) -> bool {
        *self == Style::default()
    }
}

// Sorted, apart, never empty and never plain.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rich {
    spans: Vec<(Range<usize>, Style)>,
}

impl Rich {
    pub fn spans(&self) -> &[(Range<usize>, Style)] {
        &self.spans
    }

    pub fn is_plain(&self) -> bool {
        self.spans.is_empty()
    }

    pub fn style_at(&self, offset: usize) -> Style {
        let found = self.spans.iter().find(|(range, _)| range.contains(&offset));
        found.map(|(_, style)| style.clone()).unwrap_or_default()
    }

    // The style typing at `offset` takes: the one before it, but a link only from inside it.
    pub fn typing_at(&self, offset: usize) -> Style {
        let mut style = if offset == 0 { Style::default() } else { self.style_at(offset - 1) };
        if style.link.is_some() && self.style_at(offset).link != style.link {
            style.link = None;
        }
        style
    }

    fn restyle(&mut self, range: Range<usize>, change: impl Fn(&mut Style)) {
        if range.is_empty() {
            return;
        }
        let mut out = Vec::new();
        let mut at = range.start;
        for (span, style) in std::mem::take(&mut self.spans) {
            if span.end <= range.start || span.start >= range.end {
                out.push((span, style));
                continue;
            }
            if span.start < range.start {
                out.push((span.start..range.start, style.clone()));
            }
            let inner = span.start.max(range.start)..span.end.min(range.end);
            if at < inner.start {
                let mut gap = Style::default();
                change(&mut gap);
                out.push((at..inner.start, gap));
            }
            let mut changed = style.clone();
            change(&mut changed);
            at = inner.end;
            out.push((inner, changed));
            if span.end > range.end {
                out.push((range.end..span.end, style));
            }
        }
        if at < range.end {
            let mut gap = Style::default();
            change(&mut gap);
            out.push((at..range.end, gap));
        }
        out.sort_by_key(|(span, _)| span.start);
        self.spans = merged(out);
    }

    fn all_have(&self, range: &Range<usize>, mark: Mark) -> bool {
        let mut at = range.start;
        for (span, style) in &self.spans {
            if span.end <= at || span.start >= range.end {
                continue;
            }
            if span.start > at || !style.has(mark) {
                return false;
            }
            at = span.end;
        }
        at >= range.end
    }

    // On when any of the range lacks it, as word processors do.
    pub fn toggle(&mut self, range: Range<usize>, mark: Mark) {
        let on = !self.all_have(&range, mark);
        self.restyle(range, |style| style.set(mark, on));
    }

    pub fn set_link(&mut self, range: Range<usize>, link: Option<String>) {
        self.restyle(range, |style| style.link = link.clone());
    }

    pub fn set_paint(&mut self, range: Range<usize>, paint: Paint, color: Option<u32>) {
        self.restyle(range, |style| style.set_paint(paint, color));
    }

    pub fn clear(&mut self, range: Range<usize>) {
        self.restyle(range, |style| *style = Style::default());
    }

    // `removed` of the old text became `inserted` bytes in `style`.
    pub fn replaced(&mut self, removed: Range<usize>, inserted: usize, style: Style) {
        let moved = |at: usize| match at {
            at if at <= removed.start => at,
            at if at >= removed.end => at - removed.len() + inserted,
            _ => removed.start,
        };
        let spans = std::mem::take(&mut self.spans).into_iter();
        self.spans = spans.map(|(span, style)| (moved(span.start)..moved(span.end), style)).collect();
        self.spans.retain(|(span, _)| !span.is_empty());
        self.restyle(removed.start..removed.start + inserted, |kept| *kept = style.clone());
    }

    // Follows an edit made in the text box; `typing` is a style picked with nothing selected.
    pub fn edited(&mut self, old: &str, new: &str, typing: Option<Style>) {
        if old == new {
            return;
        }
        let (start, end_old, end_new) = changed(old, new);
        let style = typing.unwrap_or_else(|| self.typing_at(start));
        self.replaced(start..end_old, end_new - start, style);
    }

    pub fn to_html(&self, text: &str) -> String {
        let mut html = String::from("<html><body>");
        let (mut list, mut quote): (Option<&str>, bool) = (None, false);
        let mut at = 0;
        for line in text.split('\n') {
            let range = at..at + line.len();
            at = range.end + 1;
            let (kind, skip) = match list_mark(line) {
                Some((skip, None)) => (Some("ul"), skip),
                Some((skip, Some(_))) => (Some("ol"), skip),
                None => (None, 0),
            };
            let quoted = kind.is_none() && line.starts_with('>');
            if list != kind {
                if let Some(open) = list {
                    html.push_str(&format!("</{open}>"));
                }
                if let Some(kind) = kind {
                    html.push_str(&format!("<{kind}>"));
                }
                list = kind;
            }
            if quote != quoted {
                html.push_str(if quoted { "<blockquote>" } else { "</blockquote>" });
                quote = quoted;
            }
            let skip = if quoted { if line.starts_with("> ") { 2 } else { 1 } } else { skip };
            let inner = self.inline(text, range.start + skip..range.end);
            match (kind, inner.is_empty()) {
                (Some(_), _) => html.push_str(&format!("<li>{inner}</li>")),
                (None, true) => html.push_str("<div><br></div>"),
                (None, false) => html.push_str(&format!("<div>{inner}</div>")),
            }
        }
        if let Some(open) = list {
            html.push_str(&format!("</{open}>"));
        }
        if quote {
            html.push_str("</blockquote>");
        }
        html.push_str("</body></html>");
        html
    }

    fn inline(&self, text: &str, range: Range<usize>) -> String {
        let mut out = String::new();
        let mut at = range.start;
        let piece = |out: &mut String, part: Range<usize>, style: &Style| {
            if let Some(picture) = style.link.as_deref().filter(|link| link.starts_with("cid:")) {
                let alt = text[part].trim_matches(['[', ']']);
                out.push_str(&format!("<img src=\"{}\" alt=\"{}\">", escape(picture), escape(alt)));
                return;
            }
            let mut open = String::new();
            let mut close = Vec::new();
            if let Some(link) = &style.link {
                open.push_str(&format!("<a href=\"{}\">", escape(link)));
                close.push("</a>");
            }
            let colors = [("color", style.color), ("background-color", style.highlight)];
            let colors: Vec<String> =
                colors.iter().filter_map(|(name, color)| Some(format!("{name}:#{:06x}", (*color)?))).collect();
            if !colors.is_empty() {
                open.push_str(&format!("<span style=\"{}\">", colors.join(";")));
                close.push("</span>");
            }
            for (on, tag) in [(style.bold, "b"), (style.italic, "i"), (style.underline, "u"), (style.strike, "s")] {
                if on {
                    open.push_str(&format!("<{tag}>"));
                    close.push(match tag {
                        "b" => "</b>",
                        "i" => "</i>",
                        "u" => "</u>",
                        _ => "</s>",
                    });
                }
            }
            close.reverse();
            out.push_str(&open);
            out.push_str(&escape(&text[part]));
            out.push_str(&close.concat());
        };
        for (span, style) in &self.spans {
            if span.end <= at || span.start >= range.end {
                continue;
            }
            let start = span.start.max(at);
            if at < start {
                piece(&mut out, at..start, &Style::default());
            }
            let end = span.end.min(range.end);
            piece(&mut out, start..end, style);
            at = end;
        }
        if at < range.end {
            piece(&mut out, at..range.end, &Style::default());
        }
        out
    }
}

fn merged(spans: Vec<(Range<usize>, Style)>) -> Vec<(Range<usize>, Style)> {
    let mut out: Vec<(Range<usize>, Style)> = Vec::new();
    for (span, style) in spans {
        if span.is_empty() || style.is_plain() {
            continue;
        }
        match out.last_mut() {
            Some((last, kept)) if last.end == span.start && *kept == style => last.end = span.end,
            _ => out.push((span, style)),
        }
    }
    out
}

// Where two texts differ: the start, and the end in the old and in the new.
fn changed(old: &str, new: &str) -> (usize, usize, usize) {
    let mut start = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let most = old.len().min(new.len()) - start;
    let mut tail = old.bytes().rev().zip(new.bytes().rev()).take(most).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
        tail -= 1;
    }
    (start, old.len() - tail, new.len() - tail)
}

pub const BULLET: &str = "• ";

// A list line's mark: its length, and the number of a numbered one.
pub fn list_mark(line: &str) -> Option<(usize, Option<u32>)> {
    if line.starts_with(BULLET) {
        return Some((BULLET.len(), None));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let number = line[..digits].parse().ok().filter(|_| digits <= 3)?;
    line[digits..].starts_with(". ").then_some((digits + 2, Some(number)))
}

fn line_at(text: &str, offset: usize) -> Range<usize> {
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |at| offset + at);
    start..end
}

// After a line break typed at `at`: the next item's mark, or an empty item ending the list.
pub fn continue_list(text: &str, at: usize) -> Option<(Range<usize>, String)> {
    let before = line_at(text, at.checked_sub(1)?);
    if text.as_bytes().get(at - 1) != Some(&b'\n') {
        return None;
    }
    let line = &text[before.clone()];
    let (skip, number) = list_mark(line)?;
    // The empty item and the break go; typing goes on below the list.
    if line.len() == skip {
        return Some((before.start..at, String::new()));
    }
    let mark = number.map_or(BULLET.to_string(), |number| format!("{}. ", number + 1));
    Some((at..at, mark))
}

// The edits that turn the lines `range` touches into a list, or back; last line first.
pub fn toggle_list(text: &str, range: Range<usize>, numbered: bool) -> Vec<(Range<usize>, String)> {
    let first = line_at(text, range.start).start;
    let last = line_at(text, range.end.max(range.start)).end;
    let lines: Vec<(usize, &str)> = text[first..last]
        .split('\n')
        .scan(first, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some((start, line))
        })
        .collect();
    let same = |line: &str| list_mark(line).is_some_and(|(_, number)| number.is_some() == numbered);
    let off = lines.iter().all(|(_, line)| same(line));
    let mut edits: Vec<(Range<usize>, String)> = lines
        .iter()
        .enumerate()
        .map(|(index, (start, line))| {
            let old = list_mark(line).map_or(0, |(skip, _)| skip);
            let mark = match (off, numbered) {
                (true, _) => String::new(),
                (false, true) => format!("{}. ", index + 1),
                (false, false) => BULLET.to_string(),
            };
            (*start..start + old, mark)
        })
        .collect();
    edits.reverse();
    edits
}

// HTML only when something is formatted, listed or quoted; plain mail stays plain.
pub fn html_for(text: &str, rich: &Rich) -> Option<String> {
    let marked = text.lines().any(|line| list_mark(line).is_some() || line.starts_with('>'));
    (!rich.is_plain() || marked).then(|| rich.to_html(text))
}

// Undo brings an earlier text back exactly: its formatting comes back with it.
#[derive(Default)]
pub struct History(std::collections::VecDeque<(String, Rich)>);

impl History {
    pub fn edited(&mut self, rich: &mut Rich, old: &str, new: &str, typing: Option<Style>) {
        match self.0.iter().rev().find(|(text, _)| text == new) {
            Some((_, earlier)) => *rich = earlier.clone(),
            None => rich.edited(old, new, typing),
        }
    }

    // After every change, formatting alone included.
    pub fn keep(&mut self, text: &str, rich: &Rich) {
        if self.0.back().is_some_and(|(last, _)| last == text) {
            self.0.pop_back();
        }
        self.0.push_back((text.to_string(), rich.clone()));
        if self.0.len() > 200 {
            self.0.pop_front();
        }
    }
}

// A picture's Content-ID: its file name in characters a URL keeps.
pub fn picture_id(name: &str) -> String {
    name.chars()
        .map(|letter| if letter.is_ascii_alphanumeric() || ".-_".contains(letter) { letter } else { '_' })
        .collect()
}

// The text and link that show a picture in place.
pub fn picture(name: &str) -> (String, String) {
    (format!("[{name}]"), format!("cid:{}", picture_id(name)))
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

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unescape(text: &str) -> String {
    let named = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&nbsp;", "\u{a0}"), ("&amp;", "&")];
    named.iter().fold(text.to_string(), |text, (from, to)| text.replace(from, to))
}

// Back from `to_html`, for a draft opened again; other tags only give their text.
pub fn from_html(html: &str) -> (String, Rich) {
    let (mut text, mut rich) = (String::new(), Rich::default());
    let (mut style, mut counts) = (Style::default(), [0usize; 4]);
    let (mut numbers, mut quote): (Vec<Option<u32>>, bool) = (Vec::new(), false);
    let mut painted: Vec<(Option<u32>, Option<u32>)> = Vec::new();
    let body = html.find("<body").and_then(|at| html[at..].find('>').map(|end| at + end + 1)).unwrap_or(0);
    let mut rest = &html[body..];
    let line_end = |text: &mut String| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
    };
    while !rest.is_empty() {
        let (words, tag) = match rest.find('<') {
            Some(at) => {
                let end = rest[at..].find('>').map_or(rest.len(), |end| at + end + 1);
                let tag = &rest[at + 1..end.saturating_sub(1).max(at + 1)];
                let words = &rest[..at];
                rest = &rest[end..];
                (words, Some(tag))
            }
            None => (std::mem::take(&mut rest), None),
        };
        let words = unescape(&words.replace(['\n', '\r'], ""));
        if !words.is_empty() {
            if quote && (text.is_empty() || text.ends_with('\n')) {
                text.push_str("> ");
            }
            let start = text.len();
            text.push_str(&words);
            rich.restyle(start..text.len(), |kept| *kept = style.clone());
        }
        let Some(tag) = tag else { break };
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_lowercase();
        if !closing && matches!(name.as_str(), "style" | "script" | "title") {
            let end = rest.to_ascii_lowercase().find(&format!("</{name}")).unwrap_or(rest.len());
            rest = &rest[end..];
            continue;
        }
        let mark = match name.as_str() {
            "b" | "strong" => Some(0),
            "i" | "em" => Some(1),
            "u" => Some(2),
            "s" | "strike" | "del" => Some(3),
            _ => None,
        };
        if let Some(mark) = mark {
            counts[mark] = if closing { counts[mark].saturating_sub(1) } else { counts[mark] + 1 };
            (style.bold, style.italic, style.underline, style.strike) =
                (counts[0] > 0, counts[1] > 0, counts[2] > 0, counts[3] > 0);
            continue;
        }
        match (name.as_str(), closing) {
            ("a", false) => style.link = attribute(tag, "href").map(|link| unescape(&link)),
            ("a", true) => style.link = None,
            ("span", false) => {
                painted.push((style.color, style.highlight));
                let css = attribute(tag, "style").unwrap_or_default().to_ascii_lowercase();
                for rule in css.split(';') {
                    let Some((name, value)) = rule.split_once(':') else { continue };
                    let hex = value.trim().strip_prefix('#').filter(|hex| hex.len() == 6);
                    let Some(color) = hex.and_then(|hex| u32::from_str_radix(hex, 16).ok()) else { continue };
                    match name.trim() {
                        "color" => style.color = Some(color),
                        "background-color" | "background" => style.highlight = Some(color),
                        _ => {}
                    }
                }
            }
            ("span", true) => (style.color, style.highlight) = painted.pop().unwrap_or_default(),
            ("br", _) => text.push('\n'),
            ("img", false) => {
                if let Some(src) = attribute(tag, "src").filter(|src| src.starts_with("cid:")) {
                    let start = text.len();
                    text.push_str(&format!("[{}]", unescape(&attribute(tag, "alt").unwrap_or_default())));
                    rich.restyle(start..text.len(), |kept| kept.link = Some(unescape(&src)));
                }
            }
            ("div" | "p", true) => line_end(&mut text),
            ("ul", false) => numbers.push(None),
            ("ol", false) => numbers.push(Some(0)),
            ("ul" | "ol", true) => {
                numbers.pop();
            }
            ("li", false) => {
                line_end(&mut text);
                match numbers.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        text.push_str(&format!("{number}. "));
                    }
                    _ => text.push_str(BULLET),
                }
            }
            ("li", true) => line_end(&mut text),
            ("blockquote", closing) => {
                line_end(&mut text);
                quote = !closing;
            }
            _ => {}
        }
    }
    let trimmed = text.trim_end_matches('\n').len();
    text.truncate(trimmed);
    rich.spans.retain_mut(|(span, _)| {
        span.end = span.end.min(trimmed);
        span.start < span.end
    });
    (text, rich)
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let at = tag.find(&format!("{name}="))? + name.len() + 1;
    let value = &tag[at..];
    let quote = value.chars().next().filter(|first| *first == '"' || *first == '\'')?;
    value[1..].split(quote).next().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> Style {
        Style { bold: true, ..Style::default() }
    }

    #[test]
    fn paints_text_and_reads_it_back() {
        let mut rich = Rich::default();
        rich.set_paint(0..3, Paint::Text, Some(0xC00000));
        rich.set_paint(2..6, Paint::Highlight, Some(0xFFFF00));
        let html = rich.to_html("red yellow");
        assert!(html.contains("<span style=\"color:#c00000\">re</span>"), "{html}");
        assert!(html.contains("<span style=\"color:#c00000;background-color:#ffff00\">d</span>"), "{html}");
        assert_eq!(from_html(&html), ("red yellow".to_string(), rich.clone()));
        rich.set_paint(0..10, Paint::Text, None);
        assert_eq!(rich.spans(), &[(2..6, Style { highlight: Some(0xFFFF00), ..Style::default() })]);
    }

    #[test]
    fn toggles_and_follows_typing() {
        let mut rich = Rich::default();
        rich.toggle(0..5, Mark::Bold);
        assert_eq!(rich.spans(), &[(0..5, bold())]);
        rich.edited("hello world", "hello, world", None);
        assert_eq!(rich.spans(), &[(0..6, bold())]);
        rich.edited("hello, world", "ahello, world", None);
        assert_eq!(rich.spans(), &[(1..7, bold())]);
        rich.toggle(2..4, Mark::Bold);
        assert_eq!(rich.spans(), &[(1..2, bold()), (4..7, bold())]);
        rich.toggle(1..7, Mark::Bold);
        assert_eq!(rich.spans(), &[(1..7, bold())]);
        rich.edited("ahello, world", "aworld", None);
        assert!(rich.is_plain());
    }

    #[test]
    fn typing_after_a_link_is_plain() {
        let mut rich = Rich::default();
        rich.set_link(0..4, Some("https://x.org".into()));
        rich.edited("site", "site!", None);
        assert_eq!(rich.spans().len(), 1);
        assert_eq!(rich.spans()[0].0, 0..4);
        rich.edited("site!", "sitte!", None);
        assert_eq!(rich.spans()[0].0, 0..5);
    }

    #[test]
    fn keeps_to_characters() {
        let mut rich = Rich::default();
        rich.toggle(0..2, Mark::Italic);
        rich.edited("áé", "áxé", Some(bold()));
        assert_eq!(rich.spans()[1], (2..3, bold()));
    }

    #[test]
    fn continues_and_ends_lists() {
        assert_eq!(continue_list("• milk\n", 9), Some((9..9, BULLET.to_string())));
        assert_eq!(continue_list("9. tea\n", 7), Some((7..7, "10. ".to_string())));
        assert_eq!(continue_list("a\n• \n", 7), Some((2..7, String::new())));
        assert_eq!(continue_list("plain\n", 6), None);
        let edits = toggle_list("a\nb", 0..3, false);
        assert_eq!(edits, vec![(2..2, BULLET.to_string()), (0..0, BULLET.to_string())]);
        assert_eq!(toggle_list("1. a\n2. b", 0..9, true), vec![(5..8, String::new()), (0..3, String::new())]);
    }

    #[test]
    fn goes_to_html_and_back() {
        let text = "Hi <you> & all\n\n• one\n• two\n1. first\n> quoted\nsee site";
        let mut rich = Rich::default();
        rich.toggle(0..2, Mark::Bold);
        rich.toggle(1..2, Mark::Italic);
        let link = text.len() - 4..text.len();
        rich.set_link(link, Some("https://x.org/?a=1&b=2".into()));
        let html = rich.to_html(text);
        for part in [
            "<div><b>H</b><b><i>i</i></b> &lt;you&gt; &amp; all</div><div><br></div>",
            "<ul><li>one</li><li>two</li></ul><ol><li>first</li></ol>",
            "<blockquote><div>quoted</div></blockquote>",
            "<a href=\"https://x.org/?a=1&amp;b=2\">site</a>",
        ] {
            assert!(html.contains(part), "{html}");
        }
        assert_eq!(from_html(&html), (text.to_string(), rich.clone()));
        assert_eq!(html_for(text, &rich), Some(html));
        assert_eq!(html_for("plain", &Rich::default()), None);
        assert!(html_for("Hi\n\nAda wrote:\n> hello", &Rich::default()).is_some());
        let other = "<html><head><style>p{}</style></head><body><style>b{}</style><p>One</p><p>Two</p></body></html>";
        assert_eq!(from_html(other).0, "One\nTwo");
    }

    #[test]
    fn undo_brings_formatting_back() {
        let (mut rich, mut history) = (Rich::default(), History::default());
        history.keep("", &rich);
        history.edited(&mut rich, "", "bold", None);
        rich.toggle(0..4, Mark::Bold);
        history.keep("bold", &rich);
        history.edited(&mut rich, "bold", "", None);
        history.keep("", &rich);
        history.edited(&mut rich, "", "bold", None);
        assert!(rich.style_at(0).bold);
    }

    #[test]
    fn shows_pictures_in_place() {
        let (shown, link) = picture("my logo.png");
        let text = format!("See {shown}");
        let mut rich = Rich::default();
        rich.set_link(4..text.len(), Some(link));
        let html = html_for(&text, &rich).unwrap();
        assert!(html.contains("<img src=\"cid:my_logo.png\" alt=\"my logo.png\">"), "{html}");
        assert!(shows(Some(&html), "my logo.png") && !shows(Some(&html), "other.png"));
        assert_eq!(from_html(&html), (text, rich));
    }

    #[test]
    fn makes_links() {
        assert_eq!(link_target("ada@x.org").as_deref(), Some("mailto:ada@x.org"));
        assert_eq!(link_target("x.org/a").as_deref(), Some("https://x.org/a"));
        assert_eq!(link_target(" http://x.org ").as_deref(), Some("http://x.org"));
        assert_eq!(link_target("  "), None);
    }
}
