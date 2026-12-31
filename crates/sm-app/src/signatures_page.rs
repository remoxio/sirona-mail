// The account's signatures, a page of the settings: the server's own where it keeps one, and named ones the app keeps.
use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use sm_core::signatures::{Pick, Signature, Signatures};
use sm_core::{Identity, t};
use sm_engine::Command;

use crate::MailWindow;
use crate::rich_field::RichField;

pub const SIGNATURES: &str = "signatures.toml";
// By account address.
pub type Kept = BTreeMap<String, Signatures>;

// Whether the message answers or forwards, or is a new one.
pub fn pick(signatures: &Signatures, answers: bool) -> &Pick {
    if answers { &signatures.reply } else { &signatures.new }
}

impl MailWindow {
    pub fn signatures_of(&self, address: &str) -> Signatures {
        self.signatures.get(address).cloned().unwrap_or_else(|| {
            let config = self.configs.iter().find(|config| config.address == address);
            let text = config.map(|config| config.signature.as_str()).unwrap_or_default();
            Signatures::from_text(&t!("signatures.first"), text)
        })
    }

    pub fn forget_signatures(&mut self, address: &str) {
        if self.signatures.remove(address).is_some()
            && let Err(problem) = sm_engine::save_state(&self.profile, SIGNATURES, &self.signatures)
        {
            eprintln!("the removed account's signatures could not be deleted: {problem}");
        }
    }

    fn keep_signatures(&mut self, address: &str, signatures: Signatures) -> Result<(), String> {
        self.signatures.insert(address.to_string(), signatures);
        sm_engine::save_state(&self.profile, SIGNATURES, &self.signatures)
    }
}

// What the editor below the list is on.
#[derive(Clone, PartialEq)]
enum Of {
    // An address whose signature the server keeps.
    Server(String),
    // One of the app's by its name; none for a new one.
    App(Option<String>),
}

struct Editing {
    of: Of,
    name: Entity<InputState>,
    field: Entity<RichField>,
}

pub struct SignaturesPage {
    mail: WeakEntity<MailWindow>,
    address: String,
    editing: Option<Editing>,
    saving: bool,
    saved: bool,
    problem: Option<SharedString>,
    // Last answer number handled.
    seen: u64,
    _mail: Subscription,
}

impl SignaturesPage {
    pub fn new(mail: &Entity<MailWindow>, address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let seen = mail.update(cx, |mail, _| {
            let Some(account) = mail.account_of(&address) else { return 0 };
            mail.engine.send(account, Command::Identities);
            mail.signature_saves.get(&account).map_or(0, |(number, _)| *number)
        });
        Self {
            mail: mail.downgrade(),
            address,
            editing: None,
            saving: false,
            saved: false,
            problem: None,
            seen,
            _mail: cx.observe_in(mail, window, |this, mail, _, cx| this.heard(&mail, cx)),
        }
    }

    fn heard(&mut self, mail: &Entity<MailWindow>, cx: &mut Context<Self>) {
        let mail = mail.read(cx);
        let answer = mail.account_of(&self.address).and_then(|account| mail.signature_saves.get(&account));
        if let Some((number, answer)) = answer.filter(|(number, _)| *number != self.seen) {
            self.seen = *number;
            self.saving = false;
            self.saved = answer.is_ok();
            self.problem = answer.as_ref().err().map(|reason| t!("signatures.save_failed", reason = reason).into());
        }
        cx.notify();
    }

    // The addresses whose signature the server keeps, each with it.
    fn on_server(&self, mail: &MailWindow) -> Vec<(String, String)> {
        let known = mail.account_of(&self.address).and_then(|account| mail.identities.get(&account));
        let kept = |identity: &Identity| Some((identity.address.clone(), identity.signature.clone()?));
        known.into_iter().flatten().filter_map(kept).collect()
    }

    fn edit(&mut self, of: Of, html: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = match &of {
            Of::Server(address) => address.clone(),
            Of::App(name) => name.clone().unwrap_or_default(),
        };
        let new = of == Of::App(None);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("signatures.name")).default_value(name));
        if new {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let field = cx.new(|_| RichField::new(html, px(170.)));
        self.editing = Some(Editing { of, name: input, field });
        (self.saved, self.problem) = (false, None);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.editing.as_ref().map(|editing| editing.field.clone()).filter(|_| !self.saving) else {
            return;
        };
        let this = cx.entity();
        field.update(cx, |field, cx| {
            field.read(window, cx, move |html, text, _, cx| {
                let html = if text.trim().is_empty() && !html.contains("<img") { String::new() } else { html };
                this.update(cx, |this, cx| this.write(html, cx))
            })
        });
    }

    fn write(&mut self, html: String, cx: &mut Context<Self>) {
        let Some((editing, mail)) = self.editing.as_mut().zip(self.mail.upgrade()) else { return };
        let name = editing.name.read(cx).value().trim().to_string();
        (self.saved, self.problem) = (false, None);
        match editing.of.clone() {
            Of::Server(address) => {
                let command = Command::SetSignature(address, html);
                mail.update(cx, |mail, _| mail.send_to(&self.address, command));
                self.saving = true;
            }
            Of::App(before) => {
                let mut all = mail.read(cx).signatures_of(&self.address);
                self.problem = match () {
                    _ if name.is_empty() => Some(t!("signatures.no_name").into()),
                    _ if before.as_ref() != Some(&name) && all.named(&name).is_some() => {
                        Some(t!("signatures.same_name", name = name).into())
                    }
                    _ => None,
                };
                if self.problem.is_none() {
                    // The first one is there to be used.
                    if all.list.is_empty() && self.on_server(mail.read(cx)).is_empty() {
                        all.new = Pick::Named(name.clone());
                        all.reply = Pick::Named(name.clone());
                    }
                    all.put(before.as_deref(), Signature { name: name.clone(), html });
                    let editing = self.editing.as_mut().expect("being written");
                    editing.of = Of::App(Some(name));
                    self.keep(all, cx);
                    self.saved = self.problem.is_none();
                }
            }
        }
        cx.notify();
    }

    fn keep(&mut self, all: Signatures, cx: &mut Context<Self>) {
        let kept = self.mail.update(cx, |mail, cx| {
            cx.notify();
            mail.keep_signatures(&self.address, all)
        });
        if let Ok(Err(problem)) = kept {
            self.problem = Some(problem.into());
        }
        cx.notify();
    }

    fn remove(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        dialog_window::question(
            t!("signatures.remove.title", name = name),
            t!("signatures.remove.text"),
            t!("signatures.remove"),
            true,
            window,
            cx,
            move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    let Some(mail) = this.mail.upgrade() else { return };
                    let mut all = mail.read(cx).signatures_of(&this.address);
                    all.remove(&name);
                    this.editing.take_if(|editing| editing.of == Of::App(Some(name.clone())));
                    this.keep(all, cx);
                });
            },
        );
    }

    fn default_row(&self, answers: bool, all: &Signatures, server: bool, cx: &Context<Self>) -> Div {
        let (id, label) = match answers {
            false => ("signature-new", t!("signatures.for_new")),
            true => ("signature-reply", t!("signatures.for_replies")),
        };
        let now = pick(all, answers).clone();
        let shown = match &now {
            Pick::Named(name) => name.clone(),
            Pick::Address if server => t!("signatures.server"),
            _ => t!("signatures.none"),
        };
        let this = cx.weak_entity();
        let all = all.clone();
        let button =
            crate::ribbon::sized(id).outline().label(shown).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                choices(&all, server).into_iter().fold(menu, |menu, (label, choice)| {
                    let (this, all, on) = (this.clone(), all.clone(), choice == now);
                    menu.item(PopupMenuItem::new(label).checked(on).on_click(move |_, _, cx| {
                        let mut all = all.clone();
                        *(if answers { &mut all.reply } else { &mut all.new }) = choice.clone();
                        let _ = this.update(cx, |this, cx| this.keep(all, cx));
                    }))
                })
            });
        h_flex().gap_3().child(div().w(px(180.)).flex_none().child(label)).child(button)
    }
}

// What a message can be signed with.
pub fn choices(all: &Signatures, server: bool) -> Vec<(String, Pick)> {
    let named = all.list.iter().map(|signature| (signature.name.clone(), Pick::Named(signature.name.clone())));
    let server = server.then(|| (t!("signatures.server"), Pick::Address));
    server.into_iter().chain(named).chain([(t!("signatures.none"), Pick::None)]).collect()
}

impl Render for SignaturesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mail) = self.mail.upgrade() else { return v_flex() };
        let mail = mail.read(cx);
        let (all, server) = (mail.signatures_of(&self.address), self.on_server(mail));
        let (muted, border, danger) = (cx.theme().muted_foreground, cx.theme().border, cx.theme().danger);
        let chosen = cx.theme().muted;
        let rows = server.iter().map(|(address, html)| (Of::Server(address.clone()), address.clone(), html.clone()));
        let own = all.list.iter();
        let own = own.map(|kept| (Of::App(Some(kept.name.clone())), kept.name.clone(), kept.html.clone()));
        let rows: Vec<AnyElement> = rows
            .chain(own)
            .enumerate()
            .map(|(at, (of, name, html))| {
                let place = match of {
                    Of::Server(_) => t!("signatures.on_server"),
                    Of::App(_) => t!("signatures.in_app"),
                };
                let on = self.editing.as_ref().is_some_and(|editing| editing.of == of);
                let remove = matches!(of, Of::App(_)).then(|| {
                    let name = name.clone();
                    crate::ribbon::sized(("signature-remove", at))
                        .ghost()
                        .icon(IconName::Trash)
                        .tooltip(t!("signatures.remove"))
                        .on_click(cx.listener(move |this, _, window, cx| this.remove(name.clone(), window, cx)))
                });
                h_flex()
                    .min_h(px(40.))
                    .px_3()
                    .gap_2()
                    .when(at > 0, |row| row.border_t_1().border_color(border))
                    .when(on, |row| row.bg(chosen))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(div().text_xs().text_color(muted).child(place))
                    .child(
                        crate::ribbon::sized(("signature-edit", at))
                            .ghost()
                            .icon(IconName::Pencil)
                            .tooltip(t!("signatures.edit"))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.edit(of.clone(), html.clone(), window, cx)),
                            ),
                    )
                    .children(remove)
                    .into_any_element()
            })
            .collect();
        let editor = self.editing.as_ref().map(|editing| {
            let note = match (self.saving, self.saved) {
                (true, _) => Some(t!("auto_reply.saving")),
                (_, true) => Some(t!("auto_reply.saved")),
                _ => None,
            };
            v_flex()
                .gap_2()
                .child(match &editing.of {
                    Of::Server(address) => div().font_medium().child(address.clone()),
                    Of::App(_) => div().child(Input::new(&editing.name)),
                })
                .child(editing.field.clone())
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            crate::ribbon::sized("signature-save")
                                .primary()
                                .label(t!("auto_reply.save"))
                                .min_w(px(80.))
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        )
                        .children(note.map(|note| div().text_color(muted).child(note))),
                )
        });
        let note = if server.is_empty() { t!("signatures.note.app") } else { t!("signatures.note.server") };
        v_flex()
            .gap_4()
            .child(div().text_color(muted).whitespace_normal().child(note))
            .when(!rows.is_empty(), |page| {
                page.child(v_flex().border_1().border_color(border).rounded(px(6.)).overflow_hidden().children(rows))
            })
            .child(
                h_flex().child(
                    crate::ribbon::sized("signature-add")
                        .outline()
                        .icon(IconName::Plus)
                        .label(t!("signatures.add"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.edit(Of::App(None), String::new(), window, cx)),
                        ),
                ),
            )
            .children(editor)
            .children(self.problem.clone().map(|text| div().text_color(danger).whitespace_normal().child(text)))
            .child(self.default_row(false, &all, !server.is_empty(), cx))
            .child(self.default_row(true, &all, !server.is_empty(), cx))
    }
}
