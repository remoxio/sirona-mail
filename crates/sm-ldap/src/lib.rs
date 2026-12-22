// The company directory over LDAP: people by name or address.

use std::time::Duration;

use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use serde::{Deserialize, Serialize};
use sm_core::{Contact, Error, Result, other};

const WAIT: Duration = Duration::from_secs(15);
const FIELDS: [&str; 6] = ["cn", "displayName", "mail", "o", "telephoneNumber", "mobile"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LdapSettings {
    // ldaps://host or ldap://host (then STARTTLS).
    pub url: String,
    pub base: String,
    // Empty for an anonymous search.
    pub user: String,
}

// RFC 4515: these mean something inside a filter.
fn escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '*' | '(' | ')' | '\\' | '\0' => format!("\\{:02x}", c as u32),
            c => c.to_string(),
        })
        .collect()
}

fn filter(query: &str) -> String {
    let words: Vec<String> = query.split_whitespace().map(escape).collect();
    let word =
        |word: &String| format!("(|(cn=*{word}*)(displayName=*{word}*)(mail={word}*)(sn={word}*)(givenName={word}*))");
    format!(
        "(&(|(objectClass=person)(objectClass=inetOrgPerson))(mail=*){})",
        words.iter().map(word).collect::<String>()
    )
}

fn contact(entry: SearchEntry) -> Option<Contact> {
    let first = |name: &str| entry.attrs.get(name).and_then(|values| values.first()).cloned();
    let emails = entry.attrs.get("mail").cloned().unwrap_or_default();
    let name = first("displayName").or_else(|| first("cn")).or_else(|| emails.first().cloned())?;
    let phones =
        ["telephoneNumber", "mobile"].iter().flat_map(|key| entry.attrs.get(*key).cloned().unwrap_or_default());
    Some(Contact {
        id: entry.dn,
        name,
        organization: first("o").unwrap_or_default(),
        emails,
        phones: phones.collect(),
        ..Contact::default()
    })
}

// People whose name or address holds every word of `query`.
pub async fn search(settings: &LdapSettings, password: Option<&str>, query: &str, limit: i32) -> Result<Vec<Contact>> {
    // A password never goes in the clear; an anonymous search may.
    let starttls = settings.url.starts_with("ldap://") && !settings.user.is_empty();
    let options = LdapConnSettings::new().set_conn_timeout(WAIT).set_starttls(starttls);
    let (connection, mut ldap) = LdapConnAsync::with_settings(options, &settings.url).await.map_err(other)?;
    ldap3::drive!(connection);
    ldap.with_timeout(WAIT);
    if !settings.user.is_empty() {
        let answer = ldap.simple_bind(&settings.user, password.unwrap_or_default()).await.map_err(other)?;
        answer
            .success()
            .map_err(|_| Error::Auth(Some("The directory did not accept the user name or password".into())))?;
    }
    let found = ldap
        .with_search_options(ldap3::SearchOptions::new().sizelimit(limit))
        .search(&settings.base, Scope::Subtree, &filter(query), FIELDS.to_vec())
        .await
        .map_err(other)?;
    // A size limit reached still brings the entries.
    let (entries, _) = found
        .non_error()
        .or_else(|error| match error {
            ldap3::LdapError::LdapResult { result } if result.rc == 4 => Ok((Vec::new(), result)),
            error => Err(error),
        })
        .map_err(other)?;
    let _ = ldap.unbind().await;
    Ok(entries.into_iter().map(SearchEntry::construct).filter_map(contact).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_what_a_filter_would_read() {
        assert_eq!(escape("a*b(c)\\"), "a\\2ab\\28c\\29\\5c");
        let found = filter("ada w");
        assert!(found.contains("(cn=*ada*)") && found.contains("(mail=w*)") && found.starts_with("(&"), "{found}");
    }
}
