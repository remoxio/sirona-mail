// The keyboard shortcuts, listed; the bindings themselves are in main.rs.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::footer;
use gpui_look::dialogs::window as dialog_window;
use sm_core::l10n::tr;
use sm_core::t;

// "Mod" is Ctrl, or ⌘ on macOS.
const SHORTCUTS: [(&str, &str); 20] = [
    ("Mod+N", "keys.new_mail"),
    ("Mod+Enter", "keys.send"),
    ("Mod+R", "keys.reply"),
    ("Mod+Shift+R", "keys.reply_all"),
    ("Mod+Shift+F", "keys.forward"),
    ("Delete", "keys.delete"),
    ("E", "keys.archive"),
    ("↑ ↓ Home End", "keys.move"),
    ("Shift+↑ ↓", "keys.select_more"),
    ("Mod+A", "keys.select_all"),
    ("Mod+K", "keys.search"),
    ("Mod+1…9", "keys.accounts"),
    ("Mod+0", "keys.switcher"),
    (if cfg!(target_os = "macos") { "Ctrl+1 2 3" } else { "Alt+1 2 3" }, "keys.views"),
    ("Ctrl+Tab", "keys.tabs"),
    ("Mod+W", "keys.close_tab"),
    ("Mod+Alt+1…6", "keys.spans"),
    ("Alt+← →", "keys.step"),
    ("Alt+Home", "keys.today"),
    ("Mod+,", "keys.settings"),
];

pub fn open(window: &mut Window, cx: &mut App) {
    let size = size(px(480.), px(560.));
    dialog_window::show(t!("keys.title"), size, window, cx, |_, _, cx| cx.new(|_| Shortcuts), |_, _, _| false);
}

struct Shortcuts;

impl Render for Shortcuts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modifier = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let rows = SHORTCUTS.iter().map(|(keys, what)| {
            h_flex()
                .py_1()
                .gap_4()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_sm()
                        .font_family("monospace")
                        .child(keys.replace("Mod", modifier)),
                )
                .child(div().text_sm().text_color(muted).child(tr(what)))
        });
        let close = Button::new("keys-close")
            .primary()
            .label(t!("about.close"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        v_flex().gap_3().child(v_flex().id("keys").children(rows)).child(footer(cx).child(close))
    }
}
