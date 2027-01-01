use sm_smtp::Security;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value, value};

use crate::{AccountConfig, Profile, write_atomic};

// Edit in place to keep comments and order.
fn change(profile: &Profile, edit: impl FnOnce(&mut ArrayOfTables)) -> Result<(), String> {
    let path = profile.file("accounts.toml");
    let shown = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let mut document = match std::fs::read_to_string(&path) {
        Ok(text) => text.parse::<DocumentMut>().map_err(|error| shown(&error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DocumentMut::new(),
        Err(error) => return Err(shown(&error)),
    };
    let tables = document
        .entry("account")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| shown(&"`account` is not a list of [[account]] tables"))?;
    edit(tables);
    write_atomic(&path, document.to_string().as_bytes(), false).map_err(|error| shown(&error))
}

fn position(tables: &ArrayOfTables, address: &str) -> Option<usize> {
    tables.iter().position(|table| table.get("address").and_then(Item::as_str) == Some(address))
}

pub fn put_account(profile: &Profile, account: &AccountConfig) -> Result<(), String> {
    change(profile, |tables| match position(tables, &account.address) {
        Some(at) => fill(tables.get_mut(at).expect("found above"), account),
        None => {
            let mut table = Table::new();
            fill(&mut table, account);
            tables.push(table);
        }
    })
}

pub fn remove_account(profile: &Profile, address: &str) -> Result<(), String> {
    change(profile, |tables| {
        if let Some(at) = position(tables, address) {
            tables.remove(at);
        }
    })
}

// Swaps it with its neighbour, down or up.
pub fn move_account(profile: &Profile, address: &str, down: bool) -> Result<(), String> {
    change(profile, |tables| {
        let Some(at) = position(tables, address) else { return };
        let Some(other) = (if down { at.checked_add(1) } else { at.checked_sub(1) }).filter(|at| *at < tables.len())
        else {
            return;
        };
        let (mut moved, mut neighbour) = (tables.get(at).cloned(), tables.get(other).cloned());
        let (Some(moved), Some(neighbour)) = (moved.as_mut(), neighbour.as_mut()) else { return };
        // Tables are written in position order, so the positions swap back.
        let (first, second) = (moved.position(), neighbour.position());
        moved.set_position(second);
        neighbour.set_position(first);
        tables.replace(at, neighbour.clone());
        tables.replace(other, moved.clone());
    })
}

// Accounts as an accounts.toml of their own, with their passwords by address.
pub(crate) fn accounts_text(
    accounts: &[AccountConfig],
    passwords: &std::collections::BTreeMap<String, String>,
) -> String {
    let mut document = DocumentMut::new();
    let mut tables = ArrayOfTables::new();
    for account in accounts {
        let mut table = Table::new();
        fill(&mut table, account);
        tables.push(table);
    }
    document["account"] = Item::ArrayOfTables(tables);
    if !passwords.is_empty() {
        let mut table = Table::new();
        for (address, password) in passwords {
            table[address.as_str()] = value(password.as_str());
        }
        document["passwords"] = Item::Table(table);
    }
    document.to_string()
}

fn inline_table<const N: usize>(pairs: [(&str, Option<Value>); N]) -> InlineTable {
    let mut table = InlineTable::new();
    for (key, entry) in pairs {
        if let Some(entry) = entry {
            table.insert(key, entry);
        }
    }
    table
}

fn inline<const N: usize>(pairs: [(&str, Option<Value>); N]) -> Item {
    value(inline_table(pairs))
}

fn set(table: &mut Table, key: &str, item: Option<Item>) {
    match item {
        Some(item) => table[key] = item,
        None => drop(table.remove(key)),
    }
}

fn text(text: &str) -> Option<Value> {
    Some(text.into())
}

fn fill(table: &mut Table, account: &AccountConfig) {
    table["name"] = value(account.name.as_str());
    table["address"] = value(account.address.as_str());
    // Hex, as in README.
    table["color"] = format!("0x{:06X}", account.color).parse::<Value>().map(value).expect("a hex number");
    table["icon"] = value(account.icon.as_str());
    set(table, "sender", account.sender.as_deref().map(value));
    set(table, "owner", account.owner.as_deref().map(value));
    set(table, "place", Some(account.place.as_str()).filter(|place| !place.is_empty()).map(value));
    // A shared mailbox's servers are its owner's, read from there.
    let account = &match account.owner {
        Some(_) => AccountConfig { imap: None, jmap: None, ews: None, oauth: None, smtp: None, ..account.clone() },
        None => account.clone(),
    };
    let imap = account.imap.as_ref().map(|imap| {
        inline([
            ("host", text(&imap.host)),
            ("port", Some(i64::from(imap.port).into())),
            ("tls", (!imap.tls).then(|| false.into())),
            ("username", text(&imap.username)),
        ])
    });
    set(table, "imap", imap);
    let pop3 = account.pop3.as_ref().map(|pop3| {
        inline([
            ("host", text(&pop3.host)),
            ("port", Some(i64::from(pop3.port).into())),
            ("tls", (!pop3.tls).then(|| false.into())),
            ("username", text(&pop3.username)),
        ])
    });
    set(table, "pop3", pop3);
    let jmap = account.jmap.as_ref().map(|jmap| {
        let username = Some(jmap.username.as_str()).filter(|name| !name.is_empty()).and_then(text);
        inline([("url", text(&jmap.url)), ("username", username)])
    });
    set(table, "jmap", jmap);
    let ews = account.ews.as_ref().map(|ews| inline([("url", text(&ews.url)), ("username", text(&ews.username))]));
    set(table, "ews", ews);
    let dav = |dav: &sm_dav::DavSettings| inline([("url", text(&dav.url)), ("username", text(&dav.username))]);
    set(table, "caldav", account.caldav.as_ref().map(dav));
    set(table, "carddav", account.carddav.as_ref().map(dav));
    let oauth = account.oauth.as_ref().map(|oauth| {
        inline([
            ("provider", text(&oauth.provider.name().to_lowercase())),
            ("client_id", text(&oauth.client_id)),
            ("client_secret", oauth.client_secret.as_deref().and_then(text)),
        ])
    });
    set(table, "oauth", oauth);
    let smtp = account.smtp.as_ref().map(|smtp| {
        let security = match smtp.security {
            Security::Tls => None,
            Security::Starttls => text("starttls"),
            Security::None => text("none"),
        };
        inline([
            ("host", text(&smtp.host)),
            ("port", Some(i64::from(smtp.port).into())),
            ("security", security),
            ("username", smtp.username.as_deref().and_then(text)),
        ])
    });
    set(table, "smtp", smtp);
    set(table, "signature", Some(account.signature.as_str()).filter(|text| !text.is_empty()).map(value));
    let aliases = (!account.aliases.is_empty()).then(|| value(account.aliases.iter().collect::<Array>()));
    set(table, "aliases", aliases);
    set(table, "mail", (!account.mail).then(|| value(false)));
    set(table, "calendar", (!account.calendar).then(|| value(false)));
    set(table, "contacts", (!account.contacts).then(|| value(false)));
    set(table, "tasks", (!account.tasks).then(|| value(false)));
    set(table, "notes", (!account.notes).then(|| value(false)));
    let unoffered = (!account.unoffered.is_empty()).then(|| value(account.unoffered.iter().collect::<Array>()));
    set(table, "unoffered", unoffered);
    let subscriptions = account.subscriptions.iter().map(|subscription| {
        let color = subscription.color.and_then(|color| format!("0x{color:06X}").parse::<Value>().ok());
        Value::InlineTable(inline_table([
            ("name", text(&subscription.name)),
            ("url", text(&subscription.url)),
            ("color", color),
        ]))
    });
    let list: Array = subscriptions.collect();
    set(table, "subscriptions", (!list.is_empty()).then(|| value(list)));
    let rules = account.rules.iter().map(|rule| {
        let filled = |field: &str| Some(field).filter(|field| !field.is_empty()).and_then(text);
        let on = |mark: bool| mark.then(|| true.into());
        Value::InlineTable(inline_table([
            ("name", filled(&rule.name)),
            ("from", filled(&rule.from)),
            ("to", filled(&rule.to)),
            ("subject", filled(&rule.subject)),
            ("attachment", on(rule.attachment)),
            ("move_to", filled(&rule.move_to)),
            ("read", on(rule.read)),
            ("delete", on(rule.delete)),
            ("flag", on(rule.flag)),
            ("forward", filled(&rule.forward)),
        ]))
    });
    let list: Array = rules.collect();
    set(table, "rules", (!list.is_empty()).then(|| value(list)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_accounts;

    #[test]
    fn edits_one_account_and_keeps_the_rest_of_the_file_as_written() {
        let dir = std::env::temp_dir().join(format!("sm-accounts-{}", std::process::id()));
        let profile = Profile::open_at(dir.clone()).expect("profile");
        let written = "# my accounts\n\n[[account]]\nname = \"Work\" # the office\naddress = \"me@work.example\"\ncolor = 0x0F6CBD\nicon = \"briefcase\"\nimap = { host = \"mail.work.example\", port = 993, username = \"me\" }\n";
        std::fs::write(profile.file("accounts.toml"), written).unwrap();

        let mut home = load_accounts(&profile).unwrap().remove(0);
        home.address = "me@home.example".into();
        home.name = "Home".into();
        home.color = 0xD93025;
        put_account(&profile, &home).unwrap();
        let text = std::fs::read_to_string(profile.file("accounts.toml")).unwrap();
        assert!(text.starts_with(written), "{text}");
        assert!(text.contains("color = 0xD93025"), "{text}");

        let mut work = load_accounts(&profile).unwrap().remove(0);
        work.icon = "house".into();
        let holidays = crate::Subscription {
            name: "Holidays".into(),
            url: "https://example.org/h.ics".into(),
            color: Some(0x5CB85C),
        };
        let plain = crate::Subscription { name: "Games".into(), url: "webcal://example.org/g.ics".into(), color: None };
        work.subscriptions = vec![holidays, plain];
        (work.mail, work.contacts) = (false, false);
        work.signature = "Ada Weber\nSirona Ltd.".into();
        work.aliases = vec!["Ada <ada@work.example>".into(), "sales@work.example".into()];
        let every = sm_core::Rule {
            name: "All".into(),
            from: "ada@".into(),
            to: "team@".into(),
            subject: "\"Q4\"".into(),
            attachment: true,
            move_to: "Projects".into(),
            read: true,
            delete: true,
            flag: true,
            forward: "bob@work.example".into(),
            ..Default::default()
        };
        work.rules = vec![every, sm_core::Rule { subject: "news".into(), delete: true, ..Default::default() }];
        put_account(&profile, &work).unwrap();
        let accounts = load_accounts(&profile).unwrap();
        assert_eq!(accounts.iter().map(|account| account.icon.as_str()).collect::<Vec<_>>(), ["house", "briefcase"]);
        let services = |account: &AccountConfig| (account.mail, account.calendar, account.contacts);
        assert_eq!((services(&accounts[0]), services(&accounts[1])), ((false, true, false), (true, true, true)));
        assert_eq!(accounts[0].subscriptions, work.subscriptions);
        assert_eq!((&accounts[0].signature, &accounts[0].aliases), (&work.signature, &work.aliases));
        assert_eq!(accounts[0].rules, work.rules);
        assert_eq!(accounts[1], home);
        let text = std::fs::read_to_string(profile.file("accounts.toml")).unwrap();
        assert!(text.starts_with("# my accounts"), "{text}");

        move_account(&profile, "me@home.example", false).unwrap();
        let order = |profile: &Profile| {
            load_accounts(profile).unwrap().into_iter().map(|account| account.name).collect::<Vec<_>>()
        };
        assert_eq!(order(&profile), ["Home", "Work"]);
        move_account(&profile, "me@home.example", false).unwrap();
        assert_eq!(order(&profile), ["Home", "Work"]);
        move_account(&profile, "me@home.example", true).unwrap();
        assert_eq!(order(&profile), ["Work", "Home"]);
        let text = std::fs::read_to_string(profile.file("accounts.toml")).unwrap();
        assert!(text.starts_with("# my accounts"), "{text}");

        remove_account(&profile, "me@work.example").unwrap();
        assert_eq!(load_accounts(&profile).unwrap(), [home]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
