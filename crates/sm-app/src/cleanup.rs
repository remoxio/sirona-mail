// Trash and Junk emptied of mail kept there past the chosen days.
use std::collections::BTreeMap;

use sm_core::cleanup::{self, Seen};
use sm_core::{FolderRole, MessageSummary};
use sm_engine::Command;

use crate::{MailWindow, folder_tree};

pub const SEEN: &str = "seen.toml";

// By "address folder".
pub type Bins = BTreeMap<String, Seen>;

const BINS: [FolderRole; 2] = [FolderRole::Trash, FolderRole::Junk];

impl MailWindow {
    pub fn clean_up(&mut self, account: usize, folder: &str, list: &[MessageSummary]) {
        let days = self.settings.empty_after;
        if days == 0 || !self.role_of_in(account, folder).is_some_and(|role| BINS.contains(&role)) {
            return;
        }
        let seen = self.seen.entry(format!("{} {folder}", self.address(account))).or_default();
        let before = seen.clone();
        let gone = cleanup::expired(seen, list, chrono::Local::now().timestamp(), days);
        let changed = *seen != before;
        if !gone.is_empty() {
            self.engine.send(account, Command::Delete(folder.to_string(), gone));
            self.engine.send(account, Command::Messages(folder.to_string()));
        }
        if changed {
            // shortcut: a failed save only restarts the count; no window here to tell.
            let _ = sm_engine::save_state(&self.profile, SEEN, &self.seen);
        }
    }

    // On the quarter-hour tick, so bins nobody opens are looked at too.
    pub fn look_in_bins(&self) {
        if self.settings.empty_after == 0 {
            return;
        }
        for (at, account) in self.accounts.iter().enumerate() {
            for role in BINS {
                if let Some(bin) = folder_tree::with_role(&account.folders, role) {
                    self.engine.send(at, Command::Messages(bin.id.clone()));
                }
            }
        }
    }

    fn role_of_in(&self, account: usize, folder: &str) -> Option<FolderRole> {
        let folders = &self.accounts.get(account)?.folders;
        BINS.into_iter().find(|role| folder_tree::with_role(folders, *role).is_some_and(|bin| bin.id == folder))
    }
}
