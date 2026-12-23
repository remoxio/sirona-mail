use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lettre::address::Envelope;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address;
use mail_builder::headers::content_type::ContentType;
use mail_builder::mime::MimePart;
use serde::Deserialize;
use sm_core::{Error, Mailbox, NewAttachment, Outgoing, Respond, Result, other};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub security: Security,
    // The IMAP username when not given.
    pub username: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    #[default]
    Tls,
    Starttls,
    None,
}

// SMTP for known IMAP hosts.
pub fn known(imap_host: &str, address: &str) -> Option<SmtpSettings> {
    let (host, port, security, username) = match imap_host {
        "imap.gmail.com" | "imap.googlemail.com" => ("smtp.gmail.com", 465, Security::Tls, None),
        // iCloud's SMTP takes the whole address, its IMAP the name part.
        "imap.mail.me.com" => ("smtp.mail.me.com", 587, Security::Starttls, Some(address.to_string())),
        "imap.mail.yahoo.com" => ("smtp.mail.yahoo.com", 465, Security::Tls, None),
        "imap.aol.com" => ("smtp.aol.com", 465, Security::Tls, None),
        "imap.fastmail.com" => ("smtp.fastmail.com", 465, Security::Tls, None),
        _ => return None,
    };
    Some(SmtpSettings { host: host.into(), port, security, username })
}

fn address(mailbox: &Mailbox) -> Address<'_> {
    let name = Some(mailbox.name.as_str()).filter(|name| !name.is_empty());
    Address::new_address(name, mailbox.address.as_str())
}

fn list(mailboxes: &[Mailbox]) -> Address<'_> {
    Address::new_list(mailboxes.iter().map(address).collect())
}

// Returns the message and its Message-ID; Bcc only in the envelope.
pub fn compose(message: &Outgoing, files: &[NewAttachment]) -> (Vec<u8>, String) {
    let domain = message.from.address.rsplit_once('@').map_or("localhost", |(_, domain)| domain);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    // Sender's domain, not the hostname.
    let id = format!("{nanos:x}.{:016x}@{domain}", getrandom::u64().unwrap_or_default());
    let mut builder =
        MessageBuilder::new().message_id(id.as_str()).from(address(&message.from)).subject(message.subject.as_str());
    let method =
        message.calendar.as_deref().and_then(|text| text.lines().find_map(|line| line.strip_prefix("METHOD:")));
    let method = method.map_or("REPLY", str::trim);
    builder = match &message.calendar {
        // As mail programs send iMIP: the text and the calendar part as alternatives.
        Some(calendar) => builder.body(MimePart::new(
            "multipart/alternative",
            vec![
                MimePart::new("text/plain", message.text.as_str()),
                MimePart::new(
                    ContentType::new("text/calendar").attribute("method", method).attribute("charset", "utf-8"),
                    calendar.as_str(),
                ),
            ],
        )),
        None => match &message.html {
            Some(html) => builder.text_body(message.text.as_str()).html_body(html.as_str()),
            None => builder.text_body(message.text.as_str()),
        },
    };
    if !message.to.is_empty() {
        builder = builder.to(list(&message.to));
    }
    if !message.cc.is_empty() {
        builder = builder.cc(list(&message.cc));
    }
    if let Some(original) = message
        .original
        .as_ref()
        .filter(|original| original.respond != Respond::Forward && !original.message_id.is_empty())
    {
        let mut references: Vec<&str> = original.references.iter().map(String::as_str).collect();
        references.push(&original.message_id);
        builder = builder.in_reply_to(original.message_id.as_str()).references(references);
    }
    if message.receipt {
        builder = builder.header("Disposition-Notification-To", address(&message.from));
    }
    // shortcut: pictures sit beside the files (multipart/mixed), not in multipart/related; the big clients show them.
    for file in files {
        builder = match sm_core::rich::shows(message.html.as_deref(), &file.name) {
            true => builder.inline(file.mime.as_str(), sm_core::rich::picture_id(&file.name), file.data.as_slice()),
            false => builder.attachment(file.mime.as_str(), file.name.as_str(), file.data.as_slice()),
        };
    }
    (builder.write_to_vec().expect("written to memory"), format!("<{id}>"))
}

pub async fn send(
    settings: &SmtpSettings,
    username: &str,
    secret: &str,
    oauth: bool,
    message: &Outgoing,
    mime: &[u8],
) -> Result<()> {
    let parse = |mailbox: &Mailbox| {
        mailbox
            .address
            .parse::<lettre::Address>()
            .map_err(|error| Error::Other(format!("{}: {error}", mailbox.address)))
    };
    let recipients = message.recipients().map(parse).collect::<Result<Vec<_>>>()?;
    let envelope = Envelope::new(Some(parse(&message.from)?), recipients).map_err(other)?;
    let transport = transport(settings, username, secret, oauth, Duration::from_secs(120))?;
    transport.send_raw(&envelope, mime).await.map(drop).map_err(|error| refusal(settings, oauth, error))
}

// Signs in and out again, sending nothing.
pub async fn check(settings: &SmtpSettings, username: &str, secret: &str) -> Result<()> {
    let transport = transport(settings, username, secret, false, Duration::from_secs(20))?;
    match transport.test_connection().await.map_err(|error| refusal(settings, false, error))? {
        true => Ok(()),
        false => Err(other(format!("{} did not answer", settings.host))),
    }
}

fn transport(
    settings: &SmtpSettings,
    username: &str,
    secret: &str,
    oauth: bool,
    timeout: Duration,
) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
    let tls = || TlsParameters::new(settings.host.clone()).map_err(other);
    let tls = match settings.security {
        Security::Tls => Tls::Wrapper(tls()?),
        Security::Starttls => Tls::Required(tls()?),
        Security::None => Tls::None,
    };
    let mechanisms = if oauth { vec![Mechanism::Xoauth2] } else { vec![Mechanism::Plain, Mechanism::Login] };
    Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&settings.host)
        .port(settings.port)
        .tls(tls)
        .credentials(Credentials::new(username.to_string(), secret.to_string()))
        .authentication(mechanisms)
        .timeout(Some(timeout))
        .build())
}

fn refusal(settings: &SmtpSettings, oauth: bool, error: lettre::transport::smtp::Error) -> Error {
    let refused = error.status().is_some_and(|code| ["530", "534", "535"].contains(&code.to_string().as_str()));
    match refused {
        true if oauth => Error::Auth(Some(format!("{} did not accept the sign-in", settings.host))),
        true => Error::Auth(Some(error.to_string())),
        false => other(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_an_answer_as_text_and_calendar() {
        let from = Mailbox { name: "Me".into(), address: "me@example.com".into() };
        let message = Outgoing {
            from,
            to: vec![Mailbox { name: "Ann".into(), address: "ann@example.com".into() }],
            subject: "Accepted: Planning".into(),
            text: "Me accepted.".into(),
            calendar: Some("BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nEND:VCALENDAR\r\n".into()),
            ..Outgoing::default()
        };
        let raw = String::from_utf8(compose(&message, &[]).0).unwrap();
        for part in ["multipart/alternative", "text/plain", "text/calendar", "method=\"REPLY\"", "METHOD:REPLY"] {
            assert!(raw.contains(part), "{part} in {raw}");
        }
    }
}
