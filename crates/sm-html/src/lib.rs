use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyrender::render_to_buffer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{BaseDocument, DocumentConfig, Node, NodeId, QualName, UserAgentStylesheet, local_name, ns};
use blitz_html::HtmlDocument;
use blitz_paint::paint_scene;
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request, Url};
use blitz_traits::shell::{ColorScheme, Viewport};
use parley::PositionedLayoutItem;
use sha2::{Digest, Sha256};
use style::computed_values::border_collapse::T as BorderCollapse;
use style::values::computed::{Display, Size};

const MAX_HEIGHT: f32 = 30_000.;
const MIN_ZOOM: f32 = 0.4;
const MAX_TILE: u32 = 4096;
const MAX_DOWNLOAD: u64 = 10 * 1024 * 1024;
const FETCH_ROUNDS: usize = 3;
const PARALLEL: usize = 16;
const FIRST_PAINT: Duration = Duration::from_millis(150);
const MAX_CACHE: usize = 128 * 1024 * 1024;
const MAX_DISK: u64 = 512 * 1024 * 1024;
// Deeper trees overflow the stack in style and layout.
const MAX_DEPTH: usize = 256;

pub struct Options {
    pub width: f32,
    pub scale: f32,
    pub dark: bool,
    pub remote: bool,
    // The reader's zoom: the mail is laid out in `width / zoom` and drawn that much larger.
    pub zoom: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub url: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub start: usize,
    pub end: usize,
}

#[derive(Default)]
pub struct Text {
    pub text: String,
    pub glyphs: Vec<Glyph>,
}

impl Text {
    fn nearest(&self, x: f32, y: f32) -> Option<(usize, &Glyph)> {
        let gap = |from: f32, size: f32, at: f32| (from - at).max(at - from - size).max(0.);
        let distance = |glyph: &Glyph| (gap(glyph.y, glyph.height, y), gap(glyph.x, glyph.width, x));
        self.glyphs.iter().enumerate().min_by(|(_, a), (_, b)| {
            let (a, b) = (distance(a), distance(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        })
    }

    pub fn caret(&self, x: f32, y: f32) -> usize {
        self.nearest(x, y).map_or(0, |(index, glyph)| index + usize::from(x > glyph.x + glyph.width / 2.))
    }

    // Word under the point, as for double click.
    pub fn word(&self, x: f32, y: f32) -> (usize, usize) {
        let Some((at, _)) = self.nearest(x, y) else { return (0, 0) };
        let kind = |glyph: &Glyph| {
            let text = self.text.get(glyph.start..glyph.end).unwrap_or_default();
            match () {
                _ if text.chars().all(|c| c.is_alphanumeric() || c == '_') => 1,
                _ if text.chars().all(char::is_whitespace) => 2,
                _ => 0,
            }
        };
        let wanted = kind(&self.glyphs[at]);
        if wanted == 0 {
            return (at, at + 1);
        }
        // Stay within one text run.
        let joined =
            |a: &Glyph, b: &Glyph| (a.end == b.start || b.end == a.start) && kind(a) == wanted && kind(b) == wanted;
        let (mut from, mut to) = (at, at + 1);
        while from > 0 && joined(&self.glyphs[from - 1], &self.glyphs[from]) {
            from -= 1;
        }
        while to < self.glyphs.len() && joined(&self.glyphs[to - 1], &self.glyphs[to]) {
            to += 1;
        }
        (from, to)
    }

    fn range(&self, from: usize, to: usize) -> &[Glyph] {
        let end = from.max(to).min(self.glyphs.len());
        &self.glyphs[from.min(to).min(end)..end]
    }

    pub fn selected(&self, from: usize, to: usize) -> String {
        let glyphs = self.range(from, to);
        let start = glyphs.iter().map(|glyph| glyph.start).min().unwrap_or(0);
        let end = glyphs.iter().map(|glyph| glyph.end).max().unwrap_or(0);
        self.text.get(start..end).unwrap_or_default().replace('\u{FFFC}', "")
    }

    pub fn marks(&self, from: usize, to: usize) -> Vec<Glyph> {
        let mut marks: Vec<Glyph> = Vec::new();
        for glyph in self.range(from, to) {
            match marks.last_mut() {
                Some(mark)
                    if mark.y == glyph.y
                        && mark.height == glyph.height
                        && (mark.x..=mark.x + mark.width + glyph.height).contains(&glyph.x) =>
                {
                    mark.width = mark.width.max(glyph.x + glyph.width - mark.x);
                }
                _ => marks.push(glyph.clone()),
            }
        }
        marks
    }
}

pub struct Tile {
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct Page {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub tiles: Vec<Tile>,
    pub links: Vec<Link>,
    pub text: Text,
    pub blocked: bool,
    pub loading: Option<u64>,
    // Below 1 when the mail was shrunk to fit the width.
    pub fit: f32,
}

type Pending = Vec<(Url, Box<dyn NetHandler>)>;

#[derive(Default)]
struct Fetcher {
    remote: bool,
    blocked: AtomicBool,
    pending: Mutex<Pending>,
}

// Like Gmail: no web fonts.
fn web_font(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    matches!(url.host_str(), Some("fonts.googleapis.com" | "fonts.gstatic.com" | "use.typekit.net"))
        || [".woff", ".woff2", ".ttf", ".otf", ".eot"].iter().any(|extension| path.ends_with(extension))
}

// A font list ending in a font this computer lacks falls back to serif here, but browsers ask
// the system for a like one: so lists without a generic family get the likely one.
fn with_generic_fonts(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let (mut out, mut from) = (String::with_capacity(html.len() + 256), 0);
    let mut search = 0;
    while let Some(at) = lower[search..].find("font-family").map(|at| search + at) {
        search = at + 11;
        let rest = &lower[search..];
        let Some(colon) = rest.find(|c: char| !c.is_ascii_whitespace()).filter(|&i| rest[i..].starts_with(':')) else {
            continue;
        };
        let start = search + colon + 1;
        let (names, end) = font_names(&lower[start..]);
        let generic = ["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui", "emoji", "math"];
        let keyword = ["inherit", "initial", "unset", "revert", "revert-layer"];
        let skip = names.is_empty()
            || names.iter().any(|name| generic.contains(&name.as_str()) || keyword.contains(&name.as_str()))
            || names.iter().any(|name| name.starts_with("ui-") || name.starts_with("var(") || name.starts_with("-"));
        if skip {
            continue;
        }
        let like = |words: &[&str]| names.iter().any(|name| words.iter().any(|word| name.contains(word)));
        let family = match () {
            _ if like(&["mono", "courier", "consolas", "menlo", "monaco"]) => "monospace",
            _ if like(&["sans", "arial", "helvetica", "verdana", "tahoma", "segoe", "roboto"]) => "sans-serif",
            _ if like(&["serif", "times", "georgia", "garamond", "palatino", "cambria", "baskerville", "book"]) => {
                "serif"
            }
            _ => "sans-serif",
        };
        out.push_str(&html[from..start + end]);
        out.push_str(", ");
        out.push_str(family);
        from = start + end;
        search = from;
    }
    out.push_str(&html[from..]);
    out
}

// The names of a font-family value, lowercased and unquoted, and where the last one ends.
fn font_names(value: &str) -> (Vec<String>, usize) {
    let (bytes, mut names, mut at, mut end) = (value.as_bytes(), Vec::new(), 0, 0);
    loop {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let name = match bytes.get(at) {
            Some(&quote @ (b'"' | b'\'')) => {
                let Some(close) = value[at + 1..].find(quote as char) else { return (Vec::new(), 0) };
                let name = &value[at + 1..at + 1 + close];
                at += close + 2;
                name.trim()
            }
            Some(c) if c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_' => {
                let length = value[at..].find([',', ';', '}', '"', '\'', '<', '>', '!', '\n']);
                let length = length.unwrap_or(value.len() - at);
                let name = value[at..at + length].trim_end();
                at += name.len();
                name
            }
            _ => return (names, end),
        };
        names.push(name.to_string());
        end = at;
        while bytes.get(at).is_some_and(|c| *c == b' ' || *c == b'\t') {
            at += 1;
        }
        if bytes.get(at) != Some(&b',') {
            return (names, end);
        }
        at += 1;
    }
}

// Like Gmail: drop <link>.
fn without_links(html: &str) -> String {
    let (lower, mut kept, mut from) = (html.to_ascii_lowercase(), String::with_capacity(html.len()), 0);
    while let Some(at) = lower[from..].find("<link").map(|at| from + at) {
        let next = lower.as_bytes().get(at + 5).copied();
        let end = match next {
            Some(b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>') => match lower[at..].find('>') {
                Some(end) => Some(at + end + 1),
                // No '>' left, so no later <link closes either.
                None => break,
            },
            _ => None,
        };
        kept.push_str(&html[from..at]);
        match end {
            Some(end) => from = end,
            None => {
                kept.push_str("<link");
                from = at + 5;
            }
        }
    }
    kept.push_str(&html[from..]);
    kept
}

impl NetProvider for Fetcher {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url;
        if web_font(&url) {
            return handler.bytes(url.to_string(), Bytes::new());
        }
        match url.scheme() {
            "data" => {
                let body = data_url::DataUrl::process(url.as_str()).ok().and_then(|data| data.decode_to_vec().ok());
                handler.bytes(url.to_string(), Bytes::from(body.map(|(bytes, _)| bytes).unwrap_or_default()));
            }
            "cid" => handler.bytes(url.to_string(), Bytes::new()),
            "http" | "https" if self.remote => {
                self.pending.lock().unwrap_or_else(PoisonError::into_inner).push((url, handler));
            }
            _ => {
                self.blocked.store(true, Ordering::Relaxed);
                handler.bytes(url.to_string(), Bytes::new());
            }
        }
    }
}

#[derive(Default)]
struct Cache {
    done: HashMap<String, Bytes>,
    loading: HashSet<String>,
    queue: VecDeque<String>,
    workers: usize,
    size: usize,
    arrived: u64,
}

static CACHE: LazyLock<(Mutex<Cache>, Condvar)> = LazyLock::new(Default::default);
static CLIENT: LazyLock<Option<reqwest::blocking::Client>> = LazyLock::new(|| {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Mozilla/5.0")
        .referer(false)
        .build()
        .ok()
});

static DISK: OnceLock<PathBuf> = OnceLock::new();

pub fn keep_pictures_in(dir: PathBuf) {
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

fn from_disk(url: &str) -> Option<Bytes> {
    let file = picture_file(DISK.get()?, url);
    let bytes = std::fs::read(&file).ok()?;
    let _ = std::fs::File::options().write(true).open(&file).and_then(|opened| opened.set_modified(SystemTime::now()));
    Some(Bytes::from(bytes))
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

fn cache() -> MutexGuard<'static, Cache> {
    CACHE.0.lock().unwrap_or_else(PoisonError::into_inner)
}

fn download(url: &str) -> Option<Vec<u8>> {
    let response = CLIENT.as_ref()?.get(url).send().ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    response.take(MAX_DOWNLOAD).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn work() {
    loop {
        let Some(url) = cache().queue.pop_front() else {
            cache().workers -= 1;
            return;
        };
        let fetched = from_disk(&url).or_else(|| {
            let bytes = download(&url)?;
            to_disk(&url, &bytes);
            Some(Bytes::from(bytes))
        });
        let bytes = fetched.unwrap_or_default();
        let mut cache = cache();
        cache.loading.remove(&url);
        cache.size += bytes.len();
        if cache.size > MAX_CACHE {
            // shortcut: clears all past the limit; LRU if it thrashes.
            cache.done.clear();
            cache.size = bytes.len();
        }
        cache.done.insert(url, bytes);
        cache.arrived += 1;
        CACHE.1.notify_all();
    }
}

fn fetch_all(pending: Pending, deadline: Instant) -> Option<u64> {
    let urls: Vec<String> = pending.iter().map(|(url, _)| url.to_string()).collect();
    let mut cache = cache();
    for url in &urls {
        if !cache.done.contains_key(url) && cache.loading.insert(url.clone()) {
            cache.queue.push_back(url.clone());
        }
    }
    while cache.workers < PARALLEL.min(cache.queue.len()) {
        cache.workers += 1;
        std::thread::spawn(work);
    }
    let timeout = deadline.saturating_duration_since(Instant::now());
    let (cache, _) = CACHE
        .1
        .wait_timeout_while(cache, timeout, |cache| urls.iter().any(|url| !cache.done.contains_key(url)))
        .unwrap_or_else(PoisonError::into_inner);
    let found: Vec<Option<Bytes>> = urls.iter().map(|url| cache.done.get(url).cloned()).collect();
    let arrived = cache.arrived;
    drop(cache);
    let missing = found.iter().any(Option::is_none).then_some(arrived);
    for ((url, handler), bytes) in pending.into_iter().zip(found) {
        handler.bytes(url.to_string(), bytes.unwrap_or_default());
    }
    missing
}

// One web picture, blocking: from memory, the disk cache or the web; for the composer's quotes.
pub fn picture(url: &str) -> Option<Vec<u8>> {
    if let Some(bytes) = cache().done.get(url).filter(|bytes| !bytes.is_empty()) {
        return Some(bytes.to_vec());
    }
    let bytes = from_disk(url).map(|bytes| bytes.to_vec()).or_else(|| {
        let bytes = download(url)?;
        to_disk(url, &bytes);
        Some(bytes)
    })?;
    (!bytes.is_empty()).then_some(bytes)
}

pub fn wait_for_pictures(drawn: u64, timeout: Duration) {
    let cache = cache();
    let _ = CACHE.1.wait_timeout_while(cache, timeout, |cache| cache.arrived == drawn);
}

fn links(document: &BaseDocument, zoom: f32) -> Vec<Link> {
    document
        .tree()
        .iter()
        .filter(|(_, node)| node.element_data().is_some_and(|element| element.name.local == local_name!("a")))
        .filter_map(|(id, node)| {
            let url = node.attr(local_name!("href"))?.trim();
            let wanted = ["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme));
            let rect = document.get_client_bounding_rect(id)?;
            (wanted && rect.width > 0. && rect.height > 0.).then(|| Link {
                x: rect.x as f32 * zoom,
                y: rect.y as f32 * zoom,
                width: rect.width as f32 * zoom,
                height: rect.height as f32 * zoom,
                url: url.to_string(),
                text: node.text_content(),
            })
        })
        .collect()
}

fn inline_text(document: &BaseDocument, node: &Node, zoom: f32, out: &mut Text) {
    let Some(inline) = node.element_data().and_then(|element| element.inline_layout_data.as_ref()) else { return };
    let Some(rect) = document.get_client_bounding_rect(node.id).filter(|rect| rect.width > 0. && rect.height > 0.)
    else {
        return;
    };
    let edges = node.final_layout();
    let left = rect.x as f32 + edges.border.left + edges.padding.left;
    let top = rect.y as f32 + edges.border.top + edges.padding.top + inline.block_offset;
    let (scale, base) = (inline.layout.scale(), out.text.len() + usize::from(!out.text.is_empty()));
    let mut glyphs = Vec::new();
    for line in inline.layout.lines() {
        let metrics = line.metrics();
        let y = (top + metrics.block_min_coord / scale) * zoom;
        let height = (metrics.block_max_coord - metrics.block_min_coord) / scale * zoom;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else { continue };
            let mut x = left + run.offset() / scale;
            let start = glyphs.len();
            for cluster in run.run().visual_clusters() {
                let (width, range) = (cluster.advance() / scale, cluster.text_range());
                if width > 0. {
                    let (start, end) = (base + range.start, base + range.end);
                    glyphs.push(Glyph { x: x * zoom, y, width: width * zoom, height, start, end });
                }
                x += width;
            }
            if run.run().is_rtl() {
                glyphs[start..].reverse();
            }
        }
    }
    if !glyphs.is_empty() {
        if !out.text.is_empty() {
            out.text.push('\n');
        }
        out.text.push_str(&inline.text);
        out.glyphs.extend(glyphs);
    }
}

fn text(document: &BaseDocument, zoom: f32) -> Text {
    let mut text = Text::default();
    let mut stack = vec![document.root_element().id];
    while let Some(id) = stack.pop() {
        let Some(node) = document.get_node(id) else { continue };
        if let Some(children) = node.layout_children.borrow().as_ref() {
            stack.extend(children.iter().rev());
        }
        if node.flags.is_inline_root() {
            inline_text(document, node, zoom, &mut text);
        }
    }
    text
}

pub fn plain(text: &str, font: &str, color: &str, background: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<html style=\"background:{background}\"><body style=\"margin:12px 24px;color:{color};font:14px/20px '{font}',sans-serif;white-space:pre-wrap;overflow-wrap:anywhere\">{text}</body></html>"
    )
}

fn pixels(value: &str, base: f32) -> Option<String> {
    let (number, rest) = value.trim().split_once('%')?;
    let number: f32 = number.trim().parse().ok()?;
    Some(format!("{}px{rest}", number * base / 100.))
}

fn cell_style(style: &str, width: Option<&str>, base: f32) -> Option<String> {
    let sized = ["width", "padding", "padding-top", "padding-bottom", "padding-left", "padding-right"];
    let (mut changed, mut percent_width) = (false, false);
    let mut declarations: Vec<String> = style
        .split(';')
        .map(|declaration| {
            let Some((name, value)) = declaration.split_once(':') else { return declaration.to_string() };
            if !sized.contains(&name.trim().to_ascii_lowercase().as_str()) || !value.contains('%') {
                return declaration.to_string();
            }
            let fixed: Vec<String> =
                value.split_whitespace().map(|part| pixels(part, base).unwrap_or_else(|| part.to_string())).collect();
            changed = true;
            percent_width |= name.trim().eq_ignore_ascii_case("width");
            format!("{}:{}", name.trim(), fixed.join(" "))
        })
        .collect();
    let styled_width = style.split(';').any(|declaration| declaration.trim_start().starts_with("width"));
    if let Some(width) = width.filter(|_| !styled_width).and_then(|width| pixels(width, base)) {
        declarations.push(format!("width:{width}"));
        changed = true;
        percent_width = true;
    }
    // A column's share of the table holds its padding too, as browsers lay it out.
    if percent_width {
        declarations.push("box-sizing:border-box".into());
    }
    changed.then(|| declarations.join(";"))
}

fn table_width(document: &BaseDocument, cell: NodeId) -> Option<f32> {
    let mut node = document.get_node(cell)?;
    loop {
        node = document.get_node(node.parent?)?;
        if node.element_data().is_some_and(|element| element.name.local == local_name!("table")) {
            return document.get_client_bounding_rect(node.id).map(|rect| rect.width as f32);
        }
    }
}

fn fix_cell_percentages(document: &mut BaseDocument) -> bool {
    let changes: Vec<(NodeId, String)> = document
        .tree()
        .iter()
        .filter(|(_, node)| node.element_data().is_some_and(|element| matches!(&*element.name.local, "td" | "th")))
        .filter_map(|(id, node)| {
            // A spanning cell's width lands on its first column alone and squeezes the others to nothing.
            if node.attr(local_name!("colspan")).is_some_and(|span| span.trim() != "1") {
                return None;
            }
            let style = node.attr(local_name!("style")).unwrap_or_default();
            let width = node.attr(local_name!("width"));
            if !style.contains('%') && !width.is_some_and(|width| width.contains('%')) {
                return None;
            }
            Some((id, cell_style(style, width, table_width(document, id)?)?))
        })
        .collect();
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
    !changes.is_empty()
}

// Blitz skips the align attribute's centring of a table, which browsers do with auto margins.
fn center_tables(document: &mut BaseDocument) {
    let changes: Vec<(NodeId, String)> = document
        .tree()
        .iter()
        .filter(|(_, node)| node.element_data().is_some_and(|element| element.name.local == local_name!("table")))
        .filter(|(_, node)| {
            node.attr(local_name!("align")).is_some_and(|align| align.trim().eq_ignore_ascii_case("center"))
        })
        .map(|(id, node)| {
            (id, format!("margin-left:auto;margin-right:auto;{}", node.attr(local_name!("style")).unwrap_or_default()))
        })
        .collect();
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
}

// A row's `border-top`/`border-bottom` shorthands as inset shadows for its cells.
// shortcut: shorthands only, side borders and longhands on rows are rare in mail.
fn row_shadow(style: &str) -> Option<String> {
    let shadows: Vec<String> = style
        .split(';')
        .filter_map(|declaration| {
            let (name, value) = declaration.split_once(':')?;
            let sign = match name.trim().to_ascii_lowercase().as_str() {
                "border-top" => "",
                "border-bottom" => "-",
                _ => return None,
            };
            let (mut width, mut color, mut depth) = ("1px", Vec::new(), 0);
            for part in value.split_whitespace() {
                // Inside rgb(…) and the like every part is the colour's.
                let inside = depth > 0;
                depth += part.matches('(').count() as i32 - part.matches(')').count() as i32;
                if inside || depth > 0 {
                    color.push(part);
                    continue;
                }
                match part.to_ascii_lowercase().as_str() {
                    "none" | "hidden" => return None,
                    "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset" => {}
                    "thin" => width = "1px",
                    "medium" => width = "3px",
                    "thick" => width = "5px",
                    _ if part.starts_with(|c: char| c.is_ascii_digit() || c == '.') => width = part,
                    _ => color.push(part),
                }
            }
            let color = if color.is_empty() { "currentcolor".to_string() } else { color.join(" ") };
            Some(format!("inset 0 {sign}{width} 0 {color}"))
        })
        .collect();
    (!shadows.is_empty()).then(|| shadows.join(","))
}

// Blitz skips a row's borders, which collapsed tables draw. Cell borders would turn into
// Blitz's uniform gutters between all rows, so they are painted as shadows instead.
fn row_borders(document: &mut BaseDocument) -> bool {
    let mut changes: Vec<(NodeId, String)> = Vec::new();
    for (_, row) in document.tree().iter() {
        if !row.element_data().is_some_and(|element| element.name.local == local_name!("tr")) {
            continue;
        }
        let collapsed = row
            .primary_styles()
            .is_some_and(|style| style.get_inherited_table().border_collapse == BorderCollapse::Collapse);
        let Some(shadow) = row_shadow(row.attr(local_name!("style")).unwrap_or_default()).filter(|_| collapsed) else {
            continue;
        };
        for &cell in &row.children {
            let Some(node) = document.get_node(cell) else { continue };
            if node.element_data().is_some_and(|element| matches!(&*element.name.local, "td" | "th")) {
                let style = node.attr(local_name!("style")).unwrap_or_default();
                changes.push((cell, format!("{style};box-shadow:{shadow}")));
            }
        }
    }
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
    !changes.is_empty()
}

// Blitz holds a cell to its pixel width, browsers shrink an auto-width table to fit its container.
fn fit_wide_cells(document: &mut BaseDocument) -> bool {
    // The width the cell's table may take; none when the table's own width is set, as browsers keep that.
    let room = |document: &BaseDocument, cell: &Node| {
        let (mut node, mut own_table) = (cell, true);
        loop {
            node = document.get_node(node.parent?)?;
            let element = node.element_data()?;
            if own_table && element.name.local == local_name!("table") {
                own_table = false;
                if !node.primary_styles()?.get_position().width.is_auto() {
                    return None;
                }
            }
            if !matches!(&*element.name.local, "table" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th") {
                return Some(node.final_layout().content_box_width());
            }
        }
    };
    let changes: Vec<(NodeId, String)> = document
        .tree()
        .iter()
        .filter(|(_, node)| node.element_data().is_some_and(|element| matches!(&*element.name.local, "td" | "th")))
        .filter_map(|(id, node)| {
            let width = match &node.primary_styles()?.get_position().width {
                Size::LengthPercentage(length) => length.0.to_length()?.px(),
                _ => return None,
            };
            let room = room(document, node).filter(|room| *room > 0.)?;
            (width > room + 1.).then(|| {
                let style = node.attr(local_name!("style")).unwrap_or_default();
                (id, format!("{style};width:{room}px !important;box-sizing:border-box"))
            })
        })
        .collect();
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
    !changes.is_empty()
}

// Blitz lays out cells only where both the row and the cell say so; browsers make up what is missing.
// Divs with `display: table-cell` (HubSpot's columns) go side by side; a row's child of another display
// (`<td style="display:flex">`) stays a cell.
fn loose_cells(document: &mut BaseDocument) -> bool {
    let display = |node: &Node| node.primary_styles().map(|style| style.get_box().display);
    let mut changes: Vec<(NodeId, String)> = Vec::new();
    for (id, node) in document.tree().iter() {
        if node.element_data().is_none() {
            continue;
        }
        let cells: Vec<&Node> = node
            .children
            .iter()
            .filter_map(|child| document.get_node(*child))
            .filter(|child| child.element_data().is_some())
            .collect();
        if display(node) == Some(Display::TableRow) {
            let odd = cells.iter().filter(|cell| !matches!(display(cell), Some(Display::TableCell | Display::None)));
            for cell in odd {
                let style = cell.attr(local_name!("style")).unwrap_or_default();
                changes.push((cell.id, format!("{style};display:table-cell !important")));
                // A flex box's children are blocks, with no gap under a picture's baseline.
                if matches!(display(cell), Some(Display::Flex | Display::InlineFlex)) {
                    let items: Vec<&Node> = cell
                        .children
                        .iter()
                        .filter_map(|child| document.get_node(*child))
                        .filter(|child| child.is_element())
                        .collect();
                    let shown =
                        if items.len() == 1 { "display:block" } else { "display:inline-block;vertical-align:top" };
                    for item in items {
                        let style = item.attr(local_name!("style")).unwrap_or_default();
                        changes.push((item.id, format!("{style};{shown}")));
                    }
                }
            }
            continue;
        }
        if cells.is_empty() || !cells.iter().all(|cell| display(cell) == Some(Display::TableCell)) {
            continue;
        }
        let style = node.attr(local_name!("style")).unwrap_or_default();
        changes.push((id, format!("{style};display:flex !important;flex-wrap:nowrap")));
        for cell in cells {
            let auto = cell.primary_styles().is_some_and(|style| style.get_position().width.is_auto());
            let flex = if auto { "1 1 auto" } else { "0 1 auto" };
            let style = cell.attr(local_name!("style")).unwrap_or_default();
            changes.push((cell.id, format!("{style};display:block !important;flex:{flex}")));
        }
    }
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
    !changes.is_empty()
}

// A cell's pixel width is a preference in browsers: cells shrink when a row overflows its table's room.
// Blitz keeps them fixed and widens the table, so they are scaled down here.
fn fit_rows(document: &mut BaseDocument) -> bool {
    let name = |node: &Node| node.element_data().map(|element| element.name.local.to_string()).unwrap_or_default();
    let width = |node: &Node| match &node.primary_styles()?.get_position().width {
        Size::LengthPercentage(length) => match length.0.to_length() {
            Some(px) => Some(Ok(px.px())),
            None => length.0.to_percentage().map(|share| Err(share.0)),
        },
        _ => None,
    };
    let max_width = |node: &Node| match &node.primary_styles()?.get_position().max_width {
        style::values::computed::MaxSize::LengthPercentage(length) => length.0.to_length().map(|px| px.px()),
        _ => None,
    };
    let children = |node: &Node| -> Vec<NodeId> {
        node.children.iter().copied().filter(|child| document.get_node(*child).is_some_and(Node::is_element)).collect()
    };
    // What the layout would give the table if its cells gave in, and whether that passes through a cell.
    let room = |table: &Node| -> Option<(f32, bool)> {
        let share = match width(table) {
            Some(Ok(px)) => return Some((px, false)),
            Some(Err(share)) => share,
            None => 1.,
        };
        let (mut node, mut boxes, mut in_cell) = (table, 0., false);
        loop {
            node = document.get_node(node.parent?)?;
            if let Some(most) = max_width(node) {
                return Some(((most - boxes) * share, in_cell));
            }
            match name(node).as_str() {
                "td" | "th" | "table" => {
                    if let Some(Ok(px)) = width(node) {
                        return Some(((px - boxes) * share, true));
                    }
                    if name(node) != "table" {
                        let layout = node.final_layout();
                        boxes += layout.padding.left + layout.padding.right + layout.border.left + layout.border.right;
                        in_cell = true;
                    }
                }
                "tr" | "tbody" | "thead" | "tfoot" => {}
                _ => return Some(((node.final_layout().content_box_width() - boxes) * share, in_cell)),
            }
        }
    };
    let mut changes: Vec<(NodeId, String)> = Vec::new();
    for (_, table) in document.tree().iter().filter(|(_, node)| name(node) == "table") {
        let Some((room, in_cell)) = room(table).filter(|(room, _)| *room > 0.) else { continue };
        // Blitz takes a percentage inside a cell from the wrong box, past the cells' padding.
        if in_cell && matches!(width(table), Some(Err(_))) && room < table.final_layout().size.width - 1. {
            let style = table.attr(local_name!("style")).unwrap_or_default();
            changes.push((table.id, format!("{style};width:{room}px !important")));
        }
        let rows: Vec<NodeId> = children(table)
            .into_iter()
            .flat_map(|child| match document.get_node(child).map(name).as_deref() {
                Some("tr") => vec![child],
                Some("tbody" | "thead" | "tfoot") => document.get_node(child).map(children).unwrap_or_default(),
                _ => Vec::new(),
            })
            .collect();
        let mut factor: f32 = 1.;
        let mut fixed: Vec<(NodeId, f32)> = Vec::new();
        for row in rows.iter().filter_map(|row| document.get_node(*row)) {
            let (mut widths, mut boxes) = (0., 0.);
            for cell in children(row).into_iter().filter_map(|cell| document.get_node(cell)) {
                let Some(Ok(px)) = width(cell) else { continue };
                let layout = cell.final_layout();
                boxes += layout.padding.left + layout.padding.right + layout.border.left + layout.border.right;
                widths += px;
                fixed.push((cell.id, px));
            }
            if widths > 0. && widths + boxes > room + 1. {
                factor = factor.min(((room - boxes) / widths).max(0.1));
            }
        }
        if factor < 1. {
            for (id, px) in fixed {
                let style = document.get_node(id).and_then(|cell| cell.attr(local_name!("style"))).unwrap_or_default();
                changes.push((id, format!("{style};width:{}px !important", px * factor)));
            }
        }
    }
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
    !changes.is_empty()
}

// Browsers never make a column narrower than what its cells can't break (`width="1%" nowrap` labels);
// Blitz holds a cell to its set width and lets the next one draw over it.
// Kept only while the page still fits `room`: a wide block a browser would shrink must not stretch the mail.
fn fit_cells_to_content(document: &mut BaseDocument, room: f32) {
    let before = natural_width(document);
    let cell = |node: &Node| node.element_data().is_some_and(|element| matches!(&*element.name.local, "td" | "th"));
    // The table and column a cell is in; spanning cells are left alone.
    let column = |node: &Node| -> Option<(NodeId, usize)> {
        if node.attr(local_name!("colspan")).is_some_and(|span| span.trim() != "1") {
            return None;
        }
        let row = document.get_node(node.parent?)?;
        let at = row
            .children
            .iter()
            .filter_map(|id| document.get_node(*id))
            .filter(|node| cell(node))
            .position(|sibling| sibling.id == node.id)?;
        let mut table = row;
        while table.element_data()?.name.local != local_name!("table") {
            table = document.get_node(table.parent?)?;
        }
        Some((table.id, at))
    };
    let mut cells: Vec<(NodeId, (NodeId, usize))> = Vec::new();
    let mut widest: std::collections::HashMap<(NodeId, usize), f32> = std::collections::HashMap::new();
    for (id, node) in document.tree().iter().filter(|(_, node)| cell(node)) {
        let Some(key) = column(node) else { continue };
        let layout = node.final_layout();
        // Its overflow covers at least its own box; past it, the content runs out.
        let right = layout.scrollable_overflow_rect.right();
        if right > layout.size.width + 1. {
            let most = widest.entry(key).or_default();
            *most = most.max((right + layout.padding.right + layout.border.right).ceil());
        }
        cells.push((id, key));
    }
    let changes: Vec<(NodeId, String, String)> = cells
        .into_iter()
        .filter_map(|(id, key)| {
            let width = widest.get(&key)?;
            let style = document.get_node(id)?.attr(local_name!("style")).unwrap_or_default();
            Some((id, style.to_string(), format!("{style};width:{width}px !important;box-sizing:border-box")))
        })
        .collect();
    if changes.is_empty() {
        return;
    }
    let attribute = QualName::new(None, ns!(), local_name!("style"));
    let mut mutator = document.mutate();
    for (id, _, style) in &changes {
        mutator.set_attribute(*id, attribute.clone(), style);
    }
    drop(mutator);
    document.resolve(0.);
    if natural_width(document) > before.max(room) + 1. {
        let mut mutator = document.mutate();
        for (id, style, _) in &changes {
            mutator.set_attribute(*id, attribute.clone(), style);
        }
        drop(mutator);
        document.resolve(0.);
    }
}

// Blitz keeps a cell's or table's height fixed, but in HTML it is a minimum the content grows past.
fn fix_cell_heights(document: &mut BaseDocument) -> bool {
    let changes: Vec<(NodeId, String)> = document
        .tree()
        .iter()
        .filter(|(_, node)| {
            node.element_data().is_some_and(|element| matches!(&*element.name.local, "td" | "th" | "table"))
        })
        .filter_map(|(id, node)| {
            let height = match &node.primary_styles()?.get_position().height {
                Size::LengthPercentage(length) => length.0.to_length()?.px(),
                _ => return None,
            };
            let style = node.attr(local_name!("style")).unwrap_or_default();
            Some((id, format!("{style};height:auto !important;min-height:{height}px !important")))
        })
        .collect();
    let mut mutator = document.mutate();
    for (id, style) in &changes {
        mutator.set_attribute(*id, QualName::new(None, ns!(), local_name!("style")), style);
    }
    !changes.is_empty()
}

fn natural_width(document: &BaseDocument) -> f32 {
    document
        .tree()
        .iter()
        .filter(|(_, node)| node.is_element())
        .filter_map(|(id, _)| document.get_client_bounding_rect(id))
        .map(|rect| (rect.x + rect.width) as f32)
        .fold(0., f32::max)
}

pub fn wants_dark(html: &str, dark: bool) -> bool {
    dark && html.contains("prefers-color-scheme")
}

// Without recursion: (too deep, all text in order).
fn depth_and_text(document: &BaseDocument) -> (bool, String) {
    let (mut stack, mut deep, mut text) = (vec![(document.root_node().id, 0)], false, String::new());
    while let Some((id, depth)) = stack.pop() {
        let Some(node) = document.get_node(id) else { continue };
        deep |= depth > MAX_DEPTH;
        if let Some(data) = node.text_data() {
            text.push_str(&data.content);
        }
        stack.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
    }
    (deep, text)
}

pub fn render(html: &str, options: &Options) -> Page {
    let dark = wants_dark(html, options.dark);
    let (scheme, background, color) =
        if dark { (ColorScheme::Dark, "#1f1f1f", "#e8e8e8") } else { (ColorScheme::Light, "#ffffff", "#000000") };
    let fetcher = Arc::new(Fetcher { remote: options.remote, ..Fetcher::default() });
    // Gmail's default mail font.
    let page_colors =
        format!("html {{ background: {background}; color: {color}; font: 13px/1.5 Arial, Helvetica, sans-serif; }}");
    let config = DocumentConfig {
        ua_stylesheets: vec![UserAgentStylesheet::default_sheet(), UserAgentStylesheet::parse(&page_colors)],
        net_provider: Some(fetcher.clone()),
        ..DocumentConfig::default()
    };
    // Keeps blitz from parsing XHTML as XML.
    let mut document = HtmlDocument::from_html(&format!("<!---->{}", without_links(&with_generic_fonts(html))), config);
    if let (true, text) = depth_and_text(&document) {
        return render(&plain(&text, "Arial", color, background), options);
    }
    let width = (options.width * options.scale).round().max(1.) as u32;
    let viewport = |zoom: f32, height: f32| {
        Viewport::new(width, (height * options.scale * zoom).ceil() as u32, options.scale * zoom, scheme)
    };
    let user = options.zoom.clamp(0.25, 4.);
    center_tables(&mut document);
    document.set_viewport(viewport(user, 600.));
    document.resolve(0.);
    if loose_cells(&mut document) {
        document.resolve(0.);
    }
    let (deadline, mut loading) = (Instant::now() + FIRST_PAINT, None);
    for _ in 0..FETCH_ROUNDS {
        let pending = mem::take(&mut *fetcher.pending.lock().unwrap_or_else(PoisonError::into_inner));
        if pending.is_empty() {
            break;
        }
        loading = loading.or(fetch_all(pending, deadline));
        document.resolve(0.);
    }
    if row_borders(&mut document) | fit_wide_cells(&mut document) | fit_rows(&mut document) {
        document.resolve(0.);
    }
    fit_cells_to_content(&mut document, options.width / user);
    let (natural, room) = (natural_width(&document), options.width / user);
    let fit = if natural > room + 1. { (room / natural).max(MIN_ZOOM) } else { 1. };
    let zoom = user * fit;
    if fit < 1. {
        document.set_viewport(viewport(zoom, 600.));
        document.resolve(0.);
    }
    if fix_cell_percentages(&mut document) {
        document.resolve(0.);
        fit_cells_to_content(&mut document, options.width / zoom);
    }
    if fix_cell_heights(&mut document) {
        document.resolve(0.);
    }
    let root = document.root_element();
    let content = root.final_layout().size.height.max(root.scroll_height()).clamp(1., MAX_HEIGHT);
    document.set_viewport(viewport(zoom, content));
    document.resolve(0.);
    let height = (content * options.scale * zoom).ceil() as u32;
    let links = links(&document, zoom);
    let text = text(&document, zoom);
    let scale = f64::from(options.scale * zoom);
    let tiles = (0..height)
        .step_by(MAX_TILE as usize)
        .map(|top| {
            let rows = MAX_TILE.min(height - top);
            document.set_viewport_scroll(blitz_dom::Point { x: 0., y: f64::from(top) / scale });
            let rgba = render_to_buffer::<VelloCpuImageRenderer, _>(
                |scene| paint_scene(scene, &mut document, scale, width, rows, 0, 0),
                width,
                rows,
            );
            Tile { height: rows, rgba }
        })
        .collect();
    let blocked = fetcher.blocked.load(Ordering::Relaxed);
    Page { width, height, scale: options.scale, tiles, links, text, blocked, loading, fit }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOT: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";

    fn pixel(page: &Page, x: u32, y: u32) -> [u8; 4] {
        let tile = &page.tiles[0];
        let at = ((y * page.width + x) * 4) as usize;
        [tile.rgba[at], tile.rgba[at + 1], tile.rgba[at + 2], tile.rgba[at + 3]]
    }

    #[test]
    fn draws_the_page_and_finds_links() {
        let html = format!(
            r#"<html><body style="margin:0">
            <a href="https://example.com/offer" style="display:block;margin:10px;width:120px;height:30px;background:#0000ff">Offer</a>
            <img src="https://tracker.example/pixel.gif" width="1" height="1"><img src="{DOT}" width="20" height="20">
            <p style="height:2000px">Hi Roland,</p><a href="javascript:alert(1)">bad</a></body></html>"#
        );
        let page = render(&html, &Options { width: 400., scale: 2., dark: true, remote: false, zoom: 1. });
        assert_eq!(page.width, 800);
        assert!(page.height >= 4000, "the whole page is drawn: {}", page.height);
        assert_eq!(page.tiles.iter().map(|tile| tile.height).sum::<u32>(), page.height);
        assert_eq!(page.tiles[0].height, MAX_TILE);
        assert!(page.blocked);
        assert_eq!(
            page.links,
            [Link {
                x: 10.,
                y: 10.,
                width: 120.,
                height: 30.,
                url: "https://example.com/offer".into(),
                text: "Offer".into()
            }]
        );
        assert_eq!(pixel(&page, 2, 2), [255, 255, 255, 255]);
        assert_eq!(pixel(&page, 60, 60), [0, 0, 255, 255]);
    }

    #[test]
    fn shrinks_wide_mail_to_fit() {
        let html = r#"<body style="margin:0"><a href="https://example.com" style="display:block;width:800px;height:40px;background:#00f">x</a>
            <div style="width:800px;height:400px"></div></body>"#;
        let page = render(html, &Options { width: 400., scale: 2., dark: false, remote: false, zoom: 1. });
        assert_eq!(page.width, 800);
        assert_eq!(page.height, 440);
        assert_eq!(
            page.links[0],
            Link { x: 0., y: 0., width: 400., height: 20., url: "https://example.com".into(), text: "x".into() }
        );
        assert_eq!(pixel(&page, 790, 30), [0, 0, 255, 255]);
        let glyph = &page.text.glyphs[0];
        assert_eq!(page.text.selected(0, 1), "x");
        assert!(glyph.x < 1. && glyph.height > 5. && glyph.height < 12., "{glyph:?}");
    }

    #[test]
    fn finds_the_text_to_select_and_copy() {
        let html = r#"<body style="margin:0;font:20px/30px sans-serif">
            <p style="margin:0;padding:10px 20px">Hello <b>world</b><br>again</p>
            <div style="display:none">hidden</div><div style="max-height:0;overflow:hidden">preheader</div>
            <p style="margin:0">Second</p></body>"#;
        let page = render(html, &Options { width: 400., scale: 2., dark: false, remote: false, zoom: 1. });
        let text = &page.text;
        let first = &text.glyphs[0];
        assert!(
            (first.x - 20.).abs() < 1. && (first.y - 10.).abs() < 1. && (first.height - 30.).abs() < 1.,
            "{first:?}"
        );
        assert_eq!(text.selected(text.glyphs.len(), 0), "Hello world\nagain\nSecond");
        assert_eq!(text.caret(first.x + first.width * 0.9, 15.), 1);
        assert_eq!(text.selected(text.caret(0., 0.), text.caret(399., 20.)), "Hello world");
        assert_eq!(text.selected(text.caret(0., 45.), text.caret(0., 999.)), "again");
        let word = |x: f32, y: f32| {
            let (from, to) = text.word(x, y);
            text.selected(from, to)
        };
        let world = &text.glyphs[8];
        assert_eq!(word(world.x + 1., world.y + 1.), "world", "across the bold tag, not into the next line");
        assert_eq!(word(first.x + 1., first.y + 1.), "Hello");
        assert_eq!(word(0., 999.), "Second", "not joined to the paragraph before");
        let marks = text.marks(0, text.glyphs.len());
        assert_eq!(marks.len(), 3);
        assert!((marks[0].x - 20.).abs() < 1. && marks[0].width > 80. && marks[2].y > marks[1].y, "{marks:?}");

        let plain = render(
            &plain("a < b & c\n\nnext", "sans-serif", "#eee", "#123456"),
            &Options { width: 400., scale: 1., dark: true, remote: false, zoom: 1. },
        );
        assert_eq!(plain.text.selected(0, plain.text.glyphs.len()), "a < b & c\n\nnext");
        assert_eq!(pixel(&plain, 1, 1), [0x12, 0x34, 0x56, 255]);
    }

    #[test]
    fn a_narrow_label_column_takes_its_text_and_the_values_line_up() {
        let html = r#"<body style="margin:0"><table style="width:100%">
            <tr><td width="1%" nowrap><b>Incident ID</b></td><td><a href="https://example.com/1">9</a></td></tr>
            <tr><td width="1%" nowrap><b>Incident name</b></td><td><a href="https://example.com/2">Suspicious</a></td></tr>
            </table></body>"#;
        let page = render(html, &Options { width: 600., scale: 1., dark: false, remote: false, zoom: 1. });
        let [first, second] = [&page.links[0], &page.links[1]];
        assert!(first.x > 80. && (first.x - second.x).abs() < 1. && first.x < 200., "{:?}", page.links);
    }

    #[test]
    fn sizes_percentage_spacer_cells_like_a_browser() {
        let html = r#"<body style="margin:0"><div style="max-width:600px"><table style="width:100%" cellpadding="0" cellspacing="0"><tr>
            <td style="width:0.01%;padding-bottom:70%;"></td>
            <td style="background:#0000ff;padding:auto"><div style="padding:24px">logo</div></td>
            <td style="width:0.01%;padding-bottom:70% !important;"></td></tr></table></div><p>after</p></body>"#;
        let page = render(html, &Options { width: 600., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 300, 400), [0, 0, 255, 255]);
        assert_eq!(pixel(&page, 300, 430), [255, 255, 255, 255]);
        assert_eq!(
            cell_style("width:0.01%;padding:2% 10px", Some("50%"), 600.).as_deref(),
            Some("width:0.06px;padding:12px 10px;box-sizing:border-box")
        );
        assert_eq!(cell_style("color:red", Some("120"), 600.), None);
    }

    #[test]
    fn puts_loose_table_cells_side_by_side() {
        let html = r#"<html><body style="margin:0"><div style="width:600px">
            <div style="display:table-cell;width:200px;height:50px;background:#ff0000"></div>
            <div style="display:table-cell;width:400px;height:50px;background:#0000ff"></div>
            </div></body></html>"#;
        let page = render(html, &Options { width: 600., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 100, 10)[..3], [255, 0, 0]);
        assert_eq!(pixel(&page, 300, 10)[..3], [0, 0, 255]);
    }

    #[test]
    fn shrinks_cells_that_overflow_their_table() {
        let html = r#"<!DOCTYPE html><body style="margin:0"><table cellpadding="0" cellspacing="0" style="width:300px"><tr>
            <td style="width:200px;height:20px;background:#ff0000"></td><td style="width:200px;background:#0000ff"></td>
            </tr></table></body></html>"#;
        let page = render(html, &Options { width: 600., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 140, 10)[..3], [255, 0, 0]);
        assert_eq!(pixel(&page, 160, 10)[..3], [0, 0, 255]);
        assert_eq!(pixel(&page, 310, 10)[..3], [255, 255, 255], "the table keeps its 300px");
    }

    #[test]
    fn fits_a_full_width_table_inside_a_padded_cell() {
        let html = r#"<!DOCTYPE html><body style="margin:0"><table cellpadding="0" cellspacing="0" style="width:300px">
            <tr><td style="height:10px;background:#ff0000"></td></tr>
            <tr><td style="padding:0 30px"><table cellpadding="0" cellspacing="0" style="width:100%"><tr>
            <td style="height:10px;background:#0000ff"></td></tr></table></td></tr></table></body></html>"#;
        let page = render(html, &Options { width: 600., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 295, 5)[..3], [255, 0, 0]);
        assert_eq!(pixel(&page, 305, 5)[..3], [255, 255, 255], "the outer table keeps its 300px");
        assert_eq!(pixel(&page, 265, 15)[..3], [0, 0, 255]);
        assert_eq!(pixel(&page, 275, 15)[..3], [255, 255, 255], "the inner one stops at the padding");
    }

    #[test]
    fn zooms_the_drawing_and_the_links() {
        let html = r#"<!DOCTYPE html><body style="margin:0"><a href="https://example.com/" style="display:block;width:100px;height:20px;background:#ff0000">x</a></body>"#;
        let page = render(html, &Options { width: 400., scale: 1., dark: false, remote: false, zoom: 2. });
        assert_eq!(page.width, 400);
        assert_eq!(pixel(&page, 190, 30)[..3], [255, 0, 0]);
        assert_eq!(pixel(&page, 210, 30)[..3], [255, 255, 255]);
        assert_eq!((page.links[0].width, page.links[0].height), (200., 40.));
    }

    #[test]
    fn keeps_a_flex_cell_in_its_row() {
        let html = format!(
            r#"<html><body style="margin:0"><table cellpadding="0" cellspacing="0" style="width:200px"><tr>
            <td style="display:flex;background:#ff0000"><img src="{DOT}" width="200" height="40"></td></tr>
            <tr><td style="height:20px;background:#0000ff"></td></tr></table></body></html>"#
        );
        let page = render(&html, &Options { width: 400., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 10, 50)[..3], [0, 0, 255], "the blue row comes under the picture");
        assert_eq!(pixel(&page, 10, 41)[..3], [0, 0, 255], "no gap under the picture");
    }

    #[test]
    fn fits_a_wide_cell_into_its_container() {
        let html = r#"<body style="margin:0"><div style="width:200px"><table cellspacing="0" cellpadding="0">
            <tr><td width="800" style="background:#00f;height:10px"></td></tr></table></div>
            <table width="300" cellspacing="0" cellpadding="0"><tr><td width="300" style="background:#f00;height:10px"></td></tr></table></body>"#;
        let page = render(html, &Options { width: 400., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 100, 5), [0, 0, 255, 255]);
        assert_eq!(pixel(&page, 300, 5), [255, 255, 255, 255], "the auto table shrinks to its 200px container");
        assert_eq!(pixel(&page, 250, 15), [255, 0, 0, 255], "a table with its own width keeps it");
    }

    #[test]
    fn turns_row_borders_into_shadows() {
        assert_eq!(row_shadow("border-top:solid 1px #e5e5e5;").as_deref(), Some("inset 0 1px 0 #e5e5e5"));
        assert_eq!(
            row_shadow("color:red; border-bottom: 2px dashed rgb(1, 2, 3); border-top:thin solid").as_deref(),
            Some("inset 0 -2px 0 rgb(1, 2, 3),inset 0 1px 0 currentcolor")
        );
        assert_eq!(row_shadow("border-top:none; border-left:1px solid red"), None);
    }

    #[test]
    fn gives_font_lists_a_generic_family() {
        let html = r#"<p style="font-family:Helvetica">a</p><style>p{font-family: 'Georgia' , Times;color:red} b{font-family:Arial, sans-serif} i{font-family:inherit}</style><td style='font-family:"Courier New"'>"#;
        assert_eq!(
            with_generic_fonts(html),
            r#"<p style="font-family:Helvetica, sans-serif">a</p><style>p{font-family: 'Georgia' , Times, serif;color:red} b{font-family:Arial, sans-serif} i{font-family:inherit}</style><td style='font-family:"Courier New", monospace'>"#
        );
    }

    fn serve(slow: Duration) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = hits.clone();
        let gif = data_url::DataUrl::process(DOT).unwrap().decode_to_vec().unwrap().0;
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let (counted, gif) = (counted.clone(), gif.clone());
                std::thread::spawn(move || {
                    let mut request = [0; 1024];
                    let read = stream.read(&mut request).unwrap_or(0);
                    if request[..read].starts_with(b"GET /slow") {
                        std::thread::sleep(slow);
                    }
                    counted.fetch_add(1, Ordering::SeqCst);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        gif.len()
                    );
                    let _ = stream.write_all(&[head.as_bytes(), &gif].concat());
                });
            }
        });
        (base, hits)
    }

    #[test]
    fn draws_without_waiting_for_slow_pictures_and_downloads_each_once() {
        let dir = std::env::temp_dir().join(format!("sm-html-pictures-{}", std::process::id()));
        keep_pictures_in(dir.clone());
        let (base, hits) = serve(Duration::from_secs(2));
        let html = format!(
            r#"<body style="margin:0;background:#0000ff"><img src="{base}/fast.gif" width="20" height="20"><img src="{base}/slow.gif" width="1" height="1"></body>"#
        );
        let options = Options { width: 200., scale: 1., dark: false, remote: true, zoom: 1. };
        let start = Instant::now();
        let mut page = render(&html, &options);
        assert!(page.loading.is_some() && start.elapsed() < Duration::from_millis(1800), "{:?}", start.elapsed());
        assert_eq!((pixel(&page, 10, 10), pixel(&page, 60, 10)), ([255; 4], [0, 0, 255, 255]));
        let mut redraws = 0;
        while let Some(drawn) = page.loading {
            wait_for_pictures(drawn, Duration::from_secs(10));
            page = render(&html, &options);
            redraws += 1;
            assert!(redraws < 5);
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(picture_file(&dir, &format!("{base}/fast.gif")).exists());
        to_disk("https://example.com/kept.png", b"kept");
        assert_eq!(from_disk("https://example.com/kept.png").as_deref(), Some(&b"kept"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drops_the_least_recently_used_pictures_past_the_limit() {
        let dir = std::env::temp_dir().join(format!("sm-html-prune-{}", std::process::id()));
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

    #[test]
    fn parses_xhtml_mail_as_html_like_mail_clients() {
        let html = r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">
            <html xmlns="http://www.w3.org/1999/xhtml"><head><meta charset="utf-8"></head><body style="margin:0">
            <div style="height:100px;background:#ff0000"></div>
            <!doctype html><html><head><meta charset="utf-8"><title>Untitled</title></head><body></body></html>
            <div style="height:100px;background:#0000ff"></div><p style="height:300px;margin:0">after</p></body></html>"#;
        let page = render(html, &Options { width: 200., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 10, 50), [255, 0, 0, 255]);
        assert_eq!(pixel(&page, 2, 102), [0, 0, 255, 255]);
        assert_eq!(page.height, 500);
    }

    #[test]
    fn leaves_out_linked_stylesheets_and_web_fonts_as_gmail_does() {
        let html = "<HEAD><Link rel=stylesheet href='https://x/a.css'><link/></head><p>a <linked> b</p><link";
        assert_eq!(without_links(html), "<HEAD></head><p>a <linked> b</p><link");
        let url = |text: &str| Url::parse(text).unwrap();
        assert!(web_font(&url("https://fonts.googleapis.com/css?family=Nunito Sans")));
        assert!(web_font(&url("https://cdn.example.com/f/Brand-Bold.WOFF2?v=3")));
        assert!(!web_font(&url("https://cdn.example.com/logo.png")));
    }

    #[test]
    fn uses_dark_colours_only_when_the_mail_supports_them() {
        let plain = "<p>Hello</p>";
        let aware = "<style>@media (prefers-color-scheme: dark) { p { color: #eee } }</style><p>Hello</p>";
        assert!(!wants_dark(plain, true));
        assert!(wants_dark(aware, true));
        assert!(!wants_dark(aware, false));
        let page = render(aware, &Options { width: 200., scale: 1., dark: true, remote: false, zoom: 1. });
        assert_eq!(pixel(&page, 1, 1), [0x1f, 0x1f, 0x1f, 255]);
        assert!(!page.blocked);
    }

    #[test]
    fn shows_too_deeply_nested_mail_as_text_instead_of_crashing() {
        let html = format!("{}deep text{}", "<div>".repeat(2000), "</div>".repeat(2000));
        let page = render(&html, &Options { width: 400., scale: 1., dark: false, remote: false, zoom: 1. });
        assert!(page.text.text.contains("deep text"));
    }

    #[test]
    fn a_cell_height_is_only_a_minimum() {
        let html = r#"<style>td.content { height: 100px; }</style><body style="margin:0"><table width="300" cellpadding="0" cellspacing="0">
            <tr><td class="content"><div style="height:300px"></div><p style="margin:0;background:#ff0000">after</p></td></tr>
            <tr><td style="background:#000000;height:50px">bottom</td></tr></table></body>"#;
        let page = render(html, &Options { width: 400., scale: 1., dark: false, remote: false, zoom: 1. });
        assert!(page.height >= 350, "{}", page.height);
    }

    #[test]
    fn keeps_room_for_columns_beside_a_spanning_cell() {
        let html = r#"<body style="margin:0"><table width="100%" cellspacing="0" cellpadding="0">
            <tr><td width="100%" colspan="4"><table width="100%"></table></td></tr>
            <tr><td style="width:5%"></td><td style="width:90%;height:40px;background:#ff0000"></td></tr></table></body>"#;
        let page = render(html, &Options { width: 400., scale: 1., dark: false, remote: false, zoom: 1. });
        let y = page.height - 20;
        let at = ((y * page.width + 200) * 4) as usize;
        assert_eq!(page.tiles[0].rgba[at..at + 4], [255, 0, 0, 255]);
    }

    #[test]
    fn paints_each_tile_at_its_own_place() {
        let html = format!(
            r#"<body style="margin:0"><div style="height:{}px"></div><div style="height:50px;background:#ff0000"></div></body>"#,
            MAX_TILE + 100
        );
        let page = render(&html, &Options { width: 50., scale: 1., dark: false, remote: false, zoom: 1. });
        assert_eq!(page.tiles.len(), 2);
        let tile = &page.tiles[1];
        let at = |y: u32| ((y * page.width + 10) * 4) as usize;
        assert_eq!(tile.rgba[at(50)..at(50) + 4], [255, 255, 255, 255]);
        assert_eq!(tile.rgba[at(120)..at(120) + 4], [255, 0, 0, 255]);
    }

    #[test]
    fn drops_unclosed_link_tags_in_one_pass() {
        assert_eq!(without_links("<p>a<link rel=x>b<link c"), "<p>ab<link c");
    }
}
