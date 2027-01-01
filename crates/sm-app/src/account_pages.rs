// One account's settings, as its server has them: groups, their pages beside them.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use sm_core::l10n::tr;
use sm_core::storage::{self, Row};
use sm_core::t;
use sm_engine::{AccountConfig, Command};

use crate::attachments_view::size_text;
use crate::auto_reply_page::AutoReplyPage;
use crate::categories_page::CategoriesPage;
use crate::rules::RulesPage;
use crate::settings_dialog::{framed, open_separate, rail, rail_row, titled};
use crate::signatures_page::SignaturesPage;
use crate::{MailWindow, account_dialog, role_icon, shared_dialog};

#[derive(Clone, Copy, PartialEq)]
pub enum AccountPage {
    Account,
    Shared,
    AutoReply,
    Signatures,
    Categories,
    Storage,
    Rules,
}

type Page = (AccountPage, &'static str);

const GROUPS: [(&str, IconName, &[Page]); 2] = [
    (
        "account.manager.column.account",
        IconName::CircleUser,
        &[
            (AccountPage::Account, "settings.page.account"),
            (AccountPage::Shared, "settings.page.shared"),
            (AccountPage::AutoReply, "auto_reply.title"),
            (AccountPage::Signatures, "signatures.title"),
            (AccountPage::Categories, "categories.title"),
            (AccountPage::Storage, "settings.page.storage"),
        ],
    ),
    ("settings.page.mail", IconName::Mail, &[(AccountPage::Rules, "rules.page")]),
];
const WIDTH: f32 = 1000.;

const SHOWN_APART: usize = 3;
const SIZE: f32 = 90.;
const EMPTY: f32 = 90.;

pub struct AccountSettings {
    mail: WeakEntity<MailWindow>,
    address: String,
    page: AccountPage,
    auto_reply: Option<Entity<AutoReplyPage>>,
    signatures: Option<Entity<SignaturesPage>>,
    categories: Option<Entity<CategoriesPage>>,
    rules: Option<Entity<RulesPage>>,
    alias: Entity<InputState>,
    problem: Option<String>,
    _watch: Vec<Subscription>,
}

// Left out where the server has nothing to set.
fn offered(page: AccountPage, config: Option<&AccountConfig>) -> bool {
    match page {
        AccountPage::Shared => config.is_some_and(shared_dialog::can_share),
        AccountPage::AutoReply => config.is_none_or(|config| config.pop3.is_none()),
        _ => true,
    }
}

impl MailWindow {
    // At the page last seen.
    pub fn open_account_settings(&mut self, account: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_account_page(account, self.account_page, window, cx);
    }

    pub fn open_account_page(
        &mut self,
        account: usize,
        page: AccountPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(address) = self.accounts.get(account).map(|account| account.address.clone()) else { return };
        let config = self.configs.iter().find(|config| config.address == address);
        let page = if offered(page, config) { page } else { AccountPage::Account };
        let title = format!("{} · {address}", t!("account.settings.title"));
        let mail = cx.weak_entity();
        let build =
            move |window: &mut Window, cx: &mut App| cx.new(|cx| AccountSettings::new(mail, address, page, window, cx));
        if dialog_window::separate() {
            return open_separate(title, WIDTH, window, cx, |_, window, cx| build(window, cx));
        }
        let view = build(window, cx);
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title.clone()).width(px(WIDTH)).overlay_closable(false).child(view.clone())
        });
    }

    pub fn ask_storage(&mut self, account: usize) {
        let Some(folders) = self.accounts.get(account).map(|account| storage::filled(&account.folders)) else { return };
        self.engine.send(account, Command::Storage(folders));
    }
}

fn line(border: Hsla) -> Div {
    h_flex().min_h(px(40.)).px_3().gap_2().border_t_1().border_color(border)
}

fn boxed(border: Hsla) -> Div {
    v_flex().border_1().border_color(border).rounded(px(6.)).overflow_hidden()
}

impl AccountSettings {
    fn new(
        mail: WeakEntity<MailWindow>,
        address: String,
        page: AccountPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let alias = cx.new(|cx| InputState::new(window, cx).placeholder(t!("account.field.aliases.placeholder")));
        let mut watch = vec![cx.subscribe_in(&alias, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add_aliases(window, cx),
            InputEvent::Change => {
                this.problem = None;
                cx.notify();
            }
            _ => {}
        })];
        watch.extend(mail.upgrade().map(|mail| cx.observe(&mail, |_, _, cx| cx.notify())));
        // The opener is still at work on the main window.
        cx.defer_in(window, move |this, window, cx| this.show(page, window, cx));
        Self {
            mail,
            address,
            page,
            auto_reply: None,
            signatures: None,
            categories: None,
            rules: None,
            alias,
            problem: None,
            _watch: watch,
        }
    }

    // Asked each time the page is opened: it changes elsewhere too.
    fn show(&mut self, page: AccountPage, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        let _ = self.mail.update(cx, |mail, _| mail.account_page = page);
        cx.notify();
        let (Some(mail), address) = (self.mail.upgrade(), self.address.clone()) else { return };
        match page {
            AccountPage::AutoReply => {
                self.auto_reply = Some(cx.new(|cx| AutoReplyPage::new(&mail, address, window, cx)));
            }
            AccountPage::Categories => {
                self.categories = Some(cx.new(|cx| CategoriesPage::new(&mail, address, window, cx)));
            }
            AccountPage::Signatures => {
                self.signatures = Some(cx.new(|cx| SignaturesPage::new(&mail, address, window, cx)));
            }
            AccountPage::Rules => self.rules = Some(cx.new(|cx| RulesPage::new(&mail, address, cx))),
            _ => {}
        }
        let _ = self.mail.update(cx, |mail, _| {
            let Some(account) = mail.account_of(&self.address) else { return };
            match page {
                AccountPage::Account => mail.engine.send(account, Command::Identities),
                AccountPage::Storage => {
                    mail.storages.remove(&account);
                    mail.ask_storage(account);
                }
                _ => {}
            }
        });
    }

    fn over(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut MailWindow, usize, &mut Window, &mut Context<MailWindow>),
    ) {
        let _ = self.mail.update(cx, |mail, cx| {
            if let Some(account) = mail.account_of(&self.address) {
                run(mail, account, window, cx);
            }
        });
    }

    fn page(&self, page: AccountPage, cx: &mut Context<Self>) -> AnyElement {
        match page {
            AccountPage::Account => self.account(cx).into_any_element(),
            AccountPage::Shared => self.shared(cx).into_any_element(),
            AccountPage::AutoReply => div().children(self.auto_reply.clone()).into_any_element(),
            AccountPage::Categories => div().children(self.categories.clone()).into_any_element(),
            AccountPage::Signatures => div().children(self.signatures.clone()).into_any_element(),
            AccountPage::Storage => self.storage(cx).into_any_element(),
            AccountPage::Rules => div().children(self.rules.clone()).into_any_element(),
        }
    }

    fn add_aliases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.alias.read(cx).value().to_string();
        let found = match sm_core::parse_addresses(&typed) {
            Ok(found) => found,
            Err(wrong) => {
                self.problem = Some(t!("contacts.bad_address", address = wrong));
                return cx.notify();
            }
        };
        self.over(window, cx, |mail, account, window, cx| {
            let known = mail.senders(account).into_iter().map(|(_, identity)| identity.address).collect();
            let more = sm_core::unknown_addresses(found, known);
            let more = more.iter().map(sm_core::respond::shown);
            let address = mail.accounts[account].address.clone();
            mail.change_config(&address, window, cx, |config| config.aliases.extend(more));
        });
        self.alias.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn account(&self, cx: &mut Context<Self>) -> Div {
        let Some(mail) = self.mail.upgrade() else { return div() };
        let mail = mail.read(cx);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let config = mail.configs.iter().find(|config| config.address == self.address);
        let known = mail.account_of(&self.address).and_then(|account| mail.identities.get(&account));
        let known = known.into_iter().flatten().map(|identity| (identity.address.clone(), identity.name.clone()));
        let mut own: Vec<(String, String)> = known.collect();
        if own.is_empty() {
            own.push((self.address.clone(), String::new()));
        }
        let entry = |address: String, name: String| {
            line(border)
                .child(div().flex_1().min_w_0().truncate().child(address))
                .when(!name.is_empty(), |row| row.child(div().text_color(muted).child(name)))
        };
        let aliases = config.map(|config| config.aliases.clone()).unwrap_or_default();
        let aliases = aliases.into_iter().enumerate().map(|(at, alias)| {
            let mailbox = sm_core::parse_addresses(&alias).ok().and_then(|found| found.into_iter().next());
            let (address, name) = mailbox.map_or((alias.clone(), String::new()), |one| (one.address, one.name));
            entry(address, name).child(
                crate::ribbon::sized(("alias-remove", at))
                    .ghost()
                    .icon(IconName::Trash)
                    .tooltip(t!("composer.attachment.remove"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let (address, alias) = (this.address.clone(), alias.clone());
                        this.over(window, cx, |mail, _, window, cx| {
                            mail.change_config(&address, window, cx, |config| {
                                config.aliases.retain(|kept| *kept != alias)
                            });
                        })
                    })),
            )
        });
        let aliases: Vec<Div> = aliases.collect();
        let addresses = own.into_iter().map(|(address, name)| entry(address, name)).chain(aliases);
        let addresses = addresses.enumerate().map(|(at, row)| row.when(at == 0, |row| row.border_t_0()));
        let addresses: Vec<Div> = addresses.collect();
        let add = config.map(|_| {
            h_flex().gap_2().child(div().flex_1().min_w_0().child(Input::new(&self.alias))).child(
                crate::ribbon::sized("alias-add")
                    .outline()
                    .icon(IconName::Plus)
                    .label(t!("shared.add"))
                    .on_click(cx.listener(|this, _, window, cx| this.add_aliases(window, cx))),
            )
        });
        let problem = self.problem.clone();
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .children(config.map(account_dialog::logo))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_semibold().truncate().child(self.address.clone()))
                            .children(config.map(|config| {
                                div().text_xs().text_color(muted).child(account_dialog::service_name(config))
                            })),
                    )
                    .when(config.is_some(), |row| {
                        row.child(
                            crate::ribbon::sized("account-edit").outline().label(t!("account.manager.edit")).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.over(window, cx, |mail, account, window, cx| {
                                        mail.edit_account(Some(account), window, cx)
                                    })
                                }),
                            ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child(t!("account.page.addresses")))
                    .child(boxed(border).children(addresses))
                    .children(add)
                    .children(problem.map(|text| div().text_color(cx.theme().danger).child(text))),
            )
    }

    fn shared(&self, cx: &mut Context<Self>) -> Div {
        let Some(mail) = self.mail.upgrade() else { return div() };
        let mail = mail.read(cx);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let open = mail.configs.iter().filter(|config| config.owner.as_ref() == Some(&self.address));
        let rows: Vec<Div> = open
            .enumerate()
            .map(|(at, config)| {
                let address = config.address.clone();
                let remove = crate::ribbon::sized(("shared-remove", at)).ghost().icon(IconName::Trash);
                line(border)
                    .when(at == 0, |row| row.border_t_0())
                    .child(Icon::new(IconName::Users).size_4().text_color(muted))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .py_1()
                            .child(div().truncate().child(config.name.clone()))
                            .child(div().text_xs().text_color(muted).truncate().child(address.clone())),
                    )
                    .child(remove.tooltip(t!("account.manager.remove")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            let _ = this.mail.update(cx, |mail, cx| {
                                if let Some(account) = mail.account_of(&address) {
                                    mail.ask_remove(account, window, cx);
                                }
                            });
                        },
                    )))
            })
            .collect();
        v_flex()
            .gap_3()
            .child(
                h_flex().justify_end().child(
                    crate::ribbon::sized("shared-add")
                        .primary()
                        .icon(IconName::Plus)
                        .label(t!("account.manager.add_shared"))
                        .on_click(cx.listener(|this, _, window, cx| this.over(window, cx, MailWindow::add_shared))),
                ),
            )
            .child(match rows.is_empty() {
                true => div().text_color(muted).child(t!("shared.none_open")),
                false => boxed(border).children(rows),
            })
    }

    fn storage(&self, cx: &mut Context<Self>) -> Div {
        let Some(mail) = self.mail.upgrade() else { return div() };
        let mail = mail.read(cx);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let colors = [theme.primary, theme.warning, theme.success];
        let Some(account) = mail.account_of(&self.address) else { return div() };
        let storage = match mail.storages.get(&account) {
            None => return div().text_color(muted).child(t!("shared.asking")),
            Some(Err(reason)) => return div().text_color(theme.danger).whitespace_normal().child(reason.clone()),
            Some(Ok(storage)) => storage,
        };
        let folders = &mail.accounts[account].folders;
        let rows = storage.rows(folders);
        let used = size_text(storage.taken());
        let told = match storage.limit {
            Some(limit) => {
                let percent = format!("{:.1}", storage.taken() as f64 * 100. / limit.max(1) as f64);
                t!("storage.used_of", used = used, limit = size_text(limit), percent = percent)
            }
            None => t!("storage.used", used = used),
        };
        // Gmail's labels overlap, so their sizes do not add up.
        let apart = if sm_core::labels(folders) { 0 } else { SHOWN_APART };
        let (shares, rest) = storage.shares(&rows, apart);
        let piece = |share: f32, color: Hsla| div().h_full().w(relative(share)).bg(color);
        let bar = h_flex()
            .h(px(12.))
            .w_full()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(theme.muted)
            .children(shares.iter().zip(colors).map(|(share, color)| piece(*share, color)))
            .child(piece(rest, if apart == 0 { colors[0] } else { muted }));
        let mark = |color: Hsla, name: String| {
            h_flex().gap_1p5().child(div().size(px(8.)).rounded_full().bg(color)).child(name)
        };
        let legend = (apart > 0).then(|| {
            h_flex()
                .gap_4()
                .flex_wrap()
                .text_xs()
                .children(rows.iter().zip(colors).map(|(row, color)| mark(color, row.name.clone())))
                .when(rest > 0., |legend| legend.child(mark(muted, t!("storage.other"))))
        });
        let head = h_flex()
            .h(px(32.))
            .px_3()
            .gap_2()
            .bg(theme.muted)
            .text_color(muted)
            .child(div().flex_1().child(t!("menu.folder")))
            .child(div().w(px(SIZE)).text_right().child(t!("storage.size")))
            .child(div().w(px(SIZE)).text_right().child(t!("ribbon.messages")))
            .child(div().w(px(EMPTY)));
        let table = boxed(border)
            .child(head)
            .children(rows.iter().enumerate().map(|(at, row)| self.folder_row(at, row, muted, border, cx)));
        v_flex()
            .gap_3()
            .child(told)
            .child(bar)
            .children(legend)
            .when(storage.limit.is_none(), |page| {
                page.child(div().text_xs().text_color(muted).whitespace_normal().child(t!("storage.no_limit")))
            })
            .child(table)
    }

    fn folder_row(&self, at: usize, row: &Row, muted: Hsla, border: Hsla, cx: &Context<Self>) -> Div {
        let (id, name) = (row.id.clone(), row.name.clone());
        line(border)
            .child(Icon::new(role_icon(row.role)).size_4().text_color(muted))
            .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
            .child(div().w(px(SIZE)).text_right().child(size_text(row.size)))
            .child(div().w(px(SIZE)).text_right().child(row.total.to_string()))
            .child(
                h_flex().w(px(EMPTY)).justify_end().child(
                    crate::ribbon::sized(("storage-empty", at))
                        .ghost()
                        .label(t!("folder.empty.button"))
                        .disabled(row.total == 0)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.over(window, cx, |mail, account, window, cx| {
                                mail.ask_empty_folder(account, &id, &name, window, cx)
                            })
                        })),
                ),
            )
    }
}

impl Render for AccountSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (strong, soft) = ((theme.primary, theme.primary_foreground), theme.primary.opacity(0.16));
        let soft = (soft, theme.foreground);
        let holds = |pages: &[Page]| pages.iter().any(|(page, _)| *page == self.page);
        let (_, _, pages) = GROUPS.into_iter().find(|(_, _, pages)| holds(pages)).unwrap_or(GROUPS[0]);
        let name = pages.iter().find(|(page, _)| *page == self.page).map_or("", |(_, name)| name);
        let groups = GROUPS.into_iter().map(|(label, icon, pages)| {
            let first = pages[0].0;
            let chosen = holds(pages);
            rail_row(label, Some(icon), tr(label), chosen.then_some(strong), cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    if !chosen {
                        this.show(first, window, cx);
                    }
                },
            ))
        });
        let groups = rail("account-groups", 150.).bg(theme.muted).children(groups);
        let mail = self.mail.upgrade();
        let config =
            mail.as_ref().and_then(|mail| mail.read(cx).configs.iter().find(|config| config.address == self.address));
        let shown: Vec<Page> = pages.iter().copied().filter(|(page, _)| offered(*page, config)).collect();
        let rows = shown.into_iter().map(|(page, label)| {
            rail_row(label, None, tr(label), (page == self.page).then_some(soft), cx)
                .on_click(cx.listener(move |this, _, window, cx| this.show(page, window, cx)))
        });
        let rows = rail("account-pages", 180.).children(rows);
        let page = titled(tr(name), [self.page(self.page, cx)], cx);
        let close = crate::ribbon::sized("account-settings-close")
            .outline()
            .label(t!("common.close"))
            .min_w(px(80.))
            .on_click(|_, window, cx| dialog_window::close(window, cx));
        let close = h_flex().justify_end().child(close).into_any_element();
        let title = format!("{} · {}", t!("account.settings.title"), self.address);
        framed(title, h_flex().child(groups).child(rows).child(page), Some(close), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountPage, offered};
    use sm_engine::AccountConfig;

    #[test]
    fn leaves_out_what_a_server_cannot_set() {
        let account = |server: &str| -> AccountConfig {
            toml::from_str(&format!("name = \"A\"\naddress = \"a@example.com\"\ncolor = 1\nicon = \"mail\"\n{server}"))
                .unwrap()
        };
        let host = "{ host = \"mail.example.com\", port = 1, username = \"a\" }";
        let (pop3, imap) = (account(&format!("pop3 = {host}")), account(&format!("imap = {host}")));
        for page in [AccountPage::Shared, AccountPage::AutoReply] {
            assert!(offered(page, Some(&imap)) && !offered(page, Some(&pop3)));
        }
        assert!(offered(AccountPage::Rules, Some(&pop3)));
    }
}
