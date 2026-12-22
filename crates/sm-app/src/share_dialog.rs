// Accounts passed to another device: a one-time code, and the line as text, file or QR code.
use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use sm_engine::AccountConfig;

use crate::MailWindow;

impl MailWindow {
    pub fn share_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (configs, vault) = (self.configs.clone(), self.vault.clone());
        let build = move |_, _: &mut Window, cx: &mut App| {
            let chosen = vec![true; configs.len()];
            cx.new(|_| ShareDialog { configs, vault, chosen, passwords: true, shared: None, working: false })
        };
        dialog_window::show("Share accounts".into(), size(px(560.), px(620.)), window, cx, build, |_, _, _| true);
    }

    pub fn receive_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mail = cx.weak_entity();
        let build = move |main, window: &mut Window, cx: &mut App| {
            cx.new(|cx| ReceiveDialog {
                mail,
                main,
                text: cx.new(|cx| TextareaState::new(window, cx).placeholder("SIRONAMAIL1:…")),
                code: cx.new(|cx| InputState::new(window, cx).placeholder("XXXXX-XXXXX")),
                problem: None,
                working: false,
            })
        };
        dialog_window::show(
            "Add from another device".into(),
            size(px(520.), px(420.)),
            window,
            cx,
            build,
            |_, _, _| true,
        );
    }

    // What came from another device, put beside the accounts here.
    fn take_shared(
        &mut self,
        (accounts, passwords): sm_engine::Unpacked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        for account in &accounts {
            if let Err(reason) = sm_engine::put_account(&self.profile, account) {
                return format!("{} was not added: {reason}", account.address);
            }
            if let Some(password) = passwords.get(&account.address) {
                self.vault.set(&account.address, password);
            }
        }
        if !accounts.is_empty() {
            self.reload(None, window, cx);
        }
        match accounts.len() {
            0 => "All of these accounts are here already.".into(),
            1 => "1 account was added.".into(),
            count => format!("{count} accounts were added."),
        }
    }
}

struct Shared {
    code: String,
    line: String,
    qr: Option<Arc<Image>>,
    note: Option<SharedString>,
}

struct ShareDialog {
    configs: Vec<AccountConfig>,
    vault: Arc<sm_engine::Vault>,
    chosen: Vec<bool>,
    passwords: bool,
    shared: Option<Shared>,
    working: bool,
}

impl ShareDialog {
    // Argon2 takes a moment, so off the UI thread.
    fn make(&mut self, cx: &mut Context<Self>) {
        let accounts: Vec<AccountConfig> =
            self.configs.iter().zip(&self.chosen).filter(|(_, on)| **on).map(|(config, _)| config.clone()).collect();
        let passwords: BTreeMap<String, String> = match self.passwords {
            true => accounts.iter().filter_map(|a| Some((a.address.clone(), self.vault.get(&a.address)?))).collect(),
            false => BTreeMap::new(),
        };
        self.working = true;
        let packing = cx.background_spawn(async move {
            let code = sm_engine::share_code();
            let line = sm_engine::pack(&accounts, &passwords, &code);
            let qr = sm_engine::qr_svg(&line);
            (code, line, qr)
        });
        cx.spawn(async move |this, cx| {
            let (code, line, qr) = packing.await;
            let qr = qr.map(|svg| Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())));
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                this.shared = Some(Shared { code, line, qr, note: None });
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.shared.as_ref().map(|shared| shared.line.clone()) else { return };
        let home = dirs::home_dir().unwrap_or_default();
        let picked = cx.prompt_for_new_path(&home, Some("sirona-accounts.txt"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let note = match std::fs::write(&path, line + "\n") {
                Ok(()) => format!("Saved as {}.", path.display()),
                Err(error) => format!("Not saved: {error}"),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(shared) = &mut this.shared {
                    shared.note = Some(note.into());
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ShareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| div().text_xs().text_color(muted).whitespace_normal().child(text);
        let Some(shared) = &self.shared else {
            let rows = self.configs.iter().enumerate().map(|(at, config)| {
                Checkbox::new(("share", at))
                    .label(format!("{}  ·  {}", config.name, config.address))
                    .checked(self.chosen[at])
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.chosen[at] = *on;
                        cx.notify();
                    }))
            });
            let none = !self.chosen.iter().any(|on| *on);
            return v_flex()
                .size_full()
                .p_4()
                .gap_3()
                .text_sm()
                .child("Choose the accounts to pass on.")
                .child(v_flex().gap_2().children(rows))
                .child(Checkbox::new("share-passwords").label("With their passwords").checked(self.passwords).on_click(
                    cx.listener(|this, on: &bool, _, cx| {
                        this.passwords = *on;
                        cx.notify();
                    }),
                ))
                .child(note("Google and Microsoft sign-ins are not passed on: the other device signs in itself."))
                .child(div().flex_1())
                .child(
                    h_flex().justify_end().child(
                        Button::new("share-make")
                            .primary()
                            .label(if self.working { "Making…" } else { "Make the code" })
                            .disabled(none || self.working)
                            .on_click(cx.listener(|this, _, _, cx| this.make(cx))),
                    ),
                );
        };
        let line = shared.line.clone();
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child("On the other device: Accounts › Add from another device, then this code.")
            .child(div().text_2xl().font_family("monospace").child(shared.code.clone()))
            .children(shared.qr.clone().map(|qr| h_flex().justify_center().child(img(qr).size(px(300.)))))
            .when(shared.qr.is_none(), |page| page.child(note("Too long for a QR code; pass the text or the file.")))
            .child(note("Give the code apart from the text, e.g. say it; the text alone opens nothing."))
            .children(shared.note.clone().map(|text| div().text_xs().child(text)))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(Button::new("share-copy").outline().label("Copy the text").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
                    }))
                    .child(
                        Button::new("share-save")
                            .outline()
                            .label("Save to a file…")
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
    }
}

struct ReceiveDialog {
    mail: WeakEntity<MailWindow>,
    main: Option<Main>,
    text: Entity<TextareaState>,
    code: Entity<InputState>,
    problem: Option<SharedString>,
    working: bool,
}

impl ReceiveDialog {
    fn open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: None };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let read = paths.first().map(std::fs::read_to_string);
            let _ = this.update_in(cx, |this, window, cx| match read {
                Some(Ok(text)) => {
                    this.text.update(cx, |input, cx| input.set_value(text.trim().to_string(), window, cx))
                }
                Some(Err(error)) => {
                    this.problem = Some(format!("The file could not be read: {error}").into());
                    cx.notify();
                }
                None => {}
            });
        })
        .detach();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, code) = (self.text.read(cx).value().to_string(), self.code.read(cx).value().to_string());
        let have = self.mail.upgrade().map(|mail| mail.read(cx).configs.clone()).unwrap_or_default();
        self.working = true;
        let opening = cx
            .background_spawn(async move { sm_engine::unpack(&text, &code).map(|got| sm_engine::missing(got, &have)) });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.working = false;
                match opened {
                    Ok(found) => {
                        let (mail, main) = (this.mail.clone(), this.main);
                        dialog_window::close(window, cx);
                        dialog_window::answer(main, window, cx, move |window, cx| {
                            let _ = mail.update(cx, |mail, cx| {
                                let note = mail.take_shared(found, window, cx);
                                window.push_notification(Notification::info(note), cx);
                            });
                        });
                    }
                    Err(reason) => this.problem = Some(reason.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ReceiveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child("Paste the text shared from the other device, or open its file.")
            .child(div().h(px(140.)).child(Textarea::new(&self.text).h_full()))
            .child(
                h_flex().child(
                    Button::new("receive-file")
                        .outline()
                        .small()
                        .label("Open a file…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_file(window, cx))),
                ),
            )
            .child(h_flex().gap_2().child("Code").child(div().w(px(160.)).child(Input::new(&self.code))))
            .children(self.problem.clone().map(|problem| div().text_color(cx.theme().danger).child(problem)))
            .child(div().flex_1())
            .child(
                h_flex().justify_end().child(
                    Button::new("receive-add")
                        .primary()
                        .label(if self.working { "Opening…" } else { "Add the accounts" })
                        .disabled(self.working)
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                ),
            )
    }
}
