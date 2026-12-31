// The settings of the account in use, as its server has them.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sm_core::storage::{self, Row};
use sm_core::t;
use sm_engine::Command;

use crate::attachments_view::size_text;
use crate::auto_reply_page::AutoReplyPage;
use crate::categories_page::CategoriesPage;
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
}

const SHOWN_APART: usize = 3;
const SIZE: f32 = 90.;
const EMPTY: f32 = 90.;

pub struct AccountPages {
    mail: WeakEntity<MailWindow>,
    pub address: String,
    auto_reply: Option<Entity<AutoReplyPage>>,
    signatures: Option<Entity<SignaturesPage>>,
    categories: Option<Entity<CategoriesPage>>,
    _mail: Option<Subscription>,
}

impl MailWindow {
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

impl AccountPages {
    pub fn new(mail: WeakEntity<MailWindow>, address: String, cx: &mut Context<Self>) -> Self {
        let watch = mail.upgrade().map(|mail| cx.observe(&mail, |_, _, cx| cx.notify()));
        Self { mail, address, auto_reply: None, signatures: None, categories: None, _mail: watch }
    }

    // Asked each time the page is opened: it changes elsewhere too.
    pub fn opened(&mut self, page: AccountPage, window: &mut Window, cx: &mut Context<Self>) {
        if page == AccountPage::AutoReply {
            let page = |mail| cx.new(|cx| AutoReplyPage::new(&mail, self.address.clone(), window, cx));
            self.auto_reply = self.mail.upgrade().map(page);
            return;
        }
        if page == AccountPage::Categories {
            let page = |mail| cx.new(|cx| CategoriesPage::new(&mail, self.address.clone(), window, cx));
            self.categories = self.mail.upgrade().map(page);
            return;
        }
        if page == AccountPage::Signatures {
            let page = |mail| cx.new(|cx| SignaturesPage::new(&mail, self.address.clone(), window, cx));
            self.signatures = self.mail.upgrade().map(page);
            return;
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

    pub fn page(&self, page: AccountPage, cx: &mut Context<Self>) -> AnyElement {
        match page {
            AccountPage::Account => self.account(cx).into_any_element(),
            AccountPage::Shared => self.shared(cx).into_any_element(),
            AccountPage::AutoReply => div().children(self.auto_reply.clone()).into_any_element(),
            AccountPage::Categories => div().children(self.categories.clone()).into_any_element(),
            AccountPage::Signatures => div().children(self.signatures.clone()).into_any_element(),
            AccountPage::Storage => self.storage(cx).into_any_element(),
        }
    }

    fn account(&self, cx: &mut Context<Self>) -> Div {
        let Some(mail) = self.mail.upgrade() else { return div() };
        let mail = mail.read(cx);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let config = mail.configs.iter().find(|config| config.address == self.address);
        let known = mail.account_of(&self.address).and_then(|account| mail.identities.get(&account));
        let addresses = known.into_iter().flatten().map(|identity| {
            let name = Some(&identity.name).filter(|name| !name.is_empty());
            line(border)
                .child(div().flex_1().min_w_0().truncate().child(identity.address.clone()))
                .children(name.map(|name| div().text_color(muted).child(name.clone())))
        });
        let addresses: Vec<Div> = addresses.collect();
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
                    .child(
                        crate::ribbon::sized("account-rules")
                            .outline()
                            .label(t!("account.manager.rules"))
                            .on_click(cx.listener(|this, _, window, cx| this.over(window, cx, MailWindow::edit_rules))),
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
            .when(!addresses.is_empty(), |page| {
                page.child(
                    v_flex()
                        .gap_2()
                        .child(div().font_medium().child(t!("account.page.addresses")))
                        .child(boxed(border).children(addresses)),
                )
            })
    }

    fn shared(&self, cx: &mut Context<Self>) -> Div {
        let Some(mail) = self.mail.upgrade() else { return div() };
        let mail = mail.read(cx);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let config = mail.configs.iter().find(|config| config.address == self.address);
        if !config.is_some_and(shared_dialog::can_share) {
            return div().text_color(muted).whitespace_normal().child(t!("shared.unoffered"));
        }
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
