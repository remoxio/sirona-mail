// Another's or a shared mailbox, opened with an account's own sign-in: Exchange and Microsoft 365 by its
// address, IMAP and JMAP servers from the ones they list.
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::{SharedMailbox, t};
use sm_engine::{AccountConfig, Command, Provider};

use crate::MailWindow;

// Found by the address alone, or picked from what the server lists.
pub fn by_address(owner: &AccountConfig) -> bool {
    owner.ews.is_some() || (owner.imap.is_none() && owner.jmap.is_none())
}

// POP3 sees only the Inbox; Gmail shares no mailboxes with other apps.
pub fn can_share(owner: &AccountConfig) -> bool {
    owner.owner.is_none()
        && owner.pop3.is_none()
        && !owner.oauth.as_ref().is_some_and(|oauth| oauth.provider == Provider::Google)
}

// Its name and address over the owner's servers; calendars and contacts only where Exchange keeps them.
pub fn shared_account(owner: &AccountConfig, name: &str, address: &str, place: &str, color: u32) -> AccountConfig {
    let exchange = by_address(owner);
    AccountConfig {
        name: name.into(),
        address: address.into(),
        color,
        icon: "users".into(),
        sender: Some(name.into()),
        owner: Some(owner.address.clone()),
        place: place.into(),
        mail: true,
        calendar: exchange,
        contacts: exchange,
        tasks: false,
        notes: false,
        signature: String::new(),
        aliases: Vec::new(),
        rules: Vec::new(),
        unoffered: Vec::new(),
        subscriptions: Vec::new(),
        ..owner.clone()
    }
}

impl MailWindow {
    pub fn add_shared(&mut self, account: usize, parent: &mut Window, cx: &mut Context<Self>) {
        let address = self.address(account);
        let Some(owner) = self.configs.iter().find(|config| config.address == address).cloned() else { return };
        if !can_share(&owner) {
            let note = gpui_kit::component::notification::Notification::info(t!("shared.unoffered"));
            return gpui_kit::component::WindowExt::push_notification(parent, note, cx);
        }
        let seen = self.shared_found.get(&account).map_or(0, |(number, _)| *number);
        let listed = !by_address(&owner);
        if listed {
            self.engine.send(account, Command::SharedMailboxes);
        }
        let mail = cx.entity();
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| SharedDialog::new(mail, owner, seen, listed, window, cx))
        };
        let add = |view: &Entity<SharedDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.add(window, cx));
            false
        };
        dialog_window::show(t!("shared.title"), size(px(480.), px(420.)), parent, cx, build, add);
    }
}

pub struct SharedDialog {
    mail: WeakEntity<MailWindow>,
    owner: AccountConfig,
    seen: u64,
    // None while the server is asked.
    found: Option<Vec<SharedMailbox>>,
    listed: bool,
    picked: Option<usize>,
    name: Entity<InputState>,
    address: Entity<InputState>,
    problem: Option<SharedString>,
    _mail: Subscription,
}

impl SharedDialog {
    fn new(
        mail: Entity<MailWindow>,
        owner: AccountConfig,
        seen: u64,
        listed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe_in(&mail, window, |this, mail, window, cx| this.heard(&mail, window, cx));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("support@example.com"));
        Self {
            mail: mail.downgrade(),
            owner,
            seen,
            found: if listed { None } else { Some(Vec::new()) },
            listed,
            picked: None,
            name: cx.new(|cx| InputState::new(window, cx)),
            address,
            problem: None,
            _mail: subscription,
        }
    }

    fn heard(&mut self, mail: &Entity<MailWindow>, _: &mut Window, cx: &mut Context<Self>) {
        let mail = mail.read(cx);
        let found = mail.account_of(&self.owner.address).and_then(|account| mail.shared_found.get(&account)).cloned();
        let Some((number, answer)) = found.filter(|(number, _)| *number != self.seen) else { return };
        self.seen = number;
        match answer {
            Ok(found) => self.found = Some(found),
            Err(reason) => {
                self.found = Some(Vec::new());
                self.problem = Some(t!("shared.list_failed", reason = reason).into());
            }
        }
        cx.notify();
    }

    fn pick(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mailbox) = self.found.as_ref().and_then(|found| found.get(at)).cloned() else { return };
        self.picked = Some(at);
        // An address to send from; the owner's domain when the server names only the user.
        let domain = self.owner.address.rsplit_once('@').map_or("", |(_, domain)| domain);
        let address = match mailbox.address.is_empty() {
            true => format!("{}@{domain}", mailbox.name.to_lowercase().replace(' ', ".")),
            false => mailbox.address.clone(),
        };
        self.name.update(cx, |input, cx| input.set_value(mailbox.name.clone(), window, cx));
        self.address.update(cx, |input, cx| input.set_value(address, window, cx));
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address.read(cx).value().trim().to_string();
        let name = Some(self.name.read(cx).value().trim().to_string()).filter(|name| !name.is_empty());
        let name = name.unwrap_or_else(|| address.split('@').next().unwrap_or_default().to_string());
        let place = match (self.listed, self.picked.and_then(|at| self.found.as_ref()?.get(at))) {
            (false, _) => Some(String::new()),
            (true, picked) => picked.map(|mailbox| mailbox.place.clone()),
        };
        let valid = matches!(sm_core::parse_addresses(&address).as_deref(), Ok([_]));
        self.problem = match (&place, valid) {
            (None, _) => Some(t!("shared.pick_one").into()),
            (_, false) => Some(t!("shared.bad_address").into()),
            _ => None,
        };
        let (Some(place), None) = (place, &self.problem) else { return cx.notify() };
        let owner = self.owner.clone();
        let added = self.mail.update(cx, |mail, cx| {
            if mail.configs.iter().any(|config| config.address.eq_ignore_ascii_case(&address)) {
                return Err(t!("shared.exists"));
            }
            let account =
                shared_account(&owner, &name, &address, &place, crate::account_dialog::color_at(mail.accounts.len()));
            sm_engine::put_account(&mail.profile, &account)?;
            let (weak, home) = (cx.weak_entity(), mail.home);
            home.run(cx, move |window, cx| {
                let _ = weak.update(cx, |mail, cx| mail.accounts_saved(Some(address), window, cx));
            });
            Ok(())
        });
        match added {
            Ok(Ok(())) => return dialog_window::close(window, cx),
            Ok(Err(problem)) => self.problem = Some(problem.into()),
            Err(_) => self.problem = Some(t!("auto_reply.main_closed").into()),
        }
        cx.notify();
    }
}

impl Render for SharedDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, hover, accent) = (theme.muted_foreground, theme.border, theme.list_hover, theme.primary);
        let intro = match self.listed {
            true => t!("shared.intro.listed"),
            false => t!("shared.intro.address", owner = self.owner.address),
        };
        let list = self.listed.then(|| match &self.found {
            None => div().text_color(muted).child(t!("shared.asking")).into_any_element(),
            Some(found) if found.is_empty() => div().text_color(muted).child(t!("shared.none")).into_any_element(),
            Some(found) => v_flex()
                .id("shared-list")
                .max_h(px(150.))
                .overflow_y_scroll()
                .rounded(theme.radius)
                .border_1()
                .border_color(border)
                .children(found.iter().enumerate().map(|(at, mailbox)| {
                    let picked = self.picked == Some(at);
                    h_flex()
                        .id(("shared", at))
                        .px_3()
                        .py_1p5()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|row| row.bg(hover))
                        .when(picked, |row| row.bg(accent.opacity(0.15)))
                        .child(div().flex_1().min_w_0().truncate().child(mailbox.name.clone()))
                        .child(div().text_xs().text_color(muted).child(mailbox.place.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| this.pick(at, window, cx)))
                }))
                .into_any_element(),
        });
        let ready = self.found.is_some();
        let field = |label: String, input: &Entity<InputState>| {
            h_flex()
                .gap_3()
                .child(div().w(px(80.)).flex_none().child(label))
                .child(div().flex_1().child(Input::new(input)))
        };
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(div().whitespace_normal().child(intro))
            .children(list)
            .child(field(t!("shared.address"), &self.address))
            .child(field(t!("shared.name"), &self.name))
            .child(div().text_xs().text_color(muted).whitespace_normal().child(t!("shared.note")))
            .children(
                self.problem.clone().map(|problem| div().text_color(theme.danger).whitespace_normal().child(problem)),
            )
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("shared-add")
                            .primary()
                            .label(t!("shared.add"))
                            .min_w(px(80.))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("shared-cancel")
                            .outline()
                            .label(t!("auto_reply.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{by_address, can_share, shared_account};

    #[test]
    fn a_shared_mailbox_keeps_its_owners_servers_and_only_mail_on_imap() {
        let text = "[[account]]\nname = \"Me\"\naddress = \"me@example.com\"\ncolor = 1\nicon = \"mail\"\n\
             imap = { host = \"imap.example.com\", port = 993, username = \"me\" }\n";
        let dir = std::env::temp_dir().join(format!("sm-shared-{}", std::process::id()));
        let profile = sm_engine::Profile::open_at(dir.clone()).unwrap();
        std::fs::write(profile.file("accounts.toml"), text).unwrap();
        let owner = sm_engine::load_accounts(&profile).unwrap().remove(0);
        assert!(can_share(&owner) && !by_address(&owner));
        let shared = shared_account(&owner, "Support", "support@example.com", "Other Users/support", 2);
        assert_eq!(
            (shared.owner.as_deref(), shared.calendar, shared.imap.is_some()),
            (Some("me@example.com"), false, true)
        );
        assert!(!can_share(&shared));
        sm_engine::put_account(&profile, &shared).unwrap();
        let back = sm_engine::load_accounts(&profile).unwrap();
        assert_eq!((back.len(), back[1].place.as_str()), (2, "Other Users/support"));
        let written = std::fs::read_to_string(profile.file("accounts.toml")).unwrap();
        assert_eq!(written.matches("imap =").count(), 1, "{written}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
