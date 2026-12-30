// Printing in the desktop's own print dialog (the xdg print portal); without one the file opens in an app that prints.
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use sm_core::pdf::{self, Place};
use sm_core::{MessageBody, MessageSummary, t};

// A PDF as it is, a picture on a page of its own; anything else opens in its app.
pub fn print_file(file: &Path, window: &mut Window, cx: &mut App) {
    let file = file.to_path_buf();
    let task = cx.background_spawn({
        let file = file.clone();
        async move {
            let name = file.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".pdf") {
                return portal(&file, &name);
            }
            let picture = image::open(&file).map_err(|error| error.to_string())?.to_rgb8();
            let (width, height) = picture.dimensions();
            let page = pdf::of_pictures(&[pdf::Picture { width, height, rgb: picture.into_raw() }], Place::Fit);
            let printable = std::env::temp_dir().join(format!("sironamail-print-{}.pdf", std::process::id()));
            std::fs::write(&printable, page).map_err(|error| error.to_string())?;
            portal(&printable, &name)
        }
    });
    window
        .spawn(cx, async move |cx| {
            if task.await.is_err() {
                let _ = cx.update(|_, cx| cx.open_with_system(&file));
            }
        })
        .detach();
}

// The mail as the reader shows it, light, with its sender, recipients and date over it.
pub fn print_mail(
    message: &MessageSummary,
    body: &MessageBody,
    remote: bool,
    dir: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    let html = sm_core::print::page(message, body, 0);
    let title = message.subject.clone();
    // Without the portal the PDF opens in the system's viewer, which prints too.
    let task = cx.background_spawn(async move {
        let failed = |error: std::io::Error| Err(error.to_string());
        let options = sm_html::Options { width: 794., scale: 2., dark: false, remote, zoom: 1. };
        let mut page = sm_html::render(&html, &options);
        if let Some(drawn) = page.loading {
            sm_html::wait_for_pictures(drawn, Duration::from_secs(10));
            page = sm_html::render(&html, &options);
        }
        let rgba: Vec<u8> = page.tiles.into_iter().flat_map(|tile| tile.rgba).collect();
        let file = dir.join(format!("print-{}.pdf", std::process::id()));
        if let Err(error) = std::fs::create_dir_all(&dir) {
            return failed(error);
        }
        if let Err(error) = std::fs::write(&file, pdf::of_pictures(&pdf::pages_of(page.width, &rgba), Place::Top)) {
            return failed(error);
        }
        Ok(portal(&file, &title).err().map(|_| file))
    });
    window
        .spawn(cx, async move |cx| match task.await {
            Ok(None) => {}
            Ok(Some(file)) => {
                let _ = cx.update(|_, cx| cx.open_with_system(&file));
            }
            Err(problem) => {
                let problem = t!("print.write_failed", reason = problem);
                let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
            }
        })
        .detach();
}

// The portal's dialog first, then the print with its answer; an error or no portal opens the PDF instead.
#[cfg(target_os = "linux")]
fn portal(file: &Path, title: &str) -> Result<(), String> {
    use std::collections::HashMap;
    use std::os::fd::AsFd;
    use zbus::zvariant::{OwnedValue, Value};
    let bus = zbus::blocking::Connection::session().map_err(|error| error.to_string())?;
    // Listened to before asking, under a name picked here, so a quick answer is not missed.
    let sender = bus.unique_name().map(|name| name.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let call =
        |method: &str, token: &str, body: &dyn erased::Body| -> Result<(u32, HashMap<String, OwnedValue>), String> {
            let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let proxy = zbus::blocking::Proxy::new(
                &bus,
                "org.freedesktop.portal.Desktop",
                request,
                "org.freedesktop.portal.Request",
            )
            .map_err(|error| error.to_string())?;
            let mut answers = proxy.receive_signal("Response").map_err(|error| error.to_string())?;
            body.call(&bus, method).map_err(|error| error.to_string())?;
            let answer = answers.next().ok_or("no answer")?;
            answer.body().deserialize().map_err(|error| error.to_string())
        };
    static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let asked = ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tokens = [format!("sironaprep{asked}"), format!("sironaprint{asked}")];
    let none: HashMap<&str, Value> = HashMap::new();
    let ask = HashMap::from([("handle_token", Value::from(tokens[0].as_str()))]);
    let (code, results) = call("PreparePrint", &tokens[0], &("", title, none.clone(), none, ask))?;
    match code {
        0 => {}
        1 => return Ok(()),
        _ => return Err(format!("the print dialog answered {code}")),
    }
    let token = results.get("token").and_then(|token| u32::try_from(token).ok()).ok_or("no print token")?;
    let opened = std::fs::File::open(file).map_err(|error| error.to_string())?;
    let fd = zbus::zvariant::Fd::from(opened.as_fd());
    let options = HashMap::from([("token", Value::from(token)), ("handle_token", Value::from(tokens[1].as_str()))]);
    match call("Print", &tokens[1], &("", title, fd, options))?.0 {
        0 | 1 => Ok(()),
        code => Err(format!("printing answered {code}")),
    }
}

// The portal's two calls take different arguments; this sends either.
#[cfg(target_os = "linux")]
mod erased {
    pub trait Body {
        fn call(&self, bus: &zbus::blocking::Connection, method: &str) -> zbus::Result<zbus::Message>;
    }

    impl<T: serde::Serialize + zbus::zvariant::DynamicType> Body for T {
        fn call(&self, bus: &zbus::blocking::Connection, method: &str) -> zbus::Result<zbus::Message> {
            let (service, path) = ("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop");
            bus.call_method(Some(service), path, Some("org.freedesktop.portal.Print"), method, self)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn portal(_: &Path, _: &str) -> Result<(), String> {
    Err("no print portal".into())
}
