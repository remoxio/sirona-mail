use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use sm_core::t;

use crate::session::View;
use crate::{MailWindow, Status, VIEWS, account_dialog, view_title};

const WIDTH: f32 = 1000.;
const NAME: f32 = 180.;
const ROW: f32 = 36.;
// A tick per tab, then Status and the row's menu.
const CHECK: f32 = 68.;
const STATUS: f32 = 124.;
const MORE: f32 = 36.;

type Run = fn(&WeakEntity<MailWindow>, &str, &mut Window, &mut App);

// In the account's row menu and its rail card's.
fn actions(menu: PopupMenu, item: impl Fn(String, Run) -> PopupMenuItem) -> PopupMenu {
    menu.item(item(t!("account.manager.edit"), edit)).item(item(t!("account.manager.remove"), remove))
}

impl MailWindow {
    pub fn manage_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_manager(None, window, cx);
    }

    // With `then`, its account chosen and its action open over the manager.
    fn open_manager(&mut self, then: Option<(String, Run)>, window: &mut Window, cx: &mut Context<Self>) {
        let mail = cx.weak_entity();
        let picked = match &then {
            Some((address, _)) => Some(address.clone()),
            None => self.accounts.get(self.selected.0).map(|account| account.address.clone()),
        };
        let build = move |owner, window: &mut Window, cx: &mut App| {
            if let Some((address, run)) = then {
                let mail = mail.clone();
                window.defer(cx, move |window, cx| run(&mail, &address, window, cx));
            }
            cx.new(|cx| AccountManager::new(mail, owner, picked, cx))
        };
        dialog_window::show(t!("account.manager.title"), size(px(WIDTH), px(380.)), window, cx, build, |_, _, _| true);
    }

    // Right click on an account in the rail.
    pub fn account_menu(&self, index: usize, menu: PopupMenu, mail: WeakEntity<Self>) -> PopupMenu {
        let Some(address) = self.accounts.get(index).map(|account| account.address.clone()) else { return menu };
        let (owner, own) = (mail.clone(), address.clone());
        let settings = PopupMenuItem::new(t!("rail.menu.account_settings"))
            .on_click(move |_, window, cx| settings(&owner, &own, window, cx));
        actions(menu.item(settings).separator(), |label, run| {
            let (mail, address) = (mail.clone(), address.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let then = Some((address.clone(), run));
                let _ = mail.update(cx, |mail, cx| mail.open_manager(then, window, cx));
            })
        })
    }
}

// Dialogs open over the manager.
fn over(
    mail: &WeakEntity<MailWindow>,
    address: &str,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut MailWindow, usize, &mut Window, &mut Context<MailWindow>),
) {
    let _ = mail.update(cx, |mail, cx| {
        if let Some(index) = mail.account_of(address) {
            f(mail, index, window, cx);
        }
    });
}

fn edit(mail: &WeakEntity<MailWindow>, address: &str, window: &mut Window, cx: &mut App) {
    over(mail, address, window, cx, |mail, index, window, cx| mail.edit_account(Some(index), window, cx));
}

fn remove(mail: &WeakEntity<MailWindow>, address: &str, window: &mut Window, cx: &mut App) {
    over(mail, address, window, cx, |mail, index, window, cx| mail.ask_remove(index, window, cx));
}

fn settings(mail: &WeakEntity<MailWindow>, address: &str, window: &mut Window, cx: &mut App) {
    over(mail, address, window, cx, |mail, index, window, cx| mail.open_account_settings(index, window, cx));
}

pub struct AccountManager {
    mail: WeakEntity<MailWindow>,
    owner: Option<Main>,
    picked: Option<String>,
    // Live statuses and changes.
    _mail: Option<Subscription>,
}

impl AccountManager {
    fn new(mail: WeakEntity<MailWindow>, owner: Option<Main>, picked: Option<String>, cx: &mut Context<Self>) -> Self {
        let watch = mail.upgrade().map(|mail| cx.observe(&mail, |_, _, cx| cx.notify()));
        Self { mail, owner, picked, _mail: watch }
    }

    // Changes run on the main window.
    fn change(
        &self,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut MailWindow, &mut Window, &mut Context<MailWindow>) + 'static,
    ) {
        let mail = self.mail.clone();
        dialog_window::answer(self.owner, window, cx, move |window, cx| {
            let _ = mail.update(cx, |mail, cx| f(mail, window, cx));
        });
    }

    fn status(&self, mail: &MailWindow, address: &str, cx: &App) -> (SharedString, Hsla, Option<SharedString>) {
        let theme = cx.theme();
        let index = mail.account_of(address);
        let on = index.is_some_and(|index| mail.on_rail(index));
        let opened = index.is_some_and(|index| mail.offers(index, View::Mail));
        match (index.and_then(|index| mail.status.get(index)), on) {
            (_, false) => (t!("account.status.off").into(), theme.muted_foreground, None),
            (Some(Status::Ready), _) => (t!("account.status.connected").into(), theme.success, None),
            (Some(Status::Connecting) | None, _) if !opened => {
                (t!("account.status.not_opened").into(), theme.muted_foreground, None)
            }
            (Some(Status::Connecting) | None, _) => {
                (t!("account.status.connecting").into(), theme.muted_foreground, None)
            }
            (Some(Status::SignIn(_)), _) => (t!("account.status.sign_in").into(), theme.warning, None),
            (Some(Status::Browser), _) => (t!("account.status.signing_in").into(), theme.warning, None),
            (Some(Status::Failed(reason)), _) => {
                (t!("account.status.failed").into(), theme.danger, Some(reason.clone().into()))
            }
        }
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let cell = |title: String| h_flex().w(px(CHECK)).flex_none().justify_center().child(title);
        h_flex()
            .h(px(32.))
            .px_3()
            .gap_2()
            .bg(cx.theme().muted)
            .text_color(cx.theme().muted_foreground)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().w(px(NAME)).flex_none().child(t!("account.manager.column.account")))
            .child(div().flex_1().min_w_0().child(t!("account.field.address")))
            .children(VIEWS.map(|(view, ..)| cell(view_title(view))))
            .child(div().w(px(STATUS)).flex_none().child(t!("account.manager.column.status")))
            .child(div().w(px(MORE)).flex_none())
    }

    fn rows(&self, picked: Option<&str>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(mail) = self.mail.upgrade() else { return Vec::new() };
        let shown = mail.read(cx);
        let theme = cx.theme();
        let (line, chosen, hover) = (theme.border, theme.primary.opacity(0.12), theme.foreground.opacity(0.04));
        let mut rows = Vec::new();
        for (at, config) in shown.configs.iter().enumerate() {
            let address = config.address.clone();
            let switches = account_dialog::switches(config);
            let checks = VIEWS.into_iter().map(|(view, ..)| {
                let title = view_title(view);
                let (this, address) = (cx.weak_entity(), address.clone());
                let reason = account_dialog::lacks(config, view);
                let (k, offered) = (at * VIEWS.len() + view as usize, reason.is_none());
                let check = Checkbox::new(("service", k))
                    .checked(switches[view as usize] && offered)
                    .disabled(!offered)
                    .on_click(move |on: &bool, window, cx| {
                        let (on, address) = (*on, address.clone());
                        let _ = this.update(cx, |this, cx| {
                            this.change(window, cx, move |mail, window, cx| {
                                mail.set_service(&address, view, on, window, cx)
                            })
                        });
                    });
                h_flex().id(("service-cell", k)).w(px(CHECK)).flex_none().justify_center().child(check).when_some(
                    reason,
                    |cell, reason| {
                        cell.tooltip(move |window, cx| Tooltip::new(format!("{title}: {reason}")).build(window, cx))
                    },
                )
            });
            let (text, color, why) = self.status(shown, &address, cx);
            let status = h_flex()
                .id(("status", at))
                .w(px(STATUS))
                .flex_none()
                .gap_2()
                .child(div().size(px(8.)).flex_none().rounded_full().bg(color))
                .child(div().truncate().child(text))
                .when_some(why, |cell, why| {
                    cell.tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
                });
            let (owner, manager, menu_address) = (self.mail.clone(), cx.weak_entity(), address.clone());
            let more = crate::ribbon::sized(("account-more", at))
                .ghost()
                .small()
                .icon(IconName::EllipsisVertical)
                .tooltip(sm_core::t!("common.more"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    actions(menu, |label, run| {
                        let (mail, manager, address) = (owner.clone(), manager.clone(), menu_address.clone());
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            // The row acted on becomes the chosen one.
                            let _ = manager.update(cx, |manager, cx| {
                                manager.picked = Some(address.clone());
                                cx.notify();
                            });
                            run(&mail, &address, window, cx)
                        })
                    })
                });
            let picked_here = picked == Some(address.as_str());
            let row = h_flex()
                .id(("account-row", at))
                .h(px(ROW))
                .px_3()
                .gap_2()
                .when(at > 0, |row| row.border_t_1().border_color(line))
                .map(|row| match picked_here {
                    true => row.bg(chosen),
                    false => row.hover(|style| style.bg(hover)),
                })
                .child(
                    h_flex()
                        .w(px(NAME))
                        .flex_none()
                        .gap_2()
                        .child(
                            div()
                                .size_4()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(account_dialog::logo(config)),
                        )
                        .child(div().truncate().font_medium().child(config.name.clone())),
                )
                .child(div().flex_1().min_w_0().truncate().child(address.clone()))
                .children(checks)
                .child(status)
                .child(h_flex().w(px(MORE)).flex_none().justify_center().child(more))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.picked = Some(address.clone());
                    if event.click_count() == 2 {
                        edit(&this.mail, &address, window, cx);
                    }
                    cx.notify();
                }));
            rows.push(row.into_any_element());
        }
        rows
    }
}

impl Render for AccountManager {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mail) = self.mail.upgrade() else { return div().into_any_element() };
        let (samples, addresses): (bool, Vec<String>) = {
            let shown = mail.read(cx);
            (shown.samples(), shown.configs.iter().map(|config| config.address.clone()).collect())
        };
        // The picked account, else the first.
        let picked =
            self.picked.clone().filter(|picked| addresses.contains(picked)).or_else(|| addresses.first().cloned());
        let at = picked.as_ref().and_then(|picked| addresses.iter().position(|address| address == picked));
        let theme = cx.theme();
        let (muted, line) = (theme.muted_foreground, theme.border);
        let body = match samples {
            true => div().p_3().text_color(muted).child(t!("account.manager.samples")).into_any_element(),
            false => v_flex()
                .id("account-rows")
                .min_h(px(4. * ROW))
                .max_h(px(8. * ROW))
                .overflow_y_scroll()
                .children(self.rows(picked.as_deref(), cx))
                .into_any_element(),
        };
        let table =
            v_flex().border_1().border_color(line).rounded(px(6.)).overflow_hidden().child(self.header(cx)).child(body);
        let button = |id: &'static str, icon: IconName, label: String| {
            crate::ribbon::sized(id).outline().icon(icon).label(label).disabled(at.is_none())
        };
        let (picked_edit, picked_settings, picked_remove) = (picked.clone(), picked.clone(), picked.clone());
        let (up, down) = (picked.clone(), picked.clone());
        let step = |id, icon, label: String, address: Option<String>, down: bool, allowed: bool| {
            crate::ribbon::sized(id).outline().icon(icon).tooltip(label).disabled(!allowed).on_click(cx.listener(
                move |this, _, window, cx| {
                    let Some(address) = address.clone() else { return };
                    this.change(window, cx, move |mail, window, cx| mail.move_account(&address, down, window, cx));
                },
            ))
        };
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                crate::ribbon::sized("add-account")
                    .primary()
                    .icon(IconName::Plus)
                    .label(t!("account.manager.add"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let _ = this.mail.update(cx, |mail, cx| mail.edit_account(None, window, cx));
                    })),
            )
            .child(button("edit-account", IconName::Pencil, t!("account.manager.edit")).on_click(cx.listener(
                move |this, _, window, cx| {
                    if let Some(address) = &picked_edit {
                        edit(&this.mail, address, window, cx);
                    }
                },
            )))
            .child(button("account-settings", IconName::UserCog, t!("rail.menu.account_settings")).on_click(
                cx.listener(move |this, _, window, cx| {
                    if let Some(address) = &picked_settings {
                        settings(&this.mail, address, window, cx);
                    }
                }),
            ))
            .child(button("remove-account", IconName::Trash, t!("account.manager.remove")).on_click(cx.listener(
                move |this, _, window, cx| {
                    if let Some(address) = &picked_remove {
                        remove(&this.mail, address, window, cx);
                    }
                },
            )))
            .child(div().w_px().h(px(20.)).mx_1().bg(line))
            .child(step(
                "move-up",
                IconName::ArrowUp,
                t!("account.manager.move_up"),
                up,
                false,
                at.is_some_and(|at| at > 0),
            ))
            .child(step(
                "move-down",
                IconName::ArrowDown,
                t!("account.manager.move_down"),
                down,
                true,
                at.is_some_and(|at| at + 1 < addresses.len()),
            ))
            .child(div().w_px().h(px(20.)).mx_1().bg(line))
            .child(
                crate::ribbon::sized("share-accounts")
                    .outline()
                    .label(t!("account.manager.share"))
                    .disabled(samples)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let _ = this.mail.update(cx, |mail, cx| mail.share_accounts(window, cx));
                    })),
            )
            .child(crate::ribbon::sized("receive-accounts").outline().label(t!("account.manager.receive")).on_click(
                cx.listener(|this, _, window, cx| {
                    let _ = this.mail.update(cx, |mail, cx| mail.receive_accounts(window, cx));
                }),
            ))
            .child(
                crate::ribbon::sized("accounts-close")
                    .ml_auto()
                    .outline()
                    .label(t!("account.manager.close"))
                    .min_w(px(80.))
                    .on_click(|_, window, cx| dialog_window::close(window, cx)),
            );
        v_flex()
            .w_full()
            .gap_3()
            .text_sm()
            .child(div().text_color(muted).child(t!("account.manager.about")))
            .child(table)
            .child(buttons)
            .into_any_element()
    }
}
