use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use sm_engine::{MasterError, Vault};

use crate::MailWindow;

#[derive(Clone, Copy, PartialEq)]
pub enum Ask {
    Unlock,
    Set,
    Change,
    Remove,
}

type Done = Rc<dyn Fn(&mut Window, &mut App)>;

impl Ask {
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Unlock | Self::Remove => &["Master password"],
            Self::Set => &["New password", "Repeat it"],
            Self::Change => &["Current password", "New password", "Repeat it"],
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Unlock => "Unlock your profile",
            Self::Set => "Set master password",
            Self::Change => "Change master password",
            Self::Remove => "Remove master password",
        }
    }

    fn button(self) -> &'static str {
        match self {
            Self::Unlock => "Unlock",
            Self::Set => "Set password",
            Self::Change => "Change password",
            Self::Remove => "Remove password",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Self::Unlock => "Enter the master password of this profile to use its saved sign-ins.",
            Self::Set | Self::Change => {
                "It locks your saved sign-ins. After restoring this profile on a new system, you enter it once and continue where you left off. It cannot be recovered if you forget it."
            }
            Self::Remove => "Saved sign-ins then work only on this computer.",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Unlock => "Saved sign-ins unlocked.",
            Self::Set => "Master password set.",
            Self::Change => "Master password changed.",
            Self::Remove => "Master password removed.",
        }
    }
}

fn problem(error: MasterError) -> &'static str {
    match error {
        MasterError::Wrong => "That is not the master password.",
        MasterError::TooShort => "At least 8 characters.",
        MasterError::Failed => "The profile could not be saved.",
    }
}

pub fn ask(
    what: Ask,
    vault: Arc<Vault>,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(&mut Window, &mut App) + 'static,
) {
    let done: Done = Rc::new(done);
    let height = 210. + 45. * what.fields().len() as f32;
    let build = move |main, window: &mut Window, cx: &mut App| {
        let fields: Vec<(&'static str, Entity<InputState>)> =
            what.fields().iter().map(|label| (*label, cx.new(|cx| InputState::new(window, cx).masked(true)))).collect();
        let first = fields[0].1.clone();
        window.defer(cx, move |window, cx| first.update(cx, |input, cx| input.focus(window, cx)));
        cx.new(|_| MasterDialog { what, vault, fields, problem: None, working: false, done, main })
    };
    let ok = |view: &Entity<MasterDialog>, window: &mut Window, cx: &mut App| {
        view.update(cx, |this, cx| this.finish(window, cx));
        false
    };
    dialog_window::show(what.title().into(), size(px(480.), px(height)), window, cx, build, ok);
}

struct MasterDialog {
    what: Ask,
    vault: Arc<Vault>,
    fields: Vec<(&'static str, Entity<InputState>)>,
    problem: Option<&'static str>,
    working: bool,
    done: Done,
    main: Option<Main>,
}

impl MasterDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let typed: Vec<String> = self.fields.iter().map(|(_, input)| input.read(cx).value().to_string()).collect();
        let new = matches!(self.what, Ask::Set | Ask::Change).then(|| &typed[typed.len() - 2..]);
        if let Some([new, again]) = new
            && new != again
        {
            self.problem = Some("The two passwords differ.");
            return cx.notify();
        }
        self.problem = None;
        self.working = true;
        cx.notify();
        let (what, vault) = (self.what, self.vault.clone());
        let work = cx.background_spawn(async move {
            let first = typed[0].as_str();
            match what {
                Ask::Unlock => vault.unlock(first),
                Ask::Set => vault.set_master(None, Some(first)),
                Ask::Change => vault.set_master(Some(first), Some(&typed[1])),
                Ask::Remove => vault.set_master(Some(first), None),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let worked = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.working = false;
                match worked {
                    Ok(()) => closed(this.main, this.done.clone(), Some(this.what.done()), window, cx),
                    Err(error) => {
                        this.problem = Some(problem(error));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn forget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (main, done, vault) = (self.main, self.done.clone(), self.vault.clone());
        let text = "Your accounts, mail and settings stay; you sign in to each account again.";
        dialog_window::question(
            "Forget the saved sign-ins?".into(),
            text.into(),
            "Forget sign-ins".into(),
            true,
            window,
            cx,
            move |window, cx| {
                vault.forget_secrets();
                closed(main, done.clone(), None, window, cx);
            },
        );
    }
}

fn closed(main: Option<Main>, done: Done, text: Option<&'static str>, window: &mut Window, cx: &mut App) {
    dialog_window::close(window, cx);
    dialog_window::answer(main, window, cx, move |window, cx| {
        if let Some(text) = text {
            window.push_notification(Notification::success(text), cx);
        }
        done(window, cx);
    });
}

impl Render for MasterDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let field = |(label, input): &(&'static str, Entity<InputState>)| {
            h_flex()
                .gap_3()
                .child(div().w(px(150.)).flex_none().child(*label))
                .child(div().flex_1().child(Input::new(input)))
        };
        let label = if self.working { "Working…" } else { self.what.button() };
        let ok = Button::new("master-ok")
            .primary()
            .label(label)
            .min_w(px(80.))
            .on_click(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let forget = (self.what == Ask::Unlock).then(|| {
            let button = Button::new("master-forgot")
                .outline()
                .label("I forgot it")
                .min_w(px(80.))
                .disabled(self.working)
                .on_click(cx.listener(|this, _, window, cx| this.forget(window, cx)));
            (Role::Other, button)
        });
        let cancel = Button::new("master-cancel")
            .outline()
            .label("Cancel")
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        v_flex()
            .w_full()
            .gap_3()
            .text_sm()
            .child(div().whitespace_normal().text_color(muted).child(self.what.about()))
            .children(self.fields.iter().map(field))
            .children(self.problem.map(|problem| div().whitespace_normal().text_color(danger).child(problem)))
            .child(responses(cx, [(Role::Main, ok)].into_iter().chain(forget).chain([(Role::Dismiss, cancel)])))
    }
}

impl MailWindow {
    pub fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Back up here".into()),
        });
        let (profile, store) = (self.profile.clone(), self.engine.store());
        cx.spawn_in(window, async move |_, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    let problem = format!("The folder picker could not be opened: {error}");
                    let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
                    None
                }
                _ => None,
            };
            let Some(folder) = folder else { return };
            let result = cx.background_spawn(async move { profile.backup(store.as_deref(), &folder) }).await;
            let _ = cx.update(|window, cx| {
                let note = match result {
                    Ok(target) => Notification::success(format!("Profile backed up to {}", target.display())),
                    Err(problem) => Notification::error(format!("The backup failed: {problem}")),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }
}
