// A mail translated in place: its text pieces go to the model, the answers replace them in the HTML.
use std::ops::Range;

use crate::ai::{LIMIT, Request};
use crate::rich::unescape;

// Languages to translate into: the name models know, and the language's own name.
pub const LANGUAGES: [(&str, &str); 28] = [
    ("English", "English"),
    ("Hungarian", "Magyar"),
    ("German", "Deutsch"),
    ("French", "Français"),
    ("Spanish", "Español"),
    ("Italian", "Italiano"),
    ("Portuguese", "Português"),
    ("Dutch", "Nederlands"),
    ("Polish", "Polski"),
    ("Czech", "Čeština"),
    ("Slovak", "Slovenčina"),
    ("Romanian", "Română"),
    ("Croatian", "Hrvatski"),
    ("Serbian", "Srpski"),
    ("Slovenian", "Slovenščina"),
    ("Ukrainian", "Українська"),
    ("Russian", "Русский"),
    ("Swedish", "Svenska"),
    ("Danish", "Dansk"),
    ("Norwegian", "Norsk"),
    ("Finnish", "Suomi"),
    ("Greek", "Ελληνικά"),
    ("Turkish", "Türkçe"),
    ("Arabic", "العربية"),
    ("Hebrew", "עברית"),
    ("Chinese", "中文"),
    ("Japanese", "日本語"),
    ("Korean", "한국어"),
];

// "French" → "Français"; a language not listed keeps the model's name.
pub fn own_name(language: &str) -> String {
    let found = LANGUAGES.iter().find(|(english, _)| english.eq_ignore_ascii_case(language.trim()));
    found.map_or_else(|| language.trim().to_string(), |(_, own)| own.to_string())
}

// The pieces of text of a mail, where they sit, and how they're written back.
pub struct Pieces {
    source: String,
    html: bool,
    spans: Vec<(Range<usize>, String)>,
}

impl Pieces {
    // HTML when there is some, else the plain text line by line.
    pub fn of(html: Option<&str>, text: &str) -> Pieces {
        match html {
            Some(html) => Pieces { source: html.to_string(), html: true, spans: html_spans(html) },
            None => Pieces { source: text.to_string(), html: false, spans: line_spans(text) },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    // shortcut: what passes the limit stays untranslated; ask in parts when long mail matters.
    pub fn request(&self, language: &str) -> Request {
        let mut total = 0;
        let texts: Vec<&str> = self
            .spans
            .iter()
            .map(|(_, text)| text.as_str())
            .take_while(|text| {
                total += text.chars().count();
                total <= LIMIT
            })
            .collect();
        let system = format!(
            "Translate an e-mail into {language}. You get a JSON array of its pieces of text in order, split where \
             the formatting changes; translate them so they read well together. Keep names, numbers, codes, \
             addresses and links as they are. Answer with JSON only: {{\"from\": \"<the e-mail's language, in \
             English>\", \"text\": [the translated pieces, as many as given, in the same order]}}."
        );
        Request { system, user: serde_json::to_string(&texts).unwrap_or_default() }
    }

    // The source language and the mail with the answered pieces in place.
    pub fn apply(&self, answer: &str) -> Result<(String, String), String> {
        let start = answer.find('{').ok_or("no JSON in the answer")?;
        let end = answer.rfind('}').ok_or("no JSON in the answer")?;
        let value: serde_json::Value = serde_json::from_str(&answer[start..=end]).map_err(|error| error.to_string())?;
        let from = value["from"].as_str().unwrap_or_default().to_string();
        let texts: Vec<&str> =
            value["text"].as_array().into_iter().flatten().filter_map(|text| text.as_str()).collect();
        if texts.is_empty() {
            return Err("the answer has no translated text".into());
        }
        let mut out = self.source.clone();
        for ((range, original), text) in self.spans.iter().zip(&texts).rev() {
            let written = &self.source[range.clone()];
            let lead = &written[..written.len() - written.trim_start().len()];
            let trail = &written[written.trim_end().len()..];
            let text = if text.trim().is_empty() { original.as_str() } else { text.trim() };
            let text = if self.html { escape_keeping_entities(text) } else { text.to_string() };
            out.replace_range(range.clone(), &format!("{lead}{text}{trail}"));
        }
        Ok((from, out))
    }
}

// Named entities the decoder doesn't know (&rarr;, &mdash;) come back as written and stay entities.
fn escape_keeping_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, letter) in text.char_indices() {
        match letter {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '&' if is_entity(&text[at..]) => out.push('&'),
            '&' => out.push_str("&amp;"),
            letter => out.push(letter),
        }
    }
    out
}

fn is_entity(text: &str) -> bool {
    let Some(end) = text.find(';').filter(|end| (2..=10).contains(end)) else { return false };
    let name = &text[1..end];
    name.chars().all(|letter| letter.is_ascii_alphanumeric())
        || name.strip_prefix('#').is_some_and(|code| !code.is_empty())
}

fn worth(text: &str) -> bool {
    text.chars().any(char::is_alphabetic)
}

// Text between tags, outside style, script, title and comments.
fn html_spans(html: &str) -> Vec<(Range<usize>, String)> {
    let lower = html.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut at = 0;
    let mut push = |range: Range<usize>| {
        let text = unescape(&html[range.clone()]);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if worth(&text) {
            spans.push((range, text));
        }
    };
    while at < html.len() {
        let Some(open) = lower[at..].find('<').map(|found| at + found) else {
            push(at..html.len());
            break;
        };
        if open > at {
            push(at..open);
        }
        if lower[open..].starts_with("<!--") {
            at = lower[open..].find("-->").map_or(html.len(), |end| open + end + 3);
            continue;
        }
        let mut quote = None;
        let close = lower[open..].char_indices().find(|&(_, letter)| match (quote, letter) {
            (None, '"' | '\'') => {
                quote = Some(letter);
                false
            }
            (Some(q), _) if q == letter => {
                quote = None;
                false
            }
            (None, '>') => true,
            _ => false,
        });
        let Some((close, _)) = close else { break };
        let tag = &lower[open + 1..open + close];
        let name: String = tag.chars().take_while(|letter| letter.is_ascii_alphanumeric()).collect();
        at = open + close + 1;
        if ["style", "script", "title"].contains(&name.as_str()) && !tag.ends_with('/') {
            at = lower[at..].find(&format!("</{name}")).map_or(html.len(), |end| at + end);
        }
    }
    spans
}

fn line_spans(text: &str) -> Vec<(Range<usize>, String)> {
    let mut spans = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        if worth(content) {
            spans.push((at..at + content.len(), content.trim().to_string()));
        }
        at += line.len();
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_the_text_of_html_in_place() {
        let html = "<html><head><style>p{color:red}</style><title>T</title></head><body><!-- x -->\
                    <p class=\"a>b\">Bonjour &amp; merci,</p><b>pvm1</b> <td>42</td><p>Au revoir</p></body></html>";
        let pieces = Pieces::of(Some(html), "");
        let request = pieces.request("English");
        assert_eq!(request.user, r#"["Bonjour & merci,","pvm1","Au revoir"]"#);
        let answer = "```json\n{\"from\": \"French\", \"text\": [\"Hello <and> thanks,\", \"pvm1\", \"Goodbye\"]}\n```";
        let (from, out) = pieces.apply(answer).unwrap();
        assert_eq!(from, "French");
        assert!(out.contains("<p class=\"a>b\">Hello &lt;and&gt; thanks,</p><b>pvm1</b> <td>42</td><p>Goodbye</p>"));
        assert!(out.contains("<style>p{color:red}</style><title>T</title>"));
        assert!(pieces.apply("no idea").is_err());
        assert_eq!(own_name("french"), "Français");
        let pieces = Pieces::of(Some("<a>Donate $10 &rarr;</a><p>&mdash; Friends &amp; co</p>"), "");
        let (_, out) = pieces
            .apply(r#"{"from":"English","text":["Adományozz $10-t &rarr;","&mdash; Barátaid & társaik"]}"#)
            .unwrap();
        assert_eq!(out, "<a>Adományozz $10-t &rarr;</a><p>&mdash; Barátaid &amp; társaik</p>");
    }

    #[test]
    fn translates_plain_text_line_by_line() {
        let pieces = Pieces::of(None, "Salut,\r\n\r\n  Ça va ?\n-- \n");
        let (_, out) = pieces.apply(r#"{"from":"French","text":["Hi,","How are you?"]}"#).unwrap();
        assert_eq!(out, "Hi,\r\n\r\n  How are you?\n-- \n");
    }
}
