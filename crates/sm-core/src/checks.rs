// Checks on mail: before sending, and on what arrives.

// What the writer wrote: before the signature and the quoted or forwarded original.
pub fn own_words(text: &str) -> &str {
    let mut end = text.len();
    for mark in ["\n-- \n", "\n---------- Forwarded message ----------"] {
        end = end.min(text.find(mark).unwrap_or(end));
    }
    let text = &text[..end];
    // "On …, … wrote:" starts a quote, in any language: the line ending in ':' just before it.
    let (mut at, mut before) = (0, None);
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed.starts_with('>') {
            return &text[..before.unwrap_or(at)];
        }
        if trimmed.starts_with("On ") && trimmed.ends_with("wrote:") {
            return &text[..at];
        }
        before = (trimmed.ends_with(':')).then_some(at).or(before.filter(|_| trimmed.is_empty()));
        at += line.len();
    }
    text
}

const SAID: [&str; 12] = [
    "attach",
    "enclosed",
    "csatol",
    "mellékel",
    "melléklet",
    "anhang",
    "angehängt",
    "beigefügt",
    "pièce jointe",
    "adjunt",
    "allegat",
    "bijlage",
];
const FILES: [&str; 14] = [
    ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".zip", ".png", ".jpg", ".jpeg", ".csv", ".odt", ".ods",
];

// The word that promises a file, if the writer's own words have one.
pub fn promised_file(text: &str) -> Option<String> {
    let own = own_words(text).to_lowercase();
    if let Some(at) = SAID.iter().find_map(|word| own.find(word)) {
        let start = own[..at].rfind(|c: char| !c.is_alphanumeric()).map_or(0, |space| space + 1);
        let end = own[at..].find(|c: char| !c.is_alphanumeric()).map_or(own.len(), |stop| at + stop);
        return Some(own[start..end].to_string());
    }
    own.split(|c: char| c.is_whitespace() || "()[]<>,;:\"'“”".contains(c))
        .map(|word| word.trim_end_matches(['.', '!', '?']))
        .find(|word| {
            !word.contains('/') && FILES.iter().any(|ending| word.len() > ending.len() && word.ends_with(ending))
        })
        .map(str::to_string)
}

// A one-time code in a short message: 4–8 digits (or "123 456") next to "code"-like words; not dates, prices or phones.
pub fn one_time_code(subject: &str, text: &str) -> Option<String> {
    const WORDS: [&str; 10] =
        ["code", "kód", "pin", "otp", "passcode", "verification", "verify", "einmal", "bestätigung", "ellenőrző"];
    let all = format!("{subject}\n{text}");
    let lower = all.to_lowercase();
    if all.len() > 4000 || !WORDS.iter().any(|word| lower.contains(word)) {
        return None;
    }
    let chars: Vec<char> = all.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        // After another number and a space: a phone or an address.
        let follows = at > 1 && chars[at - 1] == ' ' && chars[at - 2].is_ascii_digit();
        if !chars[at].is_ascii_digit() || (at > 0 && is_part(chars[at - 1])) || follows {
            at += 1;
            continue;
        }
        let (mut digits, mut grouped) = (String::new(), false);
        let mut end = at;
        while end < chars.len() {
            match chars[end] {
                digit if digit.is_ascii_digit() => digits.push(digit),
                // "123 456" and "123-456", once.
                ' ' | '-' if digits.len() == 3 && chars.get(end + 1).is_some_and(char::is_ascii_digit) && !grouped => {
                    grouped = true;
                    end += 1;
                    continue;
                }
                _ => break,
            }
            end += 1;
        }
        let after = chars.get(end).copied();
        // A sentence may end right after it.
        let ends = matches!(after, Some('.' | ',')) && chars.get(end + 1).is_none_or(|c| c.is_whitespace());
        // "123 456 789": a longer number in groups.
        let longer = after == Some(' ') && chars.get(end + 1).is_some_and(char::is_ascii_digit) && grouped;
        let bordered = ends || !after.is_some_and(|c| is_part(c) || c == '%');
        let before = if at > 0 { Some(chars[at - 1]) } else { None };
        let money = before.is_some_and(|c| "$€£¥#".contains(c));
        let sized = if grouped { digits.len() == 6 } else { (4..=8).contains(&digits.len()) };
        if sized && bordered && !longer && !money && !year(&digits) {
            return Some(digits);
        }
        at = end.max(at + 1);
    }
    None
}

// Digits, letters, and separators that make a number part of a date, time, phone or amount.
fn is_part(c: char) -> bool {
    c.is_alphanumeric() || ".,:/+".contains(c)
}

fn year(digits: &str) -> bool {
    digits.len() == 4 && digits.parse::<u32>().is_ok_and(|year| (1900..=2100).contains(&year))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Unsubscribe {
    // RFC 8058: an HTTPS POST does it, no page to visit.
    Post(String),
    Mail(String),
    Open(String),
}

// How to leave a list: one click if offered, else a mail, else its page.
pub fn unsubscribe(headers: &crate::Headers) -> Option<Unsubscribe> {
    let links: Vec<&str> =
        headers.unsubscribe.split(',').filter_map(|link| link.trim().strip_prefix('<')?.strip_suffix('>')).collect();
    let web = links.iter().find(|link| link.starts_with("https://"));
    let mail = links.iter().find(|link| link.to_ascii_lowercase().starts_with("mailto:"));
    match (web, mail) {
        (Some(web), _) if headers.one_click => Some(Unsubscribe::Post(web.to_string())),
        (_, Some(mail)) => Some(Unsubscribe::Mail(mail.to_string())),
        (Some(web), _) => Some(Unsubscribe::Open(web.to_string())),
        _ => None,
    }
}

// An address on a list of addresses and "@domain"s.
pub fn listed(list: &[String], address: &str) -> bool {
    let address = address.to_lowercase();
    let domain = address.rsplit_once('@').map(|(_, domain)| format!("@{domain}"));
    list.iter().any(|entry| *entry == address || Some(entry) == domain.as_ref())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_quote_header_in_any_language_is_not_own_words() {
        assert_eq!(own_words("Szia!\n\n2026. dec. 21. 10:00, Ada írta:\n> kérdés\n"), "Szia!\n\n");
        assert_eq!(own_words("See:\nthe file\n> old\n"), "See:\nthe file\n");
    }

    use super::*;

    #[test]
    fn finds_a_promised_file_only_in_own_words() {
        assert_eq!(promised_file("Hi,\nI've attached the plan.").as_deref(), Some("attached"));
        assert_eq!(promised_file("Csatolom a számlát.").as_deref(), Some("csatolom"));
        assert_eq!(promised_file("See report-q4.pdf for details").as_deref(), Some("report-q4.pdf"));
        assert_eq!(promised_file("Thanks!\n\n-- \nAttached are my thoughts"), None);
        assert_eq!(promised_file("Ok\n\nOn Mon, Ada wrote:\n> see the attachment"), None);
        assert_eq!(promised_file("Look at https://example.com/a.pdf"), None);
        assert_eq!(promised_file("Plain note."), None);
    }

    #[test]
    fn finds_login_codes_but_not_dates_prices_or_phones() {
        assert_eq!(one_time_code("Your code", "Use 482913 to sign in.").as_deref(), Some("482913"));
        assert_eq!(one_time_code("Verification", "Code: 123 456").as_deref(), Some("123456"));
        assert_eq!(one_time_code("Meeting", "ID: 123 456 789 012 3, code: Ab1Cd2"), None);
        assert_eq!(one_time_code("Order", "Total 4500 HUF"), None);
        assert_eq!(one_time_code("Your code", "Valid until 2026-12-23, call +36 1 234 5678, pay $1200."), None);
        assert_eq!(one_time_code("Meeting", "Room 4021 at 10:30"), None);
        assert_eq!(one_time_code("Your code", "It is 2026 now. Use 7731."), Some("7731".into()));
    }

    #[test]
    fn leaves_a_list_the_easiest_way_offered() {
        let headers = |unsubscribe: &str, one_click| crate::Headers {
            unsubscribe: unsubscribe.into(),
            one_click,
            ..crate::Headers::default()
        };
        let both = "<mailto:off@example.com?subject=off>, <https://example.com/off?u=1>";
        assert_eq!(unsubscribe(&headers(both, true)), Some(Unsubscribe::Post("https://example.com/off?u=1".into())));
        assert_eq!(
            unsubscribe(&headers(both, false)),
            Some(Unsubscribe::Mail("mailto:off@example.com?subject=off".into()))
        );
        let web = "<https://example.com/off>";
        assert_eq!(unsubscribe(&headers(web, false)), Some(Unsubscribe::Open("https://example.com/off".into())));
        assert_eq!(unsubscribe(&headers("<http://example.com/off>", true)), None);
        assert_eq!(unsubscribe(&headers("", false)), None);
    }

    #[test]
    fn lists_addresses_and_domains() {
        let list = ["ada@example.com".to_string(), "@news.example.org".to_string()];
        assert!(listed(&list, "Ada@Example.com"));
        assert!(listed(&list, "any@news.example.org"));
        assert!(!listed(&list, "bob@example.com"));
        assert!(!listed(&list, ""));
    }
}
