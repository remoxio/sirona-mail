// Links in mail: tracking taken off, and text that names another site.

const TRACKING: [&str; 14] = [
    "utm_",
    "fbclid",
    "gclid",
    "dclid",
    "msclkid",
    "mc_eid",
    "mc_cid",
    "_hsenc",
    "_hsmi",
    "mkt_tok",
    "igshid",
    "yclid",
    "oly_enc_id",
    "vero_id",
];

// The link without known tracking parameters.
pub fn cleaned(url: &str) -> String {
    let (rest, fragment) = url.split_once('#').map_or((url, None), |(rest, fragment)| (rest, Some(fragment)));
    let Some((base, query)) = rest.split_once('?') else { return url.to_string() };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split('=').next().unwrap_or_default().to_ascii_lowercase();
            !pair.is_empty() && !TRACKING.iter().any(|tracker| name.starts_with(tracker))
        })
        .collect();
    let mut out = base.to_string();
    if !kept.is_empty() {
        out = format!("{out}?{}", kept.join("&"));
    }
    if let Some(fragment) = fragment {
        out = format!("{out}#{fragment}");
    }
    out
}

pub fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split(':').next()?.trim_end_matches('.').to_lowercase();
    (!host.is_empty()).then(|| host.strip_prefix("www.").unwrap_or(&host).to_string())
}

// The site the text names and the one the link opens, when they differ.
pub fn misleading(text: &str, url: &str) -> Option<(String, String)> {
    let shown = text.trim();
    if shown.contains(char::is_whitespace) || !shown.contains('.') {
        return None;
    }
    let named = match shown.contains("://") {
        true => host(shown)?,
        false => host(&format!("https://{shown}"))?,
    };
    // A bare word with a dot ("v1.2", "e.g.") is no site.
    if !named.rsplit('.').next().is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())) {
        return None;
    }
    let real = host(url)?;
    let same = real == named || real.ends_with(&format!(".{named}")) || named.ends_with(&format!(".{real}"));
    (!same).then_some((named, real))
}

// A link cut in the middle to `max` characters, as browsers' status bars show it.
pub fn shortened(url: &str, max: usize) -> String {
    let chars: Vec<char> = url.chars().collect();
    if chars.len() <= max {
        return url.to_string();
    }
    let kept = max.saturating_sub(1);
    let head = kept - kept / 2;
    let tail: String = chars[chars.len() - kept / 2..].iter().collect();
    format!("{}…{tail}", chars[..head].iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_in_the_middle() {
        assert_eq!(shortened("https://a.example/x", 40), "https://a.example/x");
        assert_eq!(shortened("abcdefghij", 5), "ab…ij");
        assert_eq!(shortened("abcdefghij", 6), "abc…ij");
        assert_eq!(shortened("ő".repeat(20).as_str(), 3), "ő…ő");
    }

    #[test]
    fn takes_tracking_off() {
        assert_eq!(
            cleaned("https://shop.example.com/p?id=7&utm_source=mail&UTM_medium=x&fbclid=abc#top"),
            "https://shop.example.com/p?id=7#top"
        );
        assert_eq!(cleaned("https://example.com/?utm_source=a"), "https://example.com/");
        assert_eq!(cleaned("https://example.com/a?b=1"), "https://example.com/a?b=1");
        assert_eq!(cleaned("mailto:a@example.com"), "mailto:a@example.com");
    }

    #[test]
    fn sees_text_naming_another_site() {
        let found = misleading("www.mybank.com", "https://mybank.example-login.ru/x");
        assert_eq!(found, Some(("mybank.com".into(), "mybank.example-login.ru".into())));
        assert_eq!(misleading("https://example.com/a", "https://www.example.com/b"), None);
        assert_eq!(misleading("example.com", "https://mail.example.com/"), None);
        assert_eq!(misleading("Click here", "https://evil.example"), None);
        assert_eq!(misleading("v1.2", "https://example.com"), None);
        assert_eq!(
            misleading("paypal.com", "https://user@evil.example/"),
            Some(("paypal.com".into(), "evil.example".into()))
        );
    }
}
