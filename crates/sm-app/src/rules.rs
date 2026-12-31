use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::{FolderRole, MessageSummary, Rule, t};
use sm_engine::Command;

use crate::mail_actions::Act;
use crate::{MailWindow, folder_tree};

const LABEL: f32 = 110.;

// Answer number, and the rules or why not.
pub type Asked = (u64, Result<Option<Vec<Rule>>, String>);

impl MailWindow {
    // The account's own rules, numbered by place.
    fn app_rules(&self, account: usize) -> Option<Vec<Rule>> {
        let config = self.configs.iter().find(|config| config.address == self.accounts[account].address)?;
        Some(
            config
                .rules
                .iter()
                .enumerate()
                .map(|(at, rule)| Rule { id: at.to_string(), on: true, ..rule.clone() })
                .collect(),
        )
    }

    // Some(true): the server keeps them; Some(false): the app does; None: still asking.
    fn on_server(&self, account: usize) -> Option<Result<bool, String>> {
        self.rules.get(&account).map(|(_, result)| result.as_ref().map(Option::is_some).map_err(Clone::clone))
    }

    fn shown_rules(&self, account: usize) -> Vec<Rule> {
        match self.rules.get(&account) {
            Some((_, Ok(Some(rules)))) => rules.clone(),
            Some((_, Ok(None))) => self.app_rules(account).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub fn edit_rules(&mut self, account: usize, parent: &mut Window, cx: &mut Context<Self>) {
        self.engine.send(account, Command::Rules);
        let mail = cx.entity();
        let build = move |_, _: &mut Window, cx: &mut App| {
            cx.new(|cx| RulesDialog {
                _mail: cx.observe(&mail, |_, _, cx| cx.notify()),
                mail: mail.downgrade(),
                account,
            })
        };
        let title = t!("rules.title", account = self.accounts[account].name);
        dialog_window::show(title, size(px(620.), px(460.)), parent, cx, build, |_, _, _| true);
    }

    // `before` as read edits it; otherwise a new rule starts from `start`.
    fn open_rule(
        &mut self,
        account: usize,
        before: Option<Rule>,
        start: Rule,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gmail = self.engine.signs_in_with(account) == Some(sm_engine::Provider::Google.name())
            && self.on_server(account) == Some(Ok(true));
        let mut folders = vec![(String::new(), SharedString::from(t!("rules.dont_move")))];
        for row in folder_tree::rows(account, &self.accounts[account].folders, &HashSet::new()) {
            folders.push((row.folder.id.clone(), format!("{}{}", "    ".repeat(row.depth), row.folder.name).into()));
        }
        let title = if before.is_some() { t!("rules.edit") } else { t!("rules.new") };
        let mail = cx.weak_entity();
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| RuleDialog::new(mail, account, (before, start), folders, !gmail, window, cx))
        };
        let save = |view: &Entity<RuleDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title, size(px(500.), px(520.)), parent, cx, build, save);
    }

    // From a message: its sender, the rest to fill in.
    pub fn rule_from(&mut self, account: usize, message: &MessageSummary, window: &mut Window, cx: &mut Context<Self>) {
        self.engine.send(account, Command::Rules);
        let from = if message.from_address.is_empty() { message.from.clone() } else { message.from_address.clone() };
        self.open_rule(account, None, Rule { from, ..Rule::default() }, window, cx);
    }

    fn save_rule(
        &mut self,
        account: usize,
        before: Option<Rule>,
        rule: Rule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.on_server(account) == Some(Ok(true)) {
            return self.engine.send(account, Command::SaveRule(before, rule));
        }
        self.change_app_rules(account, window, cx, |rules| {
            match before.and_then(|before| before.id.parse::<usize>().ok()) {
                Some(at) if at < rules.len() => rules[at] = rule,
                _ => rules.push(rule),
            }
        });
    }

    // Gmail's filters all run, in no order.
    fn ordered(&self, account: usize) -> bool {
        !(self.engine.signs_in_with(account) == Some(sm_engine::Provider::Google.name())
            && self.on_server(account) == Some(Ok(true)))
    }

    // `at` trades places with the one above it.
    fn raise_rule(&mut self, account: usize, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rules = self.shown_rules(account);
        let (Some(above), Some(rule)) = (at.checked_sub(1).and_then(|up| rules.get(up)), rules.get(at)) else {
            return;
        };
        if self.on_server(account) == Some(Ok(true)) {
            return self.engine.send(account, Command::SwapRules(above.clone(), rule.clone()));
        }
        self.change_app_rules(account, window, cx, |rules| {
            if at < rules.len() {
                rules.swap(at - 1, at);
            }
        });
    }

    fn delete_rule(&mut self, account: usize, rule: Rule, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_server(account) == Some(Ok(true)) {
            return self.engine.send(account, Command::DeleteRule(rule));
        }
        self.change_app_rules(account, window, cx, |rules| {
            if let Ok(at) = rule.id.parse::<usize>()
                && at < rules.len()
            {
                rules.remove(at);
            }
        });
    }

    // Kept with the account in accounts.toml.
    fn change_app_rules(
        &mut self,
        account: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Vec<Rule>),
    ) {
        let address = &self.accounts[account].address;
        let Some(at) = self.configs.iter().position(|config| &config.address == address) else {
            let note = Notification::warning(t!("rules.sample"));
            return window.push_notification(note, cx);
        };
        let mut config = self.configs[at].clone();
        change(&mut config.rules);
        match sm_engine::put_account(&self.profile, &config) {
            Ok(()) => self.configs[at] = config,
            Err(problem) => window.push_notification(Notification::error(problem), cx),
        }
        cx.notify();
    }

    // New Inbox mail meets the app's rules; `all` runs them on the whole list.
    // Its mail goes to Junk, now and as it arrives.
    pub fn block_sender(
        &mut self,
        folder: &str,
        message: &MessageSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = message.from_address.to_lowercase();
        if address.is_empty() {
            return;
        }
        if !self.settings.blocked_senders.contains(&address) {
            self.change_settings(window, cx, |settings| settings.blocked_senders.push(address.clone()));
        }
        self.act_on(Act::Junk, folder.to_string(), vec![message.id.clone()], window, cx);
    }

    pub fn run_rules(&mut self, account: usize, folder: &str, list: &[MessageSummary], all: bool) {
        let rules = self.app_rules(account).unwrap_or_default();
        if rules.is_empty() && self.settings.blocked_senders.is_empty() {
            return;
        }
        let folders = &self.accounts[account].folders;
        if folder_tree::with_role(folders, FolderRole::Inbox).is_none_or(|inbox| inbox.id != folder) {
            return;
        }
        let old = self.messages.get(&(account, folder.to_string()));
        if old.is_none() && !all {
            return;
        }
        let arrived: Vec<&MessageSummary> = list
            .iter()
            .filter(|message| all || old.is_some_and(|old| !old.iter().any(|seen| seen.id == message.id)))
            .collect();
        let junk = folder_tree::with_role(folders, FolderRole::Junk).map(|junk| junk.id.clone());
        let (out, arrived) = match junk.is_some() {
            true => sm_core::rules::blocked(&self.settings.blocked_senders, &arrived),
            false => (Vec::new(), arrived),
        };
        let trash = folder_tree::with_role(folders, FolderRole::Trash).map(|trash| trash.id.as_str());
        let mut planned = sm_core::rules::planned(&rules, &arrived, trash);
        if let Some(junk) = junk.filter(|_| !out.is_empty()) {
            planned.moves.push((junk, out));
        }
        for id in &planned.read {
            self.engine.send(account, Command::SetRead(folder.to_string(), id.clone(), true));
        }
        if !planned.flag.is_empty() {
            self.engine.send(account, Command::Flag(folder.to_string(), planned.flag.clone(), true));
        }
        for (to, ids) in planned.moves.iter().cloned() {
            self.engine.send(account, Command::Move(folder.to_string(), ids, to));
        }
        if planned != sm_core::rules::Planned::default() {
            self.engine.send(account, Command::Messages(folder.to_string()));
        }
    }

    fn rule_folder(&self, account: usize, id: &str) -> String {
        let rows = folder_tree::rows(account, &self.accounts[account].folders, &HashSet::new());
        rows.iter().find(|row| row.folder.id == id).map_or(id.to_string(), |row| row.folder.name.clone())
    }
}

pub struct RulesDialog {
    mail: WeakEntity<MailWindow>,
    account: usize,
    _mail: Subscription,
}

impl RulesDialog {
    fn edit(&mut self, before: Option<Rule>, window: &mut Window, cx: &mut Context<Self>) {
        let (account, start) = (self.account, before.clone().unwrap_or_default());
        let _ = self.mail.update(cx, |mail, cx| mail.open_rule(account, before, start, window, cx));
    }
}

impl Render for RulesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let Some(mail) = self.mail.upgrade() else { return v_flex() };
        let mail = mail.read(cx);
        let account = self.account;
        let state = mail.on_server(account);
        let rules = mail.shown_rules(account);
        let note = match &state {
            None => Some(t!("rules.reading")),
            Some(Err(reason)) => Some(t!("rules.read_failed", reason = reason)),
            Some(Ok(true)) => None,
            Some(Ok(false)) => Some(t!("rules.local")),
        };
        let ordered = mail.ordered(account);
        let rows = rules.iter().enumerate().map(|(at, rule)| {
            let text = sm_core::rules::summary(rule, |id| mail.rule_folder(account, id));
            let title = if rule.name.trim().is_empty() { text.clone() } else { rule.name.clone() };
            let (edited, deleted) = (rule.clone(), rule.clone());
            let locked = rule.locked;
            h_flex()
                .gap_2()
                .py_2()
                .border_b_1()
                .border_color(border)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(title))
                        .when(!rule.name.trim().is_empty(), |row| {
                            row.child(div().text_xs().text_color(muted).truncate().child(text))
                        })
                        .when(!rule.on, |row| row.child(div().text_xs().text_color(muted).child(t!("rules.off"))))
                        .when(locked, |row| row.child(div().text_xs().text_color(muted).child(t!("rules.locked")))),
                )
                .when(ordered && at > 0, |row| {
                    row.child(
                        crate::ribbon::sized(("raise-rule", at))
                            .ghost()
                            .small()
                            .icon(IconName::ArrowUp)
                            .tooltip(t!("rules.raise"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let account = this.account;
                                let _ = this.mail.update(cx, |mail, cx| mail.raise_rule(account, at, window, cx));
                            })),
                    )
                })
                .child(
                    crate::ribbon::sized(("edit-rule", at))
                        .ghost()
                        .small()
                        .icon(IconName::Pencil)
                        .tooltip(t!("rules.edit"))
                        .disabled(locked)
                        .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(edited.clone()), window, cx))),
                )
                .child(
                    crate::ribbon::sized(("delete-rule", at))
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        .tooltip(t!("rules.delete"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let (mail, account, rule) = (this.mail.clone(), this.account, deleted.clone());
                            let title = t!("rules.delete.title");
                            dialog_window::question(
                                title,
                                String::new(),
                                t!("rules.delete"),
                                true,
                                window,
                                cx,
                                move |window, cx| {
                                    let rule = rule.clone();
                                    let _ = mail.update(cx, |mail, cx| mail.delete_rule(account, rule, window, cx));
                                },
                            );
                        })),
                )
        });
        let ready = matches!(state, Some(Ok(_)));
        let app_run = state == Some(Ok(false)) && !rules.is_empty();
        let _ = window;
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .children(note.map(|note| div().text_color(muted).whitespace_normal().child(note)))
            .child(
                v_flex()
                    .id("rules")
                    .h(px(260.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(ready && rules.is_empty(), |list| {
                        list.child(div().text_color(muted).child(t!("rules.empty")))
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        crate::ribbon::sized("new-rule")
                            .outline()
                            .icon(IconName::Plus)
                            .label(t!("rules.new"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx))),
                    )
                    .when(app_run, |row| {
                        row.child(crate::ribbon::sized("run-rules").outline().label(t!("rules.run")).on_click(
                            cx.listener(|this, _, _, cx| {
                                let account = this.account;
                                let _ = this.mail.update(cx, |mail, _| {
                                    let inbox =
                                        folder_tree::with_role(&mail.accounts[account].folders, FolderRole::Inbox)
                                            .map(|inbox| inbox.id.clone());
                                    if let Some(inbox) = inbox
                                        && let Some(list) = mail.messages.get(&(account, inbox.clone())).cloned()
                                    {
                                        mail.run_rules(account, &inbox, &list, true);
                                    }
                                });
                            }),
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        crate::ribbon::sized("rules-close")
                            .primary()
                            .label(t!("rules.close"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
            )
    }
}

pub struct RuleDialog {
    _mail: Option<Subscription>,
    mail: WeakEntity<MailWindow>,
    account: usize,
    before: Option<Rule>,
    named: bool,
    name: Entity<InputState>,
    from: Entity<InputState>,
    to: Entity<InputState>,
    subject: Entity<InputState>,
    attachment: bool,
    folders: Vec<String>,
    move_to: Entity<SelectState<Vec<SharedString>>>,
    read: bool,
    delete: bool,
    flag: bool,
    forward: Entity<InputState>,
    problem: Option<SharedString>,
}

impl RuleDialog {
    fn new(
        mail: WeakEntity<MailWindow>,
        account: usize,
        // As read, if edited; and what the dialog starts with.
        (before, shown): (Option<Rule>, Rule),
        folders: Vec<(String, SharedString)>,
        named: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let chosen = folders.iter().position(|(id, _)| *id == shown.move_to).unwrap_or(0);
        let (folders, names): (Vec<String>, Vec<SharedString>) = folders.into_iter().unzip();
        Self {
            _mail: mail.upgrade().map(|mail| cx.observe(&mail, |_, _, cx| cx.notify())),
            mail,
            account,
            named,
            attachment: shown.attachment,
            flag: shown.flag,
            forward: input(&shown.forward, window, cx),
            name: input(&shown.name, window, cx),
            from: input(&shown.from, window, cx),
            to: input(&shown.to, window, cx),
            subject: input(&shown.subject, window, cx),
            move_to: cx.new(|cx| SelectState::new(names, Some(IndexPath::new(chosen)), window, cx)),
            folders,
            read: shown.read,
            delete: shown.delete,
            before,
            problem: None,
        }
    }

    // Kept on the server, which alone forwards.
    fn server(&self, cx: &App) -> bool {
        self.mail.upgrade().is_some_and(|mail| mail.read(cx).on_server(self.account) == Some(Ok(true)))
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
        let chosen = self.move_to.read(cx).selected_index(cx).map_or(0, |index| index.row);
        let rule = Rule {
            name: text(&self.name, cx),
            from: text(&self.from, cx),
            to: text(&self.to, cx),
            subject: text(&self.subject, cx),
            move_to: if self.delete { String::new() } else { self.folders.get(chosen).cloned().unwrap_or_default() },
            read: self.read,
            delete: self.delete,
            attachment: self.attachment,
            flag: self.flag,
            forward: if self.server(cx) { text(&self.forward, cx) } else { String::new() },
            ..self.before.clone().unwrap_or(Rule { on: true, ..Rule::default() })
        };
        self.problem = rule.problem().map(Into::into);
        let known = self.mail.upgrade().map(|mail| mail.read(cx).on_server(self.account));
        self.problem = self.problem.take().or(match known.flatten() {
            None => Some(t!("rules.still_reading").into()),
            Some(Err(reason)) => Some(t!("rules.account_read_failed", reason = reason).into()),
            Some(Ok(_)) => None,
        });
        if self.problem.is_some() {
            return cx.notify();
        }
        let (account, before) = (self.account, self.before.clone());
        let saved = self.mail.update(cx, |mail, cx| mail.save_rule(account, before, rule, window, cx));
        if saved.is_err() {
            self.problem = Some(t!("rules.main_closed").into());
            return cx.notify();
        }
        dialog_window::close(window, cx);
    }
}

fn row(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(LABEL)).flex_none().child(label.into()))
        .child(div().flex_1().min_w_0().child(content))
}

impl Render for RuleDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .when(self.named, |dialog| dialog.child(row(t!("rules.field.name"), Input::new(&self.name))))
            .child(div().text_xs().text_color(muted).child(t!("rules.heading.when")))
            .child(row(t!("rules.field.from"), Input::new(&self.from)))
            .child(row(t!("rules.field.to"), Input::new(&self.to)))
            .child(row(t!("rules.field.subject"), Input::new(&self.subject)))
            .child(row(
                "",
                Checkbox::new("rule-attachment").label(t!("rules.attachment")).checked(self.attachment).on_click(
                    cx.listener(|this, checked: &bool, _, cx| {
                        this.attachment = *checked;
                        cx.notify();
                    }),
                ),
            ))
            .child(div().text_xs().text_color(muted).child(t!("rules.heading.then")))
            .child(row(t!("rules.field.move_to"), Select::new(&self.move_to).disabled(self.delete)))
            .child(row(
                "",
                h_flex()
                    .gap_4()
                    .child(Checkbox::new("rule-read").label(t!("rules.mark_read")).checked(self.read).on_click(
                        cx.listener(|this, checked: &bool, _, cx| {
                            this.read = *checked;
                            cx.notify();
                        }),
                    ))
                    .child(Checkbox::new("rule-flag").label(t!("rules.flag")).checked(self.flag).on_click(cx.listener(
                        |this, checked: &bool, _, cx| {
                            this.flag = *checked;
                            cx.notify();
                        },
                    )))
                    .child(Checkbox::new("rule-delete").label(t!("rules.delete")).checked(self.delete).on_click(
                        cx.listener(|this, checked: &bool, _, cx| {
                            this.delete = *checked;
                            cx.notify();
                        }),
                    )),
            ))
            .child(match self.server(cx) {
                true => row(t!("rules.field.forward"), Input::new(&self.forward)),
                false => {
                    row("", div().text_xs().text_color(muted).whitespace_normal().child(t!("rules.forward.local")))
                }
            })
            .children(
                self.problem
                    .clone()
                    .map(|problem| row("", div().text_color(cx.theme().danger).whitespace_normal().child(problem))),
            )
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("rule-save")
                            .primary()
                            .label(t!("rules.save"))
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("rule-cancel")
                            .outline()
                            .label(t!("rules.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
