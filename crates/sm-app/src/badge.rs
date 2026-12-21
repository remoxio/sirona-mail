// The unread count on the app's taskbar or dock icon.
use sm_core::{Account, FolderRole};

// Unread in the Inboxes of all accounts.
pub fn unread(accounts: &[Account]) -> u32 {
    accounts
        .iter()
        .flat_map(|account| &account.folders)
        .filter(|f| f.role == Some(FolderRole::Inbox))
        .map(|f| f.unread)
        .sum()
}

#[cfg(target_os = "linux")]
pub use linux::Badge;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::sync::mpsc::{Sender, channel};

    use zbus::zvariant::Value;

    // Unity's launcher entry, which KDE's task manager and GNOME's docks show too.
    pub struct Badge(Sender<u32>);

    impl gpui_kit::Global for Badge {}

    impl Badge {
        pub fn start() -> Self {
            let (send, counts) = channel::<u32>();
            std::thread::spawn(move || {
                let Ok(bus) = zbus::blocking::Connection::session() else { return };
                for count in counts {
                    let properties = HashMap::from([
                        ("count", Value::from(i64::from(count))),
                        ("count-visible", Value::from(count > 0)),
                    ]);
                    let sent = bus.emit_signal(
                        None::<&str>,
                        "/com/sironamail/badge",
                        "com.canonical.Unity.LauncherEntry",
                        "Update",
                        &("application://sironamail.desktop", properties),
                    );
                    if let Err(error) = sent {
                        eprintln!("the unread count could not be shown: {error}");
                    }
                }
            });
            Self(send)
        }

        pub fn show(&self, count: u32) {
            let _ = self.0.send(count);
        }
    }
}

// shortcut: macOS and Windows show no count yet; GPUI has no dock badge call.
#[cfg(not(target_os = "linux"))]
pub struct Badge;

#[cfg(not(target_os = "linux"))]
impl gpui_kit::Global for Badge {}

#[cfg(not(target_os = "linux"))]
impl Badge {
    pub fn start() -> Self {
        Self
    }

    pub fn show(&self, _: u32) {}
}

#[cfg(test)]
mod tests {
    use sm_core::{Account, Folder, FolderRole};

    #[test]
    fn counts_unread_in_the_inboxes_only() {
        let folder = |role, unread| Folder {
            id: String::new(),
            name: String::new(),
            role,
            unread,
            total: 9,
            children: Vec::new(),
        };
        let account =
            |folders| Account { name: String::new(), address: String::new(), color: 0, icon: String::new(), folders };
        let accounts = [
            account(vec![folder(Some(FolderRole::Inbox), 2), folder(Some(FolderRole::Junk), 5)]),
            account(vec![folder(Some(FolderRole::Inbox), 3), folder(None, 1)]),
        ];
        assert_eq!(super::unread(&accounts), 5);
    }
}
