// Printing in the desktop's own print dialog (the xdg print portal); without one the file opens in an app that prints.
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use gpui_web::{WebView, WebViewEvent};
use sm_core::{MessageBody, MessageSummary, pdf, t};

use crate::html_view::{Report, SCRIPT, What, pictures, template};
use crate::web::{self, call};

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
            let page = pdf::of_picture(&pdf::Picture { width, height, rgb: picture.into_raw() });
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

// The mail on its page, light, with its sender, recipients and date over it.
pub fn print_mail(
    message: &MessageSummary,
    body: &MessageBody,
    remote: bool,
    dir: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    let failed = |problem: String, window: &mut Window, cx: &mut App| {
        window.push_notification(Notification::error(t!("print.write_failed", reason = problem)), cx)
    };
    let (html, title) = (sm_core::print::page(message, body, None), message.subject.clone());
    let file = dir.join(format!("print-{}.pdf", std::process::id()));
    if let Err(error) = std::fs::create_dir_all(&dir) {
        return failed(error.to_string(), window, cx);
    }
    let Some(view) = web::open(&template(remote, white()), pictures(remote), cx) else {
        return failed(t!("composer.no_editor"), window, cx);
    };
    // Kept until its PDF is written; asked for once, with the pictures in or after ten seconds.
    let (mut kept, asked) = (Some(view.clone()), Rc::new(Cell::new(false)));
    let print = {
        let file = file.clone();
        move |view: &Entity<WebView>, cx: &App| {
            if !asked.replace(true) {
                view.read(cx).print_pdf(&file);
            }
        }
    };
    let events = window.subscribe(&view, cx, move |view, event: &WebViewEvent, window, cx| match event {
        WebViewEvent::Loaded => {
            let look = serde_json::json!({ "dark": false, "zoom": 1, "top": 0, "printed": true });
            view.read(cx).run(SCRIPT);
            view.read(cx).run(&call!("open", 1, html, look));
            let (view, print) = (view.downgrade(), print.clone());
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(10)).await;
                let _ = view.update(cx, |_, cx| {
                    let view = cx.entity();
                    cx.defer(move |cx| print(&view, cx));
                });
            })
            .detach();
        }
        WebViewEvent::Message(message) => {
            if let Ok(Report { what: What::Loaded, .. }) = serde_json::from_str(message) {
                print(&view, cx);
            }
        }
        WebViewEvent::Printed(true) => {
            kept = None;
            // Without the portal the PDF opens in the system's viewer, which prints too.
            let (file, title) = (file.clone(), title.clone());
            let task = cx.background_spawn(async move { portal(&file, &title).err().map(|_| file) });
            cx.spawn(async move |cx| {
                if let Some(file) = task.await {
                    cx.update(|cx| cx.open_with_system(&file));
                }
            })
            .detach();
        }
        WebViewEvent::Printed(false) | WebViewEvent::Crashed if kept.take().is_some() => {
            failed(file.display().to_string(), window, cx)
        }
        _ => {}
    });
    events.detach();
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
