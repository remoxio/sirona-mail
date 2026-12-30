use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sm_engine::Profile;

const FILE: &str = "session.toml";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Mail,
    Calendar,
    People,
    Tasks,
    Notes,
}

// Where the user left an account; ids are the server's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    // The module it was left in.
    pub view: Option<View>,
    pub folder: Option<String>,
    pub message: Option<String>,
    pub list: f32,
    pub reading: f32,
    pub week: Option<NaiveDate>,
    pub span: sm_core::dates::Span,
    pub grid: Option<f32>,
    // Calendars left out of the week, by id.
    pub hidden: Vec<String>,
    pub contact: Option<String>,
    pub contacts: f32,
    // Message tabs; tab 0 is the list's message.
    pub tabs: Vec<Tab>,
    pub tab: usize,
    // Messages being written in tabs, opened again with the account.
    pub drafts: Vec<sm_core::respond::Draft>,
    // The one of them that was open.
    pub draft: Option<usize>,
}

// Enough to show the tab before its list loads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tab {
    pub folder: String,
    pub id: String,
    pub from: String,
    pub subject: String,
    pub date: i64,
    pub unread: bool,
    pub reading: f32,
    // An attachment's tab, never saved.
    #[serde(skip)]
    pub attachment: Option<gpui_kit::Entity<crate::preview_dialog::AttachmentView>>,
    // A message being written, never saved: it keeps its draft itself.
    #[serde(skip)]
    pub writing: Option<gpui_kit::Entity<crate::composer::Composer>>,
}

// Places keyed by address, so reordering accounts is safe.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub account: Option<String>,
    pub view: View,
    pub places: BTreeMap<String, Place>,
}

pub fn load(profile: &Profile) -> Session {
    let text = std::fs::read_to_string(profile.file(FILE)).unwrap_or_default();
    toml::from_str(&text).unwrap_or_default()
}

pub fn save(profile: &Profile, session: &Session) -> std::io::Result<()> {
    let text = toml::to_string(session).map_err(std::io::Error::other)?;
    sm_engine::write_atomic(&profile.file(FILE), text.as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_accounts_place_through_its_file() {
        let place = Place {
            folder: Some("INBOX/Projects".into()),
            message: Some("AAMkAD=".into()),
            list: -120.,
            week: NaiveDate::from_ymd_opt(2026, 11, 30),
            hidden: vec!["Work".into()],
            tabs: vec![Tab { folder: "INBOX".into(), id: "42".into(), subject: "Hi".into(), ..Tab::default() }],
            tab: 1,
            ..Place::default()
        };
        let session = Session {
            account: Some("a@outlook.com".into()),
            view: View::Calendar,
            places: BTreeMap::from([("a@outlook.com".into(), place)]),
        };
        let text = toml::to_string(&session).unwrap();
        assert_eq!(toml::from_str::<Session>(&text).unwrap(), session);
        assert_eq!(toml::from_str::<Session>("view = \"sideways\"").ok(), None);
        assert_eq!(toml::from_str::<Session>("").unwrap(), Session::default());
    }
}
