// Mail held for Undo or sent later; kept on this computer until the server takes it.
use serde::{Deserialize, Serialize};

use crate::Outgoing;
use crate::respond::Draft;

// Seconds Undo may be offered for.
pub const UNDO_CHOICES: [u32; 5] = [0, 5, 10, 20, 30];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scheduled {
    // Unique among the kept ones: the time it was handed over, in milliseconds.
    pub id: i64,
    // The account's address.
    pub account: String,
    pub at: i64,
    // Chosen by the user, not only held for Undo.
    #[serde(default)]
    pub later: bool,
    pub message: Outgoing,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Outbox {
    #[serde(default)]
    pub mail: Vec<Scheduled>,
}

impl Outbox {
    // Those whose time came and are not already on their way.
    pub fn due(&self, now: i64, going: &[i64]) -> Vec<Scheduled> {
        let due = self.mail.iter().filter(|kept| kept.at <= now && !going.contains(&kept.id));
        due.cloned().collect()
    }

    pub fn take(&mut self, id: i64) -> Option<Scheduled> {
        let at = self.mail.iter().position(|kept| kept.id == id)?;
        Some(self.mail.remove(at))
    }

    // Opening its draft calls sending it later off.
    pub fn take_draft(&mut self, draft: &str) -> Option<Scheduled> {
        let id = self.mail.iter().find(|kept| kept.message.draft.as_deref() == Some(draft))?.id;
        self.take(id)
    }
}

// Back in a new message window, as it was.
pub fn reopened(message: &Outgoing) -> Draft {
    Draft {
        to: message.to.clone(),
        cc: message.cc.clone(),
        bcc: message.bcc.clone(),
        subject: message.subject.clone(),
        text: message.text.clone(),
        original: message.original.clone(),
        came_to: Some(message.from.address.clone()),
        draft: message.draft.clone(),
        files: message.files.clone(),
        receipt: message.receipt,
        signed: true,
        rich: message
            .html
            .as_deref()
            .map(crate::rich::from_html)
            .filter(|(text, _)| *text == message.text)
            .map(|(_, rich)| rich)
            .unwrap_or_default(),
        font: message.html.as_deref().map(crate::rich::font_of),
        ..Draft::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(id: i64, at: i64, draft: &str) -> Scheduled {
        let message = Outgoing { subject: "Plan".into(), draft: Some(draft.into()), ..Outgoing::default() };
        Scheduled { id, account: "me@example.com".into(), at, later: true, message }
    }

    #[test]
    fn hands_out_what_is_due_once_and_survives_a_restart() {
        let mut outbox = Outbox { mail: vec![kept(1, 100, "d1"), kept(2, 300, "d2")] };
        assert_eq!(outbox.due(200, &[]).iter().map(|kept| kept.id).collect::<Vec<_>>(), [1]);
        assert!(outbox.due(200, &[1]).is_empty());
        let text = toml::to_string(&outbox).unwrap();
        let back: Outbox = toml::from_str(&text).unwrap();
        assert_eq!(back.mail, outbox.mail);
        assert_eq!(outbox.take_draft("d2").map(|kept| kept.id), Some(2));
        assert_eq!(reopened(&outbox.mail[0].message).subject, "Plan");
    }
}
