// Asking a language model the user chose: the prompts, what is never sent, and the log of what was.
use serde::{Deserialize, Serialize};

// Characters of mail sent at most.
pub const LIMIT: usize = 12_000;
// Days the log keeps a request.
pub const KEEP_DAYS: i64 = 30;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    // An OpenAI-compatible server's base, as "http://localhost:11434/v1".
    pub endpoint: String,
    pub model: String,
    // Each request shown before it goes.
    pub review: bool,
    // The language mail is translated into, in English; empty for the app's.
    pub translate_to: String,
    // The language summaries are written in, as `translate_to`.
    pub summary_in: String,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "http://localhost:11434/v1".into(),
            model: String::new(),
            review: true,
            translate_to: String::new(),
            summary_in: String::new(),
        }
    }
}

impl AiSettings {
    pub fn ready(&self) -> bool {
        self.enabled && !self.model.trim().is_empty() && allowed(&self.endpoint)
    }
}

// Services people know by name; any other OpenAI-compatible server is typed in.
pub struct Service {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub key: bool,
}

pub const SERVICES: [Service; 9] = [
    Service { name: "Ollama", endpoint: "http://localhost:11434/v1", key: false },
    Service { name: "LM Studio", endpoint: "http://localhost:1234/v1", key: false },
    Service { name: "OpenAI (ChatGPT)", endpoint: "https://api.openai.com/v1", key: true },
    Service { name: "Anthropic (Claude)", endpoint: "https://api.anthropic.com/v1", key: true },
    Service { name: "Google (Gemini)", endpoint: "https://generativelanguage.googleapis.com/v1beta/openai", key: true },
    Service { name: "Mistral", endpoint: "https://api.mistral.ai/v1", key: true },
    Service { name: "OpenRouter", endpoint: "https://openrouter.ai/api/v1", key: true },
    Service { name: "Groq", endpoint: "https://api.groq.com/openai/v1", key: true },
    Service { name: "DeepSeek", endpoint: "https://api.deepseek.com/v1", key: true },
];

// None: a server of the user's own.
pub fn service_of(endpoint: &str) -> Option<usize> {
    let endpoint = endpoint.trim().trim_end_matches('/').to_ascii_lowercase();
    SERVICES.iter().position(|service| service.endpoint == endpoint)
}

// The chat models of a `GET /models` answer, sorted.
pub fn models(json: &str) -> Vec<String> {
    const NOT_CHAT: [&str; 9] =
        ["embed", "whisper", "tts", "dall-e", "moderation", "image", "audio", "realtime", "transcribe"];
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let ids = value["data"].as_array().into_iter().flatten().chain(value["models"].as_array().into_iter().flatten());
    let ids = ids.filter_map(|model| model["id"].as_str().or(model["name"].as_str()));
    let mut models: Vec<String> = ids
        .map(|id| id.strip_prefix("models/").unwrap_or(id).to_string())
        .filter(|id| !NOT_CHAT.iter().any(|word| id.to_ascii_lowercase().contains(word)))
        .collect();
    models.sort();
    models.dedup();
    models
}

// https anywhere; plain http only to this computer.
pub fn allowed(endpoint: &str) -> bool {
    let endpoint = endpoint.trim().to_ascii_lowercase();
    if endpoint.starts_with("https://") {
        return endpoint.len() > 8;
    }
    let Some(rest) = endpoint.strip_prefix("http://") else { return false };
    let host = rest.split('/').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Task {
    Summarize,
    // How to change the selected passage.
    Rewrite(String),
    // The writer's notes for a new text.
    Write(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub system: String,
    pub user: String,
}

impl Request {
    // Exactly what goes to the server, for review and the log.
    pub fn shown(&self) -> String {
        format!("{}\n\n{}", self.system, self.user)
    }

    pub fn body(&self, model: &str) -> String {
        let messages = [("system", &self.system), ("user", &self.user)]
            .map(|(role, content)| serde_json::json!({ "role": role, "content": content }));
        serde_json::json!({ "model": model.trim(), "messages": messages, "stream": false }).to_string()
    }
}

// `language` names the app's language, for answers to read.
pub fn request(task: &Task, text: &str, language: &str) -> Request {
    let text = clip(text.trim(), LIMIT);
    let (system, user) = match task {
        Task::Summarize => (
            format!(
                "You summarise an e-mail for the person who received it. In a few short lines, say what it is about \
                 and anything they are asked to do, with dates. Plain text, no preamble. Write in {language}."
            ),
            text.to_string(),
        ),
        Task::Rewrite(how) => (
            "Rewrite the passage as asked. Keep its language unless asked otherwise. Give only the new passage."
                .to_string(),
            format!("Asked: {}\n\nPassage:\n{text}", how.trim()),
        ),
        Task::Write(notes) => {
            let mut user = format!("Notes: {}", notes.trim());
            if !text.trim().is_empty() {
                user.push_str(&format!("\n\nThe mail being answered:\n{text}"));
            }
            (
                "Write the body of an e-mail from the writer's notes, fitting the mail being answered when one is \
                 given. Write in the language of the notes. No subject line, no signature, and leave out facts you \
                 don't know rather than inventing them. Give only the body."
                    .to_string(),
                user,
            )
        }
    };
    Request { system, user }
}

// The app's language in English, as models know it best.
pub fn language() -> String {
    let tag = crate::l10n::language();
    let known = crate::l10n::languages().into_iter().find(|language| language.tag == tag);
    known.map_or_else(|| "English".to_string(), |language| language.name)
}

pub fn clip(text: &str, most: usize) -> &str {
    match text.char_indices().nth(most) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Encrypted,
    // Sign-in codes and password resets.
    Secret,
}

const SECRET_WORDS: [&str; 15] = [
    "verification code",
    "security code",
    "one-time",
    "sign-in code",
    "login code",
    "password reset",
    "reset your password",
    "two-factor",
    "ellenőrző kód",
    "egyszer használatos",
    "biztonsági kód",
    "belépési kód",
    "megerősítő kód",
    "jelszó visszaállítás",
    "új jelszó",
];

// Mail that never goes to a model.
pub fn held_back(subject: &str, text: &str, attachments: &[&str]) -> Option<Held> {
    let sealed = ["smime.p7m", "encrypted.asc"];
    if text.contains("-----BEGIN PGP MESSAGE-----")
        || attachments.iter().any(|name| sealed.contains(&name.to_ascii_lowercase().as_str()))
    {
        return Some(Held::Encrypted);
    }
    let start = format!("{subject}\n{}", clip(text, 2000)).to_lowercase();
    SECRET_WORDS.iter().any(|word| start.contains(word)).then_some(Held::Secret)
}

// The answer of a chat completion, or the server's reason.
pub fn answer(json: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    if let Some(content) = value["choices"][0]["message"]["content"].as_str() {
        return Ok(without_thinking(content).trim().to_string());
    }
    let reason = value["error"]["message"].as_str().or(value["error"].as_str()).unwrap_or("no answer");
    Err(reason.to_string())
}

// Reasoning models put their thoughts first.
fn without_thinking(text: &str) -> &str {
    match (text.find("<think>"), text.find("</think>")) {
        (Some(0), Some(end)) => &text[end + "</think>".len()..],
        _ => text,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub at: i64,
    pub server: String,
    pub model: String,
    pub text: String,
}

// "ai-sent.toml": what went out in the last days.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Log {
    #[serde(default)]
    pub sent: Vec<Sent>,
}

impl Log {
    pub fn keep(&mut self, sent: Sent) {
        let now = sent.at;
        self.sent.retain(|old| now - old.at < KEEP_DAYS * 86_400);
        self.sent.push(sent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_services_and_lists_chat_models() {
        assert_eq!(service_of("https://api.openai.com/v1/"), Some(2));
        assert_eq!(service_of("https://my.server/v1"), None);
        assert!(SERVICES.iter().all(|service| allowed(service.endpoint)));
        let listed = r#"{"data":[{"id":"gpt-b"},{"id":"text-embedding-3"},{"id":"models/gemini-x"},{"id":"gpt-a"}]}"#;
        assert_eq!(models(listed), ["gemini-x", "gpt-a", "gpt-b"]);
        assert!(models("not json").is_empty());
    }

    #[test]
    fn plain_http_only_to_this_computer() {
        assert!(allowed("http://localhost:11434/v1"));
        assert!(allowed("http://127.0.0.1:1234/v1"));
        assert!(allowed("http://[::1]:8080/v1"));
        assert!(allowed("https://api.openai.com/v1"));
        assert!(!allowed("http://192.168.1.5:11434/v1"));
        assert!(!allowed("http://localhost.evil.com/v1"));
        assert!(!allowed("ftp://localhost"));
        assert!(!allowed("https://"));
    }

    #[test]
    fn holds_back_codes_and_encrypted_mail() {
        assert_eq!(held_back("Your verification code", "123456", &[]), Some(Held::Secret));
        assert_eq!(held_back("Fiók", "Az ellenőrző kód: 1234", &[]), Some(Held::Secret));
        assert_eq!(held_back("Hi", "-----BEGIN PGP MESSAGE-----\n…", &[]), Some(Held::Encrypted));
        assert_eq!(held_back("Hi", "", &["SMIME.p7m"]), Some(Held::Encrypted));
        assert_eq!(held_back("Lunch?", "Shall we meet at noon?", &[]), None);
    }

    #[test]
    fn clips_long_mail_and_reads_answers() {
        let request = request(&Task::Summarize, &"é".repeat(LIMIT + 5), "English");
        assert_eq!(request.user.chars().count(), LIMIT);
        assert!(request.body("m").contains("\"model\":\"m\""));
        let json = r#"{"choices":[{"message":{"content":"<think>hm</think>\n Done."}}]}"#;
        assert_eq!(answer(json), Ok("Done.".into()));
        assert_eq!(answer(r#"{"error":{"message":"bad key"}}"#), Err("bad key".into()));
    }

    #[test]
    fn log_forgets_old_requests() {
        let sent = |at| Sent { at, server: String::new(), model: String::new(), text: String::new() };
        let mut log = Log { sent: vec![sent(0), sent(KEEP_DAYS * 86_400 - 10)] };
        log.keep(sent(KEEP_DAYS * 86_400));
        assert_eq!(log.sent.len(), 2);
    }
}
