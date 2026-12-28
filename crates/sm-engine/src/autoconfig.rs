use std::time::Duration;

use hickory_resolver::Resolver;
use hickory_resolver::proto::rr::RData;
use roxmltree::{Document, Node};
use sm_imap::ImapSettings;
use sm_smtp::{Security, SmtpSettings};

const ISPDB: &str = "https://autoconfig.thunderbird.net/v1.1/";
const WAIT: Duration = Duration::from_secs(8);

#[derive(Debug, PartialEq)]
pub enum Found {
    Google,
    Microsoft,
    Servers { imap: ImapSettings, smtp: Option<SmtpSettings>, caldav: Option<String>, carddav: Option<String> },
    // Exchange Web Services' address.
    Exchange(String),
}

// Thunderbird's order: the domain's own file, its ISPDB entry, then its mail servers' domain.
pub async fn find(address: &str) -> Option<(Found, &'static str)> {
    let domain = address.rsplit_once('@')?.1.to_lowercase();
    let client = reqwest::Client::builder().timeout(WAIT).build().ok()?;
    let fetch = async |url: String, query: &[(&str, &str)]| {
        let reply = client.get(url).query(query).send().await.ok()?.error_for_status().ok()?;
        parse(&reply.text().await.ok()?, address)
    };
    let own = format!("https://autoconfig.{domain}/mail/config-v1.1.xml");
    if let Some(found) = fetch(own, &[("emailaddress", address)]).await {
        return Some((found, "the domain's own settings"));
    }
    let known = format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml");
    if let Some(found) = fetch(known, &[]).await {
        return Some((found, "the domain's own settings"));
    }
    if let Some(found) = fetch(format!("{ISPDB}{domain}"), &[]).await {
        return Some((found, "Thunderbird's provider database"));
    }
    // Exchange's Autodiscover v2 answers without a sign-in.
    let discover = format!("https://autodiscover.{domain}/autodiscover/autodiscover.json/v1.0/{address}");
    if let Ok(reply) = client.get(discover).query(&[("Protocol", "EWS")]).send().await
        && let Some(found) = reply.text().await.ok().as_deref().and_then(exchange)
    {
        return Some((found, "Exchange Autodiscover"));
    }
    let resolver = Resolver::builder_tokio().ok()?.build().ok()?;
    let lookup = tokio::time::timeout(WAIT, resolver.mx_lookup(domain.as_str())).await.ok()?.ok()?;
    let exchange = lookup
        .answers()
        .iter()
        .filter_map(|record| match &record.data {
            RData::MX(mx) => Some((mx.preference, mx.exchange.to_ascii().trim_end_matches('.').to_lowercase())),
            _ => None,
        })
        .min()?
        .1;
    let source = "the domain's mail servers";
    let at = |host: &str, base: &str| host == base || host.ends_with(&format!(".{base}"));
    if ["google.com", "googlemail.com"].iter().any(|base| at(&exchange, base)) {
        return Some((Found::Google, source));
    }
    if at(&exchange, "outlook.com") {
        return Some((Found::Microsoft, source));
    }
    // shortcut: no public suffix list, so the MX host's parent then its last two labels.
    let labels: Vec<&str> = exchange.split('.').collect();
    let parents = [labels[1.min(labels.len())..].join("."), labels[labels.len().saturating_sub(2)..].join(".")];
    for parent in parents.iter().filter(|parent| parent.contains('.') && **parent != domain) {
        // Hosts like Migadu publish their own file but aren't in the ISPDB.
        let provider = format!("https://autoconfig.{parent}/mail/config-v1.1.xml");
        if let Some(found) = fetch(provider, &[("emailaddress", address)]).await {
            return Some((found, source));
        }
        if let Some(found) = fetch(format!("{ISPDB}{parent}"), &[]).await {
            return Some((found, source));
        }
    }
    None
}

fn text<'a>(node: Node<'a, 'a>, tag: &str) -> Option<&'a str> {
    node.children().find(|child| child.has_tag_name(tag)).and_then(|child| child.text()).map(str::trim)
}

// Takes the first IMAP and SMTP server reached over TLS with a password.
fn parse(xml: &str, address: &str) -> Option<Found> {
    let document = Document::parse(xml).ok()?;
    let (local, domain) = address.rsplit_once('@')?;
    let fill = |text: &str| {
        text.replace("%EMAILADDRESS%", address).replace("%EMAILLOCALPART%", local).replace("%EMAILDOMAIN%", domain)
    };
    let servers = |tag: &'static str, kind: &'static str| {
        document.descendants().filter(move |node| {
            let mut ways = node.children().filter(|child| child.has_tag_name("authentication")).peekable();
            let oauth_only = ways.peek().is_some() && ways.all(|way| way.text().map(str::trim) == Some("OAuth2"));
            node.has_tag_name(tag) && node.attribute("type") == Some(kind) && !oauth_only
        })
    };
    let username = |node: Node| text(node, "username").map_or_else(|| address.to_string(), fill);
    let imap = servers("incomingServer", "imap").find_map(|node| {
        (text(node, "socketType")? == "SSL").then_some(())?;
        let (host, port) = (text(node, "hostname")?.to_lowercase(), text(node, "port")?.parse().ok()?);
        Some(ImapSettings { host, port, tls: true, username: username(node), oauth: false, root: None })
    })?;
    match imap.host.as_str() {
        "imap.gmail.com" | "imap.googlemail.com" => return Some(Found::Google),
        "outlook.office365.com" | "imap-mail.outlook.com" => return Some(Found::Microsoft),
        _ => {}
    }
    let smtp = servers("outgoingServer", "smtp").find_map(|node| {
        let security = match text(node, "socketType")? {
            "SSL" => Security::Tls,
            "STARTTLS" => Security::Starttls,
            _ => return None,
        };
        let login = Some(username(node)).filter(|login| *login != imap.username);
        let (host, port) = (text(node, "hostname")?.to_lowercase(), text(node, "port")?.parse().ok()?);
        Some(SmtpSettings { host, port, security, username: login })
    });
    let dav = |tag: &str, kind: &str| {
        document
            .descendants()
            .find(|node| node.has_tag_name(tag) && node.attribute("type") == Some(kind))
            .and_then(|node| text(node, "serverURL"))
            .filter(|url| url.starts_with("https://"))
            .map(fill)
    };
    // Migadu's file leaves out its calendar and contacts server.
    let known = (imap.host == "imap.migadu.com").then(|| "https://cdav.migadu.com/".to_string());
    let (caldav, carddav) = (dav("calendar", "caldav").or(known.clone()), dav("addressBook", "carddav").or(known));
    Some(Found::Servers { imap, smtp, caldav, carddav })
}

fn exchange(json: &str) -> Option<Found> {
    let reply: serde_json::Value = serde_json::from_str(json).ok()?;
    let url = reply["Url"].as_str().filter(|url| url.starts_with("https://"))?;
    match url.starts_with("https://outlook.office365.com/") {
        true => Some(Found::Microsoft),
        false => Some(Found::Exchange(url.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exchanges_autodiscover_answer() {
        let own = r#"{"Protocol":"EWS","Url":"https://mail.example.com/EWS/Exchange.asmx"}"#;
        assert_eq!(exchange(own), Some(Found::Exchange("https://mail.example.com/EWS/Exchange.asmx".into())));
        let online = r#"{"Protocol":"EWS","Url":"https://outlook.office365.com/EWS/Exchange.asmx"}"#;
        assert_eq!(exchange(online), Some(Found::Microsoft));
        assert_eq!(exchange(r#"{"ErrorCode":"InvalidUser"}"#), None);
    }

    #[test]
    fn fills_in_migadus_calendar_and_contacts_server() {
        let xml = r#"<clientConfig><emailProvider id="migadu.com"><incomingServer type="imap">
            <hostname>imap.migadu.com</hostname><port>993</port><socketType>SSL</socketType>
            <username>%EMAILADDRESS%</username></incomingServer></emailProvider></clientConfig>"#;
        let Some(Found::Servers { caldav, carddav, .. }) = parse(xml, "info@example.app") else { panic!() };
        let cdav = Some("https://cdav.migadu.com/".to_string());
        assert_eq!((caldav, carddav), (cdav.clone(), cdav));
    }

    const EXAMPLE: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1">
  <emailProvider id="example.org">
    <incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
    <incomingServer type="imap">
      <hostname>plain.example.org</hostname><port>143</port><socketType>STARTTLS</socketType>
    </incomingServer>
    <incomingServer type="imap">
      <hostname>IMAP.example.org</hostname><port>993</port><socketType>SSL</socketType>
      <username>%EMAILLOCALPART%</username>
      <authentication>OAuth2</authentication><authentication>password-cleartext</authentication>
    </incomingServer>
    <outgoingServer type="smtp">
      <hostname>smtp.example.org</hostname><port>587</port><socketType>STARTTLS</socketType>
      <username>%EMAILADDRESS%</username><authentication>password-cleartext</authentication>
    </outgoingServer>
  </emailProvider>
  <calendar type="caldav"><serverURL>https://dav.example.org/cal/%EMAILADDRESS%/</serverURL></calendar>
  <addressBook type="carddav"><serverURL>http://dav.example.org/card/</serverURL></addressBook>
</clientConfig>"#;

    #[test]
    fn reads_thunderbird_settings() {
        let imap = ImapSettings {
            host: "imap.example.org".into(),
            port: 993,
            tls: true,
            username: "ada".into(),
            oauth: false,
            root: None,
        };
        let smtp = SmtpSettings {
            host: "smtp.example.org".into(),
            port: 587,
            security: Security::Starttls,
            username: Some("ada@example.org".into()),
        };
        let caldav = Some("https://dav.example.org/cal/ada@example.org/".into());
        let found = Found::Servers { imap, smtp: Some(smtp), caldav, carddav: None };
        assert_eq!(parse(EXAMPLE, "ada@example.org"), Some(found));
        let gmail = EXAMPLE.replace("IMAP.example.org", "imap.gmail.com");
        assert_eq!(parse(&gmail, "ada@example.org"), Some(Found::Google));
        assert_eq!(parse(&EXAMPLE.replace("password-cleartext", "OAuth2"), "ada@example.org"), None);
    }
}
