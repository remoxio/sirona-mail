use gpui_kit::{App, Bounds, DisplayId, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};
use sm_engine::Profile;

const FILE: &str = "window.toml";
const MIN_SIZE: (f32, f32) = (800., 500.);

// Spark Commander's format: logical px, display by UUID.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct WindowPlace {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
    display: Option<String>,
}

pub fn save(profile: &Profile, window: &Window, cx: &App) -> std::io::Result<()> {
    let place = place_of(kept_bounds(window, cx), display_uuid(window, cx));
    let text = toml::to_string(&place).map_err(std::io::Error::other)?;
    sm_engine::write_atomic(&profile.file(FILE), text.as_bytes(), false)
}

pub fn load(profile: &Profile, cx: &App) -> Option<(WindowBounds, Option<DisplayId>)> {
    placed(toml::from_str(&std::fs::read_to_string(profile.file(FILE)).ok()?).ok()?, cx)
}

// None if no display shows it any more.
fn placed(place: WindowPlace, cx: &App) -> Option<(WindowBounds, Option<DisplayId>)> {
    let bounds = Bounds {
        origin: point(px(place.x), px(place.y)),
        size: size(px(place.width.max(MIN_SIZE.0)), px(place.height.max(MIN_SIZE.1))),
    };
    let displays = cx.displays();
    let display = place
        .display
        .as_deref()
        .and_then(|uuid| displays.iter().find(|display| display.uuid().is_ok_and(|id| id.to_string() == uuid)));
    let shown = match display {
        // macOS: display-relative; others: desktop.
        Some(display) if cfg!(target_os = "macos") => {
            Bounds::new(point(px(0.), px(0.)), display.bounds().size).intersects(&bounds)
        }
        Some(display) => display.bounds().intersects(&bounds),
        None => displays.iter().any(|display| display.bounds().intersects(&bounds)),
    };
    let bounds = match place.maximized {
        true => WindowBounds::Maximized(bounds),
        false => WindowBounds::Windowed(bounds),
    };
    (shown && place.width > 0.).then(|| (bounds, display.map(|display| display.id())))
}

// Full screen comes back maximized.
fn place_of(bounds: WindowBounds, display: Option<String>) -> WindowPlace {
    let (maximized, bounds) = match bounds {
        WindowBounds::Windowed(bounds) => (false, bounds),
        WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (true, bounds),
    };
    let (origin, size) = (bounds.origin, bounds.size);
    WindowPlace {
        x: origin.x.into(),
        y: origin.y.into(),
        width: size.width.into(),
        height: size.height.into(),
        maximized,
        display,
    }
}

// X11: the window manager adds the frame back.
fn kept_bounds(window: &Window, cx: &App) -> WindowBounds {
    match cx.compositor_name() {
        "X11" => window.inner_window_bounds(),
        _ => window.window_bounds(),
    }
}

fn display_uuid(window: &Window, cx: &App) -> Option<String> {
    Some(window.display(cx)?.uuid().ok()?.to_string())
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, WindowBounds, point, px, size};

    use super::{WindowPlace, place_of};

    #[test]
    fn keeps_the_window_place_through_its_file() {
        let bounds = Bounds { origin: point(px(120.), px(-40.5)), size: size(px(1280.), px(800.)) };
        let display = Some("2a0c3f8e-5c1d-4b6e-9f0a-1b2c3d4e5f60".to_owned());
        let windowed = place_of(WindowBounds::Windowed(bounds), display.clone());
        assert_eq!((windowed.x, windowed.y, windowed.width, windowed.height), (120., -40.5, 1280., 800.));
        assert!(!windowed.maximized);
        assert!(place_of(WindowBounds::Fullscreen(bounds), None).maximized);
        let text = toml::to_string(&windowed).unwrap();
        assert_eq!(toml::from_str::<WindowPlace>(&text).unwrap(), windowed, "{text}");
    }
}
