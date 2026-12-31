// The account's categories, a page of the settings: the server's list where it keeps one, else the app's.
use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use sm_core::categories::{self, COLORS, Category};
use sm_core::t;
use sm_engine::Command;

use crate::MailWindow;

pub const CATEGORIES: &str = "categories.toml";

// Of accounts whose server keeps no list, by address.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Kept(BTreeMap<String, Vec<Category>>);

impl MailWindow {
    // The server's list, or the app's where it keeps none; whether it is the server's.
    pub fn categories_of(&self, account: usize) -> (Vec<Category>, bool) {
        if let Some(Ok(Some(list))) = self.categories.get(&account) {
            return (list.clone(), true);
        }
        let address = self.accounts.get(account).map(|account| account.address.as_str()).unwrap_or_default();
        (self.own_categories.0.get(address).cloned().unwrap_or_else(categories::defaults), false)
    }

    // A category's colour in the open account; one not in its list has a steady one.
    pub fn category_color(&self, name: &str) -> u32 {
        let list = self.categories_of(self.selected.0).0;
        let known = list.iter().find(|known| categories::same(&known.name, name));
        known.map_or_else(|| sm_core::category_color(name), Category::rgb)
    }

    pub fn forget_categories(&mut self, address: &str) {
        if self.own_categories.0.remove(address).is_some()
            && let Err(problem) = sm_engine::save_state(&self.profile, CATEGORIES, &self.own_categories)
        {
            eprintln!("the removed account's categories could not be deleted: {problem}");
        }
    }

    fn keep_categories(&mut self, account: usize, list: Vec<Category>) -> Result<(), String> {
        self.own_categories.0.insert(self.accounts[account].address.clone(), list);
        sm_engine::save_state(&self.profile, CATEGORIES, &self.own_categories)
    }
}

pub fn dot(category: &Category) -> Div {
    div().size(px(14.)).flex_none().rounded(px(4.)).bg(rgb(category.rgb()))
}

struct Editing {
    // The name stays: mail carries it.
    known: Option<String>,
    name: Entity<InputState>,
    color: usize,
}

pub struct CategoriesPage {
    mail: WeakEntity<MailWindow>,
    address: String,
    editing: Option<Editing>,
    saving: bool,
    problem: Option<SharedString>,
    // Last answer number handled.
    seen: u64,
    _mail: Subscription,
}

impl CategoriesPage {
    pub fn new(mail: &Entity<MailWindow>, address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let seen = mail.update(cx, |mail, _| {
            let Some(account) = mail.account_of(&address) else { return 0 };
            mail.engine.send(account, Command::Categories);
            mail.category_saves.get(&account).map_or(0, |(number, _)| *number)
        });
        Self {
            mail: mail.downgrade(),
            address,
            editing: None,
            saving: false,
            problem: None,
            seen,
            _mail: cx.observe_in(mail, window, |this, mail, _, cx| this.heard(&mail, cx)),
        }
    }

    fn heard(&mut self, mail: &Entity<MailWindow>, cx: &mut Context<Self>) {
        let mail = mail.read(cx);
        let answer = mail.account_of(&self.address).and_then(|account| mail.category_saves.get(&account));
        if let Some((number, answer)) = answer.filter(|(number, _)| *number != self.seen) {
            (self.seen, self.saving) = (*number, false);
            match answer {
                Ok(()) => self.editing = None,
                Err(reason) => self.problem = Some(t!("categories.save_failed", reason = reason).into()),
            }
        }
        cx.notify();
    }

    fn edit(&mut self, known: Option<Category>, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("categories.name")));
        if known.is_none() {
            name.update(cx, |name, cx| name.focus(window, cx));
        }
        let color = known.as_ref().and_then(|known| known.color).unwrap_or(7);
        self.editing = Some(Editing { known: known.map(|known| known.name), name, color });
        self.problem = None;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((editing, mail)) = self.editing.as_ref().zip(self.mail.upgrade()) else { return };
        let typed = editing.name.read(cx).value().trim().to_string();
        let category = Category { name: editing.known.clone().unwrap_or(typed), color: Some(editing.color) };
        let new = editing.known.is_none();
        let Some(account) = mail.read(cx).account_of(&self.address) else { return };
        let (list, server) = mail.read(cx).categories_of(account);
        let name = &category.name;
        self.problem = match () {
            _ if name.is_empty() => Some(t!("categories.no_name").into()),
            _ if new && list.iter().any(|known| categories::same(&known.name, name)) => {
                Some(t!("categories.same_name", name = name).into())
            }
            // Kept on the mail as a keyword, which takes no spaces.
            _ if new && !server && sm_core::keyword(name).is_none() => {
                Some(t!("mail.categories.bad_name", name = name).into())
            }
            _ => None,
        };
        if self.problem.is_none() {
            self.change(account, server, Command::SaveCategory(category.clone()), cx, |list| {
                categories::put(list, category)
            });
        }
        cx.notify();
    }

    // At the server, or in the app's own list.
    fn change(
        &mut self,
        account: usize,
        server: bool,
        command: Command,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Vec<Category>),
    ) {
        let kept = self.mail.update(cx, |mail, cx| {
            cx.notify();
            if server {
                mail.engine.send(account, command);
                return Ok(());
            }
            let mut list = mail.categories_of(account).0;
            edit(&mut list);
            mail.keep_categories(account, list)
        });
        match kept {
            Ok(Err(problem)) => self.problem = Some(problem.into()),
            _ if server => self.saving = true,
            _ => self.editing = None,
        }
        cx.notify();
    }

    fn remove(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        dialog_window::question(
            t!("signatures.remove.title", name = name),
            t!("categories.remove.text"),
            t!("signatures.remove"),
            true,
            window,
            cx,
            move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    let Some(mail) = this.mail.upgrade() else { return };
                    let Some(account) = mail.read(cx).account_of(&this.address) else { return };
                    let server = mail.read(cx).categories_of(account).1;
                    this.problem = None;
                    this.change(account, server, Command::DeleteCategory(name.clone()), cx, |list| {
                        list.retain(|known| known.name != name)
                    });
                });
            },
        );
    }

    fn editor(&self, editing: &Editing, cx: &Context<Self>) -> Div {
        let ring = cx.theme().foreground;
        let swatches = COLORS.iter().enumerate().map(|(at, color)| {
            div()
                .id(("category-color", at))
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .border_2()
                .border_color(if at == editing.color { ring } else { transparent_black() })
                .cursor_pointer()
                .child(div().size(px(20.)).rounded(px(4.)).bg(rgb(*color)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editing) = &mut this.editing {
                        editing.color = at;
                    }
                    cx.notify();
                }))
        });
        v_flex()
            .gap_2()
            .child(match &editing.known {
                Some(name) => div().font_medium().child(name.clone()),
                None => div().child(Input::new(&editing.name)),
            })
            .child(h_flex().flex_wrap().gap_1().children(swatches))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        crate::ribbon::sized("category-save")
                            .primary()
                            .label(t!("auto_reply.save"))
                            .min_w(px(80.))
                            .disabled(self.saving)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(crate::ribbon::sized("category-cancel").outline().label(t!("auto_reply.cancel")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.editing = None;
                            cx.notify();
                        }),
                    )),
            )
    }
}

impl Render for CategoriesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mail) = self.mail.upgrade() else { return v_flex() };
        let mail = mail.read(cx);
        let (muted, border, danger) = (cx.theme().muted_foreground, cx.theme().border, cx.theme().danger);
        let Some(account) = mail.account_of(&self.address) else { return v_flex() };
        let say = |text: String| div().text_color(muted).whitespace_normal().child(text);
        if sm_core::labels(&mail.accounts[account].folders) {
            return v_flex().child(say(t!("categories.note.labels")));
        }
        if let Some(Err(reason)) = mail.categories.get(&account) {
            return v_flex().child(say(t!("categories.read_failed", reason = reason)));
        }
        let (list, server) = mail.categories_of(account);
        let rows = list.into_iter().enumerate().map(|(at, category)| {
            let (name, changed) = (category.name.clone(), category.clone());
            h_flex()
                .min_h(px(40.))
                .px_3()
                .gap_3()
                .when(at > 0, |row| row.border_t_1().border_color(border))
                .child(dot(&category))
                .child(div().flex_1().min_w_0().truncate().child(category.name.clone()))
                .child(
                    crate::ribbon::sized(("category-edit", at))
                        .ghost()
                        .icon(IconName::Pencil)
                        .tooltip(t!("categories.edit"))
                        .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(changed.clone()), window, cx))),
                )
                .child(
                    crate::ribbon::sized(("category-remove", at))
                        .ghost()
                        .icon(IconName::Trash)
                        .tooltip(t!("signatures.remove"))
                        .on_click(cx.listener(move |this, _, window, cx| this.remove(name.clone(), window, cx))),
                )
        });
        let rows: Vec<Div> = rows.collect();
        v_flex()
            .gap_4()
            .child(say(if server { t!("categories.note.server") } else { t!("categories.note.app") }))
            .child(
                h_flex().child(
                    crate::ribbon::sized("category-add")
                        .outline()
                        .icon(IconName::Plus)
                        .label(t!("categories.add"))
                        .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx))),
                ),
            )
            .children(self.editing.as_ref().map(|editing| self.editor(editing, cx)))
            .children(self.problem.clone().map(|text| div().text_color(danger).whitespace_normal().child(text)))
            .when(!rows.is_empty(), |page| {
                page.child(v_flex().border_1().border_color(border).rounded(px(6.)).overflow_hidden().children(rows))
            })
    }
}
