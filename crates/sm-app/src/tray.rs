// The system tray icon: a click opens the window, its menu writes a mail or quits.
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use gpui_kit::*;

use crate::MailWindow;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAct {
    Show,
    NewMail,
    Quit,
}

pub struct Tray {
    acts: Sender<TrayAct>,
    // The running icon's tooltip updates; none when off.
    shown: Option<Sender<String>>,
}

impl Global for Tray {}

impl Tray {
    pub fn new() -> (Self, Receiver<TrayAct>) {
        let (acts, asked) = channel();
        (Self { acts, shown: None }, asked)
    }

    pub fn set(&mut self, on: bool, tip: String) {
        match on {
            true if self.shown.is_none() => self.shown = start(self.acts.clone(), tip),
            false => self.shown = None,
            _ => self.show(tip),
        }
    }

    pub fn show(&self, tip: String) {
        if let Some(shown) = &self.shown {
            let _ = shown.send(tip);
        }
    }
}

pub fn listen(asked: Receiver<TrayAct>, window: AnyWindowHandle, mail: WeakEntity<MailWindow>, cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            while let Ok(act) = asked.try_recv() {
                let done = window.update(cx, |_, window, cx| {
                    window.activate_window();
                    mail.update(cx, |mail, cx| match act {
                        TrayAct::Show => {}
                        TrayAct::NewMail => mail.compose(None, window, cx),
                        TrayAct::Quit => {
                            if mail.may_quit(window, cx) {
                                window.remove_window();
                            }
                        }
                    })
                });
                if !matches!(done, Ok(Ok(()))) {
                    return;
                }
            }
        }
    })
    .detach();
}

#[cfg(target_os = "linux")]
use linux::start;

// shortcut: macOS and Windows have no tray icon yet; GPUI has no status item call.
#[cfg(not(target_os = "linux"))]
fn start(_: Sender<TrayAct>, _: String) -> Option<Sender<String>> {
    None
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex, PoisonError};

    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    use super::TrayAct;

    const ITEM: &str = "/StatusNotifierItem";
    const MENU: &str = "/MenuBar";
    type Pixmap = Vec<(i32, i32, Vec<u8>)>;
    type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

    // StatusNotifierItem, which KDE's panel and most others show.
    struct Item {
        tip: Arc<Mutex<String>>,
        icon: Pixmap,
        acts: Sender<TrayAct>,
    }

    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl Item {
        #[zbus(property)]
        fn category(&self) -> &str {
            "Communications"
        }

        #[zbus(property)]
        fn id(&self) -> &str {
            "sironamail"
        }

        #[zbus(property)]
        fn title(&self) -> &str {
            "Sirona Mail"
        }

        #[zbus(property)]
        fn status(&self) -> &str {
            "Active"
        }

        #[zbus(property)]
        fn icon_name(&self) -> &str {
            "sironamail"
        }

        #[zbus(property)]
        fn icon_pixmap(&self) -> Pixmap {
            self.icon.clone()
        }

        #[zbus(property)]
        fn tool_tip(&self) -> (String, Pixmap, String, String) {
            let tip = self.tip.lock().unwrap_or_else(PoisonError::into_inner).clone();
            (String::new(), Vec::new(), "Sirona Mail".into(), tip)
        }

        #[zbus(property)]
        fn item_is_menu(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn menu(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from(MENU).expect("a valid path")
        }

        fn activate(&self, _x: i32, _y: i32) {
            let _ = self.acts.send(TrayAct::Show);
        }

        fn secondary_activate(&self, _x: i32, _y: i32) {
            let _ = self.acts.send(TrayAct::NewMail);
        }

        fn context_menu(&self, _x: i32, _y: i32) {}

        fn scroll(&self, _delta: i32, _orientation: &str) {}
    }

    const ENTRIES: [(i32, Option<TrayAct>); 4] =
        [(1, Some(TrayAct::Show)), (2, Some(TrayAct::NewMail)), (3, None), (4, Some(TrayAct::Quit))];

    fn value(value: Value<'_>) -> OwnedValue {
        OwnedValue::try_from(value).expect("plain values own")
    }

    fn entry(id: i32, labels: &[String; 3]) -> HashMap<String, OwnedValue> {
        match id {
            1 => HashMap::from([("label".into(), value(Value::from(labels[0].as_str())))]),
            2 => HashMap::from([("label".into(), value(Value::from(labels[1].as_str())))]),
            3 => HashMap::from([("type".into(), value(Value::from("separator")))]),
            _ => HashMap::from([("label".into(), value(Value::from(labels[2].as_str())))]),
        }
    }

    pub(super) fn layout(labels: &[String; 3]) -> Layout {
        let children = ENTRIES
            .iter()
            .map(|(id, _)| value(Value::from((*id, entry(*id, labels), Vec::<OwnedValue>::new()))))
            .collect();
        (0, HashMap::from([("children-display".into(), value(Value::from("submenu")))]), children)
    }

    pub(super) fn act(id: i32) -> Option<TrayAct> {
        ENTRIES.iter().find(|(entry, _)| *entry == id).and_then(|(_, act)| *act)
    }

    // com.canonical.dbusmenu, the menu the panel draws for the icon.
    struct Menu {
        labels: [String; 3],
        acts: Sender<TrayAct>,
    }

    #[zbus::interface(name = "com.canonical.dbusmenu")]
    impl Menu {
        fn get_layout(&self, _parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Layout) {
            (1, layout(&self.labels))
        }

        fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, HashMap<String, OwnedValue>)> {
            ids.into_iter()
                .filter(|id| act(*id).is_some() || *id == 3)
                .map(|id| (id, entry(id, &self.labels)))
                .collect()
        }

        fn get_property(&self, id: i32, name: String) -> OwnedValue {
            entry(id, &self.labels).remove(&name).unwrap_or_else(|| value(Value::from("")))
        }

        fn event(&self, id: i32, event: String, _data: OwnedValue, _time: u32) {
            if let Some(act) = act(id).filter(|_| event == "clicked") {
                let _ = self.acts.send(act);
            }
        }

        fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
            for (id, event, data, time) in events {
                self.event(id, event, data, time);
            }
            Vec::new()
        }

        fn about_to_show(&self, _id: i32) -> bool {
            false
        }

        fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
            (Vec::new(), Vec::new())
        }

        #[zbus(property)]
        fn version(&self) -> u32 {
            3
        }

        #[zbus(property)]
        fn text_direction(&self) -> &str {
            "ltr"
        }

        #[zbus(property)]
        fn status(&self) -> &str {
            "normal"
        }

        #[zbus(property)]
        fn icon_theme_path(&self) -> Vec<String> {
            Vec::new()
        }
    }

    // ARGB in network byte order, as the specification wants.
    fn pixmap() -> Pixmap {
        let png = include_bytes!("../../../assets/icons/sirona-mail-64.png");
        let Ok(icon) = image::load_from_memory_with_format(png, image::ImageFormat::Png) else { return Vec::new() };
        let icon = icon.into_rgba8();
        let argb = icon.pixels().flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]]).collect();
        vec![(icon.width() as i32, icon.height() as i32, argb)]
    }

    // shortcut: a panel restarted later doesn't get the icon again until the next start.
    pub(super) fn start(acts: Sender<TrayAct>, tip: String) -> Option<Sender<String>> {
        let labels = [sm_core::t!("tray.open"), sm_core::t!("tray.new_mail"), sm_core::t!("tray.quit")];
        let (send, tips) = channel::<String>();
        std::thread::spawn(move || {
            let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
            let shared = Arc::new(Mutex::new(tip));
            let item = Item { tip: shared.clone(), icon: pixmap(), acts: acts.clone() };
            let built = zbus::blocking::connection::Builder::session()
                .and_then(|builder| builder.name(name.as_str()))
                .and_then(|builder| builder.serve_at(ITEM, item))
                .and_then(|builder| builder.serve_at(MENU, Menu { labels, acts }))
                .and_then(|builder| builder.build());
            let bus = match built {
                Ok(bus) => bus,
                Err(error) => return eprintln!("the tray icon could not be shown: {error}"),
            };
            let watcher = Some("org.kde.StatusNotifierWatcher");
            let asked =
                bus.call_method(watcher, "/StatusNotifierWatcher", watcher, "RegisterStatusNotifierItem", &name);
            if let Err(error) = asked {
                eprintln!("no system tray to show the icon in: {error}");
            }
            // Ends, and the icon goes, when the app turns it off.
            for tip in tips {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = tip;
                let _ = bus.emit_signal(None::<&str>, ITEM, "org.kde.StatusNotifierItem", "NewToolTip", &());
            }
        });
        Some(send)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::TrayAct;
    use super::linux::{act, layout};

    #[test]
    fn the_menu_lists_its_entries_and_maps_clicks() {
        let (root, _, children) = layout(&["Open".into(), "New".into(), "Quit".into()]);
        assert_eq!((root, children.len()), (0, 4));
        assert_eq!(act(1), Some(TrayAct::Show));
        assert_eq!(act(3), None);
        assert_eq!(act(4), Some(TrayAct::Quit));
    }
}
