use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::{FolderRole, MessageSummary, Rule};
use sm_engine::Command;

use crate::{MailWindow, folder_tree};

const LABEL: f32 = 110.;

// Answer number, and the rules or why not.
pub type Asked = (u64, Result<Option<Vec<Rule>>, String>);

// The first matching rule's reads and moves; deleting goes to Trash.
pub fn planned(
    rules: &[Rule],
    messages: &[&MessageSummary],
    trash: Option<&str>,
) -> (Vec<String>, Vec<(String, Vec<String>)>) {
    let (mut read, mut moves) = (Vec::new(), Vec::<(String, Vec<String>)>::new());
    for message in messages {
        let Some(rule) = rules.iter().find(|rule| rule.matches(message)) else { continue };
        if rule.read && message.unread {
            read.push(message.id.clone());
        }
        let to = match rule.delete {
            true => trash.unwrap_or_default(),
            false => &rule.move_to,
        };
        if to.is_empty() {
            continue;
        }
        match moves.iter_mut().find(|(target, _)| target == to) {
            Some((_, ids)) => ids.push(message.id.clone()),
            None => moves.push((to.to_string(), vec![message.id.clone()])),
        }
    }
    (read, moves)
}

fn summary(rule: &Rule, folder_name: impl Fn(&str) -> String) -> String {
    let mut when: Vec<String> = [("From", &rule.from), ("To", &rule.to), ("Subject", &rule.subject)]
        .iter()
        .filter(|(_, text)| !text.trim().is_empty())
        .map(|(what, text)| format!("{what} contains “{}”", text.trim()))
        .collect();
    if when.is_empty() {
        when.push("Every message".into());
    }
    let mut then = Vec::new();
    if rule.read {
        then.push("mark as read".to_string());
    }
    if rule.delete {
        then.push("delete".into());
    } else if !rule.move_to.is_empty() {
        then.push(format!("move to {}", folder_name(&rule.move_to)));
    }
    format!("{} → {}", when.join(", "), then.join(", "))
}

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
        let title = format!("Rules for {}", self.accounts[account].name);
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
        let mut folders = vec![(String::new(), SharedString::from("Don't move"))];
        for row in folder_tree::rows(account, &self.accounts[account].folders, &HashSet::new()) {
            folders.push((row.folder.id.clone(), format!("{}{}", "    ".repeat(row.depth), row.folder.name).into()));
        }
        let title = if before.is_some() { "Edit rule" } else { "New rule" };
        let mail = cx.weak_entity();
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| RuleDialog::new(mail, account, (before, start), folders, !gmail, window, cx))
        };
        let save = |view: &Entity<RuleDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title.into(), size(px(500.), px(440.)), parent, cx, build, save);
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
            let note = Notification::warning("The sample accounts keep no rules. Add your own account first.");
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
    pub fn run_rules(&mut self, account: usize, folder: &str, list: &[MessageSummary], all: bool) {
        let Some(rules) = self.app_rules(account).filter(|rules| !rules.is_empty()) else { return };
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
        let trash = folder_tree::with_role(folders, FolderRole::Trash).map(|trash| trash.id.as_str());
        let (read, moves) = planned(&rules, &arrived, trash);
        for id in &read {
            self.engine.send(account, Command::SetRead(folder.to_string(), id.clone(), true));
        }
        for (to, ids) in moves.iter().cloned() {
            self.engine.send(account, Command::Move(folder.to_string(), ids, to));
        }
        if !read.is_empty() || !moves.is_empty() {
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
            None => Some("Reading the rules…".to_string()),
            Some(Err(reason)) => Some(format!("The rules could not be read: {reason}")),
            Some(Ok(true)) => None,
            Some(Ok(false)) => {
                Some("This server keeps no rules, so Sirona Mail runs these on new Inbox mail while it is open.".into())
            }
        };
        let rows = rules.iter().enumerate().map(|(at, rule)| {
            let text = summary(rule, |id| mail.rule_folder(account, id));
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
                        .when(!rule.on, |row| row.child(div().text_xs().text_color(muted).child("Off")))
                        .when(locked, |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Does more than shown here; change it on the web."),
                            )
                        }),
                )
                .child(
                    Button::new(("edit-rule", at))
                        .ghost()
                        .small()
                        .icon(IconName::Pencil)
                        .disabled(locked)
                        .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(edited.clone()), window, cx))),
                )
                .child(Button::new(("delete-rule", at)).ghost().small().icon(IconName::Trash).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let (mail, account, rule) = (this.mail.clone(), this.account, deleted.clone());
                        let title = "Delete this rule?".to_string();
                        dialog_window::question(
                            title,
                            String::new(),
                            "Delete".into(),
                            true,
                            window,
                            cx,
                            move |window, cx| {
                                let rule = rule.clone();
                                let _ = mail.update(cx, |mail, cx| mail.delete_rule(account, rule, window, cx));
                            },
                        );
                    },
                )))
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
                    .when(ready && rules.is_empty(), |list| list.child(div().text_color(muted).child("No rules yet."))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("new-rule")
                            .outline()
                            .icon(IconName::Plus)
                            .label("New rule")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx))),
                    )
                    .when(app_run, |row| {
                        row.child(Button::new("run-rules").outline().label("Run on Inbox now").on_click(cx.listener(
                            |this, _, _, cx| {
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
                            },
                        )))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("rules-close")
                            .primary()
                            .label("Close")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
            )
    }
}

pub struct RuleDialog {
    mail: WeakEntity<MailWindow>,
    account: usize,
    before: Option<Rule>,
    named: bool,
    name: Entity<InputState>,
    from: Entity<InputState>,
    to: Entity<InputState>,
    subject: Entity<InputState>,
    folders: Vec<String>,
    move_to: Entity<SelectState<Vec<SharedString>>>,
    read: bool,
    delete: bool,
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
            mail,
            account,
            named,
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
            ..self.before.clone().unwrap_or(Rule { on: true, ..Rule::default() })
        };
        self.problem = if rule.from.is_empty() && rule.to.is_empty() && rule.subject.is_empty() {
            Some("Say which mail: fill in From, To or Subject.".into())
        } else if !rule.read && !rule.delete && rule.move_to.is_empty() {
            Some("Say what to do: move, mark as read or delete.".into())
        } else {
            None
        };
        let known = self.mail.upgrade().map(|mail| mail.read(cx).on_server(self.account));
        self.problem = self.problem.take().or(match known.flatten() {
            None => Some("Still reading this account's rules; try again in a moment.".into()),
            Some(Err(reason)) => Some(format!("The account's rules could not be read: {reason}").into()),
            Some(Ok(_)) => None,
        });
        if self.problem.is_some() {
            return cx.notify();
        }
        let (account, before) = (self.account, self.before.clone());
        let saved = self.mail.update(cx, |mail, cx| mail.save_rule(account, before, rule, window, cx));
        if saved.is_err() {
            self.problem = Some("The main window is closed.".into());
            return cx.notify();
        }
        dialog_window::close(window, cx);
    }
}

fn row(label: &'static str, content: impl IntoElement) -> Div {
    h_flex().gap_3().child(div().w(px(LABEL)).flex_none().child(label)).child(div().flex_1().min_w_0().child(content))
}

impl Render for RuleDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .when(self.named, |dialog| dialog.child(row("Name", Input::new(&self.name))))
            .child(div().text_xs().text_color(muted).child("WHEN A NEW MESSAGE ARRIVES"))
            .child(row("From contains", Input::new(&self.from)))
            .child(row("To contains", Input::new(&self.to)))
            .child(row("Subject contains", Input::new(&self.subject)))
            .child(div().text_xs().text_color(muted).child("DO THIS"))
            .child(row("Move to", Select::new(&self.move_to).disabled(self.delete)))
            .child(row(
                "",
                h_flex()
                    .gap_4()
                    .child(Checkbox::new("rule-read").label("Mark as read").checked(self.read).on_click(cx.listener(
                        |this, checked: &bool, _, cx| {
                            this.read = *checked;
                            cx.notify();
                        },
                    )))
                    .child(Checkbox::new("rule-delete").label("Delete").checked(self.delete).on_click(cx.listener(
                        |this, checked: &bool, _, cx| {
                            this.delete = *checked;
                            cx.notify();
                        },
                    ))),
            ))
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
                        Button::new("rule-save")
                            .primary()
                            .label("Save")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("rule-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::planned;
    use sm_core::{MessageSummary, Rule};

    #[test]
    fn the_first_matching_rule_reads_and_moves() {
        let message = |id: &str, from: &str, subject: &str| MessageSummary {
            id: id.into(),
            from: from.into(),
            from_address: format!("{}@x.com", from.to_lowercase()),
            subject: subject.into(),
            unread: true,
            ..MessageSummary::default()
        };
        let rules = [
            Rule { from: "NEWS@x.com".into(), move_to: "Feeds".into(), read: true, ..Rule::default() },
            Rule { subject: "win".into(), delete: true, ..Rule::default() },
            Rule { subject: "Weekly".into(), move_to: "Other".into(), ..Rule::default() },
        ];
        let list = [
            message("1", "News", "Weekly"),
            message("2", "Ann", "You WIN"),
            message("3", "Bob", "Lunch"),
            message("4", "News", "Today"),
        ];
        let listed: Vec<&MessageSummary> = list.iter().collect();
        let (read, moves) = planned(&rules, &listed, Some("Trash"));
        assert_eq!(read, ["1", "4"]);
        assert_eq!(
            moves,
            [("Feeds".to_string(), vec!["1".to_string(), "4".into()]), ("Trash".into(), vec!["2".into()])]
        );
        assert!(planned(&rules[1..2], &listed, None).1.is_empty());
    }
}
