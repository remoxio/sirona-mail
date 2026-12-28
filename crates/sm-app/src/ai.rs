// The model server the user chose: a request reviewed, logged and sent; a summary or translation over the mail.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::question_with_check;
use sm_core::ai::{self, Held, Request, Task};
use sm_core::translate::{LANGUAGES, Pieces, own_name};
use sm_core::{FolderRole, t};

use crate::MailWindow;

const LOG: &str = "ai-sent.toml";
// Characters of a request shown for review; the log keeps all of it.
const SHOWN: usize = 3000;

type Done = Box<dyn FnOnce(Result<String, String>, &mut Window, &mut App)>;

pub struct AiNote {
    key: (usize, String, String),
    answer: Option<Result<String, String>>,
}

// A mail shown in another language, kept while the app runs.
pub struct Translation {
    // In English, as asked.
    to: String,
    from: String,
    // The translated HTML or text; None while asking.
    done: Option<Result<String, String>>,
    html: bool,
    original: bool,
}

pub fn held_note(held: Held) -> String {
    match held {
        Held::Encrypted => t!("ai.held.encrypted"),
        Held::Secret => t!("ai.held.secret"),
    }
}

// Asked first when the settings say so; `start` runs as it goes, `done` with the answer. Call outside an update of `mail`.
pub fn ask(
    mail: WeakEntity<MailWindow>,
    request: Request,
    window: &mut Window,
    cx: &mut App,
    start: impl FnOnce(&mut App) + 'static,
    done: impl FnOnce(Result<String, String>, &mut Window, &mut App) + 'static,
) {
    let Some(this) = mail.upgrade() else { return };
    let settings = this.read(cx).settings.ai.clone();
    if !settings.review {
        return send(&mail, request, window, cx, start, Box::new(done));
    }
    let text = request.shown();
    let mut shown = format!("{}\n\n{}", t!("ai.review.server", server = settings.endpoint), ai::clip(&text, SHOWN));
    let more = text.chars().count().saturating_sub(SHOWN);
    if more > 0 {
        shown.push_str(&format!("\n…\n{}", t!("ai.review.more", count = more)));
    }
    let title = t!("ai.review.title", model = settings.model);
    let once = std::cell::RefCell::new(Some((request, start, done)));
    question_with_check(
        title,
        shown,
        Some(t!("ai.review.stop")),
        t!("ai.review.send"),
        false,
        window,
        cx,
        move |stop, window, cx| {
            let Some((request, start, done)) = once.borrow_mut().take() else { return };
            if stop {
                let (mail, home) = (mail.clone(), this.read(cx).home);
                home.run(cx, move |window, cx| {
                    let _ = mail.update(cx, |this, cx| this.change_settings(window, cx, |s| s.ai.review = false));
                });
            }
            send(&mail, request, window, cx, start, Box::new(done));
        },
    );
}

fn send(
    mail: &WeakEntity<MailWindow>,
    request: Request,
    window: &mut Window,
    cx: &mut App,
    start: impl FnOnce(&mut App),
    done: Done,
) {
    let Some(this) = mail.upgrade() else { return };
    let task = this.update(cx, |this, _| {
        let settings = &this.settings.ai;
        let mut log: ai::Log = sm_engine::load_state(&this.profile, LOG);
        let at = chrono::Utc::now().timestamp();
        log.keep(ai::Sent {
            at,
            server: settings.endpoint.clone(),
            model: settings.model.clone(),
            text: request.shown(),
        });
        if let Err(problem) = sm_engine::save_state(&this.profile, LOG, &log) {
            eprintln!("{problem}");
        }
        this.engine.ask_ai(settings.endpoint.clone(), request.body(&settings.model))
    });
    start(cx);
    window
        .spawn(cx, async move |cx| {
            let answer = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = cx.update(|window, cx| done(answer, window, cx));
        })
        .detach();
}

pub fn log(mail: &MailWindow) -> Vec<ai::Sent> {
    sm_engine::load_state::<ai::Log>(&mail.profile, LOG).sent
}

pub fn forget_log(mail: &MailWindow) {
    let _ = sm_engine::save_state(&mail.profile, LOG, &ai::Log::default());
}

impl MailWindow {
    // The shown mail's key, subject and body, unless it must not go to a model.
    fn mail_for_ai(
        &self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<((usize, String, String), String, &sm_core::MessageBody)> {
        let (folder, message) = self.shown()?;
        let key = (self.selected.0, folder.clone(), message.id.clone());
        let body = self.bodies.get(&key)?;
        let names: Vec<&str> = body.attachments.iter().map(|attachment| attachment.name.as_str()).collect();
        let held = match self.role_of(&folder) {
            Some(FolderRole::Junk) => Some(t!("ai.held.junk")),
            _ => ai::held_back(&message.subject, &body.text, &names).map(held_note),
        };
        if let Some(note) = held {
            window.push_notification(Notification::warning(note), cx);
            return None;
        }
        Some((key, message.subject, body))
    }

    pub(crate) fn translation_shown(&self, key: &(usize, String, String)) -> Option<(String, Option<String>, String)> {
        let translation = self.translations.get(key).filter(|translation| !translation.original)?;
        let Some(Ok(done)) = &translation.done else { return None };
        let body = self.bodies.get(key)?;
        Some(match translation.html {
            true => (translation.to.clone(), Some(done.clone()), body.text.clone()),
            false => (translation.to.clone(), None, done.clone()),
        })
    }

    // Translates the shown mail in place, without asking first: the user asked for the whole mail.
    pub(crate) fn translate_mail(&mut self, to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let settings = &self.settings.ai;
        let to = to.unwrap_or_else(|| match settings.translate_to.is_empty() {
            true => ai::language(),
            false => settings.translate_to.clone(),
        });
        let Some((key, _, body)) = self.mail_for_ai(window, cx) else { return };
        let pieces = Pieces::of(body.html.as_deref(), &body.text);
        let html = body.html.is_some();
        if let Some(translation) = self.translations.get_mut(&key).filter(|translation| translation.to == to) {
            translation.original = false;
            return cx.notify();
        }
        if pieces.is_empty() {
            return window.push_notification(Notification::info(t!("ai.translate.nothing")), cx);
        }
        self.translations.insert(
            key.clone(),
            Translation { to: to.clone(), from: String::new(), done: None, html, original: false },
        );
        cx.notify();
        let request = pieces.request(&to);
        let mail = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let answered = mail.clone();
            let done = move |answer: Result<String, String>, _: &mut Window, cx: &mut App| {
                let _ = answered.update(cx, |this, cx| {
                    let Some(translation) = this.translations.get_mut(&key).filter(|t| t.to == to && t.done.is_none())
                    else {
                        return;
                    };
                    match answer.and_then(|answer| pieces.apply(&answer)) {
                        Ok((from, done)) => {
                            translation.from = from;
                            translation.done = Some(Ok(done));
                        }
                        Err(problem) => translation.done = Some(Err(problem)),
                    }
                    cx.notify();
                });
            };
            send(&mail, request, window, cx, |_| {}, Box::new(done));
        });
    }

    pub(crate) fn translation_bar(&self, key: &(usize, String, String), cx: &mut Context<Self>) -> Option<Div> {
        let translation = self.translations.get(key)?;
        let theme = cx.theme();
        let to = own_name(&translation.to);
        let (title, problem) = match &translation.done {
            None => (t!("ai.translate.asking", to = to), None),
            Some(Ok(_)) if translation.from.is_empty() => (t!("ai.translate.into", to = to), None),
            Some(Ok(_)) => (t!("ai.translate.done", from = own_name(&translation.from), to = to), None),
            Some(Err(problem)) => (t!("ai.translate.into", to = to), Some(problem.clone())),
        };
        let mail = cx.weak_entity();
        let languages =
            Button::new("translate-to").outline().xsmall().label(to).icon(IconName::ChevronDown).dropdown_menu({
                let chosen = translation.to.clone();
                move |menu, _, _| {
                    LANGUAGES.iter().fold(menu, |menu, (english, own)| {
                        let mail = mail.clone();
                        menu.item(PopupMenuItem::new(*own).checked(*english == chosen).on_click(
                            move |_, window, cx| {
                                let _ = mail.update(cx, |this, cx| {
                                    this.change_settings(window, cx, |settings| {
                                        settings.ai.translate_to = english.to_string()
                                    });
                                    this.translate_mail(Some(english.to_string()), window, cx);
                                });
                            },
                        ))
                    })
                }
            });
        let toggle = matches!(translation.done, Some(Ok(_))).then(|| {
            let label = if translation.original { t!("ai.translate.show") } else { t!("ai.translate.original") };
            let key = key.clone();
            Button::new("translate-original").link().xsmall().label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(translation) = this.translations.get_mut(&key) {
                        translation.original = !translation.original;
                    }
                    cx.notify();
                },
            ))
        });
        let close = {
            let key = key.clone();
            Button::new("translate-close").ghost().xsmall().icon(IconName::Close).tooltip(t!("common.close")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.translations.remove(&key);
                    cx.notify();
                }),
            )
        };
        let head = h_flex()
            .gap_2()
            .child(Icon::new(IconName::Languages).small().text_color(theme.primary))
            .child(div().flex_1().font_semibold().child(title))
            .child(close);
        let note = match problem {
            Some(problem) => div()
                .text_color(theme.danger)
                .child(selectable("translate-problem", &t!("ai.failed", reason = problem))),
            None => div()
                .text_xs()
                .whitespace_normal()
                .text_color(theme.muted_foreground)
                .child(t!("ai.translate.check", model = self.settings.ai.model)),
        };
        Some(
            v_flex()
                .flex_none()
                .gap_1()
                .p_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .text_sm()
                .child(head)
                .child(note)
                .child(
                    h_flex()
                        .gap_2()
                        .children(toggle)
                        .child(div().flex_1())
                        .child(div().text_xs().child(t!("ai.translate.language")))
                        .child(languages),
                ),
        )
    }

    pub(crate) fn ai_on_mail(&mut self, task: Task, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, subject, body)) = self.mail_for_ai(window, cx) else { return };
        let text = format!("Subject: {subject}\n\n{}", body.text);
        let request = ai::request(&task, &text, &ai::language());
        let mail = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let (started, answered, asked) = (mail.clone(), mail.clone(), key.clone());
            let start = move |cx: &mut App| {
                let _ = started.update(cx, |this, cx| {
                    this.ai_note = Some(AiNote { key: asked, answer: None });
                    cx.notify();
                });
            };
            let done = move |answer, _: &mut Window, cx: &mut App| {
                let _ = answered.update(cx, |this, cx| {
                    if let Some(note) = this.ai_note.as_mut().filter(|note| note.key == key && note.answer.is_none()) {
                        note.answer = Some(answer);
                        cx.notify();
                    }
                });
            };
            ask(mail, request, window, cx, start, done);
        });
    }

    // The answer over the mail it is about.
    pub(crate) fn ai_bar(&self, key: &(usize, String, String), cx: &mut Context<Self>) -> Option<Div> {
        let note = self.ai_note.as_ref().filter(|note| note.key == *key)?;
        let theme = cx.theme();
        let (title, icon) = (t!("ai.summary"), IconName::Sparkles);
        let copy = note.answer.clone().and_then(Result::ok).map(|text| {
            Button::new("ai-copy")
                .ghost()
                .xsmall()
                .icon(IconName::Copy)
                .tooltip(t!("ai.copy"))
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        });
        let close =
            Button::new("ai-close").ghost().xsmall().icon(IconName::Close).tooltip(t!("common.close")).on_click(
                cx.listener(|this, _, _, cx| {
                    this.ai_note = None;
                    cx.notify();
                }),
            );
        let content = match &note.answer {
            None => div().text_color(theme.muted_foreground).child(t!("ai.asking", model = self.settings.ai.model)),
            Some(Ok(text)) => div().child(selectable("ai-text", text)),
            Some(Err(problem)) => {
                div().text_color(theme.danger).child(selectable("ai-text", &t!("ai.failed", reason = problem)))
            }
        };
        let head = h_flex()
            .gap_2()
            .child(Icon::new(icon).small().text_color(theme.primary))
            .child(div().flex_1().font_semibold().child(title))
            .children(copy)
            .child(close);
        let content = div().id("ai-answer").max_h(px(260.)).overflow_y_scroll().child(content);
        Some(
            v_flex()
                .flex_none()
                .gap_1()
                .p_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .text_sm()
                .child(head)
                .child(content),
        )
    }
}

// Plain text the mouse can select, as an answer or a server's error to copy.
pub(crate) fn selectable(id: &'static str, text: &str) -> TextView {
    TextView::html(id, sm_core::mime::html_of_text(text)).selectable(true)
}
