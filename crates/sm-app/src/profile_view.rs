use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use sm_core::l10n::tr;
use sm_core::t;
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
    // Keys of the fields' labels.
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Unlock | Self::Remove => &["profile.field.master"],
            Self::Set => &["profile.field.new", "profile.field.repeat"],
            Self::Change => &["profile.field.current", "profile.field.new", "profile.field.repeat"],
        }
    }

    fn title(self) -> String {
        match self {
            Self::Unlock => t!("profile.unlock.title"),
            Self::Set => t!("profile.set.title"),
            Self::Change => t!("profile.change.title"),
            Self::Remove => t!("profile.remove.title"),
        }
    }

    fn button(self) -> String {
        match self {
            Self::Unlock => t!("profile.unlock.button"),
            Self::Set => t!("profile.set.button"),
            Self::Change => t!("profile.change.button"),
            Self::Remove => t!("profile.remove.button"),
        }
    }

    fn about(self) -> String {
        match self {
            Self::Unlock => t!("profile.unlock.about"),
            Self::Set | Self::Change => t!("profile.set.about"),
            Self::Remove => t!("profile.remove.about"),
        }
    }

    fn done(self) -> String {
        match self {
            Self::Unlock => t!("profile.unlock.done"),
            Self::Set => t!("profile.set.done"),
            Self::Change => t!("profile.change.done"),
            Self::Remove => t!("profile.remove.done"),
        }
    }
}

fn problem(error: MasterError) -> String {
    match error {
        MasterError::Wrong => t!("profile.problem.wrong"),
        MasterError::TooShort => t!("profile.problem.too_short"),
        MasterError::Failed => t!("profile.problem.not_saved"),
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
    dialog_window::show(what.title(), size(px(480.), px(height)), window, cx, build, ok);
}

struct MasterDialog {
    what: Ask,
    vault: Arc<Vault>,
    fields: Vec<(&'static str, Entity<InputState>)>,
    problem: Option<String>,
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
            self.problem = Some(t!("profile.problem.differ"));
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
        let text = t!("profile.forget.text");
        dialog_window::question(
            t!("profile.forget.title"),
            text,
            t!("profile.forget.button"),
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

fn closed(main: Option<Main>, done: Done, text: Option<String>, window: &mut Window, cx: &mut App) {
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
                .child(div().w(px(150.)).flex_none().child(tr(label)))
                .child(div().flex_1().child(Input::new(input)))
        };
        let label = if self.working { t!("profile.working") } else { self.what.button() };
        let ok = crate::ribbon::sized("master-ok")
            .primary()
            .label(label)
            .min_w(px(80.))
            .on_click(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let forget = (self.what == Ask::Unlock).then(|| {
            let button = crate::ribbon::sized("master-forgot")
                .outline()
                .label(t!("profile.forgot"))
                .min_w(px(80.))
                .disabled(self.working)
                .on_click(cx.listener(|this, _, window, cx| this.forget(window, cx)));
            (Role::Other, button)
        });
        let cancel = crate::ribbon::sized("master-cancel")
            .outline()
            .label(t!("profile.cancel"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        v_flex()
            .w_full()
            .gap_3()
            .text_sm()
            .child(div().whitespace_normal().text_color(muted).child(self.what.about()))
            .children(self.fields.iter().map(field))
            .children(self.problem.clone().map(|problem| div().whitespace_normal().text_color(danger).child(problem)))
            .child(responses(cx, [(Role::Main, ok)].into_iter().chain(forget).chain([(Role::Dismiss, cancel)])))
    }
}

impl MailWindow {
    pub fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("profile.backup.here").into()),
        });
        let (profile, store) = (self.profile.clone(), self.engine.store());
        cx.spawn_in(window, async move |_, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    let problem = t!("profile.backup.picker_failed", reason = error);
                    let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
                    None
                }
                _ => None,
            };
            let Some(folder) = folder else { return };
            let result = cx.background_spawn(async move { profile.backup(store.as_deref(), &folder) }).await;
            let _ = cx.update(|window, cx| {
                let note = match result {
                    Ok(target) => Notification::success(t!("profile.backup.done", path = target.display())),
                    Err(problem) => Notification::error(t!("profile.backup.failed", reason = problem)),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }
}
