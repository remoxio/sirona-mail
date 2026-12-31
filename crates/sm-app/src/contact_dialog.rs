use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::Contact;
use sm_engine::Command;

use crate::MailWindow;

const LABEL: f32 = 100.;

impl MailWindow {
    pub fn contacts_file(&mut self, export: bool, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.selected.0;
        if export {
            let directory = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
            let picked =
                cx.prompt_for_new_path(&directory, Some(&format!("{}.vcf", sm_core::t!("contacts.export.file"))));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(file))) = picked.await else { return };
                let _ = this.update(cx, |this, _| this.engine.send(account, Command::ExportContacts(file)));
            })
            .detach();
            return;
        }
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(sm_core::t!("contacts.import.button").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut files))) = picked.await else { return };
            let Some(file) = files.pop() else { return };
            let _ = this.update(cx, |this, _| this.engine.send(account, Command::ImportContacts(file)));
        })
        .detach();
    }

    // `before` as read edits it; otherwise a new contact starts from `start`.
    pub fn edit_contact(
        &mut self,
        account: usize,
        before: Option<Contact>,
        start: Contact,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let group = !start.members.is_empty();
        self.show_contact(account, before, start, group, parent, cx);
    }

    pub fn new_group(&mut self, account: usize, book: String, parent: &mut Window, cx: &mut Context<Self>) {
        self.show_contact(account, None, Contact { book, ..Contact::default() }, true, parent, cx);
    }

    // CardDAV writes groups; the other services keep them read only. The samples keep them too.
    pub fn writes_groups(&self, account: usize) -> bool {
        let address = self.address(account);
        self.configs.is_empty()
            || self.configs.iter().any(|config| config.address == address && config.carddav.is_some())
    }

    fn show_contact(
        &mut self,
        account: usize,
        before: Option<Contact>,
        start: Contact,
        group: bool,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match (before.is_some(), group) {
            (true, true) => sm_core::t!("contacts.group.edit.title"),
            (false, true) => sm_core::t!("contacts.group.new.title"),
            (true, false) => sm_core::t!("contacts.edit.title"),
            (false, false) => sm_core::t!("contacts.new.title"),
        };
        let (mail, address) = (cx.weak_entity(), self.address(account));
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| ContactDialog::new(mail, address, before, start, group, window, cx))
        };
        let save = |view: &Entity<ContactDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title, size(px(460.), px(480.)), parent, cx, build, save);
    }

    pub fn ask_delete_contact(
        &mut self,
        account: usize,
        contact: Contact,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mail, address) = (cx.weak_entity(), self.address(account));
        let title = sm_core::t!("contacts.delete.title", name = contact.name);
        let text = sm_core::t!("contacts.delete.text");
        dialog_window::question(title, text, sm_core::t!("contacts.delete.button"), true, parent, cx, move |_, cx| {
            let contact = contact.clone();
            let _ = mail.update(cx, |mail, _| mail.send_to(&address, Command::DeleteContact(contact)));
        });
    }
}

pub struct ContactDialog {
    mail: WeakEntity<MailWindow>,
    address: String,
    before: Option<Contact>,
    name: Entity<InputState>,
    organization: Entity<InputState>,
    emails: Entity<TextareaState>,
    phones: Entity<TextareaState>,
    // A group's people, one a line; none for a person.
    members: Option<Entity<TextareaState>>,
    photo: Vec<u8>,
    problem: Option<SharedString>,
}

// One per line, blanks dropped.
fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect()
}

impl ContactDialog {
    fn new(
        mail: WeakEntity<MailWindow>,
        address: String,
        before: Option<Contact>,
        start: Contact,
        group: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = before.clone().unwrap_or(start);
        let members: Vec<String> = shown.members.iter().map(sm_core::respond::shown).collect();
        let input = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let area = |values: &[String], window: &mut Window, cx: &mut Context<Self>| {
            let value = values.join("\n");
            cx.new(|cx| TextareaState::new(window, cx).default_value(value))
        };
        let name = input(&shown.name, window, cx);
        name.update(cx, |name, cx| name.focus(window, cx));
        Self {
            mail,
            address,
            before,
            organization: input(&shown.organization, window, cx),
            emails: area(&shown.emails, window, cx),
            phones: area(&shown.phones, window, cx),
            members: group.then(|| area(&members, window, cx)),
            photo: shown.photo,
            name,
            problem: None,
        }
    }

    fn save_group(&mut self, members: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        let mut people = Vec::new();
        for line in lines(&members.read(cx).value()) {
            match sm_core::parse_addresses(&line) {
                Ok(found) if !found.is_empty() => people.extend(found),
                _ => self.problem = Some(sm_core::t!("contacts.bad_address", address = line).into()),
            }
        }
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.problem = Some(sm_core::t!("contacts.missing_name").into());
        } else if people.is_empty() && self.problem.is_none() {
            self.problem = Some(sm_core::t!("contacts.group.empty").into());
        }
        if self.problem.is_some() {
            return cx.notify();
        }
        let group = Contact { name, members: people, ..self.before.clone().unwrap_or_default() };
        self.send(group, window, cx);
    }

    fn send(&mut self, contact: Contact, window: &mut Window, cx: &mut Context<Self>) {
        if self.before.as_ref() != Some(&contact) {
            let command = Command::SaveContact(self.before.clone(), contact);
            if self.mail.update(cx, |mail, _| mail.send_to(&self.address, command)).is_err() {
                self.problem = Some(sm_core::t!("contacts.window_closed").into());
                return cx.notify();
            }
        }
        dialog_window::close(window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        if let Some(members) = self.members.clone() {
            return self.save_group(&members, window, cx);
        }
        let emails = lines(&self.emails.read(cx).value());
        let contact = Contact {
            name: self.name.read(cx).value().trim().to_string(),
            organization: self.organization.read(cx).value().trim().to_string(),
            phones: lines(&self.phones.read(cx).value()),
            photo: self.photo.clone(),
            ..self.before.clone().unwrap_or_default()
        };
        let contact = Contact {
            name: if contact.name.is_empty() { emails.first().cloned().unwrap_or_default() } else { contact.name },
            emails,
            ..contact
        };
        self.problem = match () {
            _ if contact.name.is_empty() && contact.phones.is_empty() => {
                Some(sm_core::t!("contacts.missing_name").into())
            }
            _ => contact
                .emails
                .iter()
                .find(|email| !email.contains('@'))
                .map(|email| sm_core::t!("contacts.bad_address", address = email).into()),
        };
        if self.problem.is_some() {
            return cx.notify();
        }
        self.send(contact, window, cx);
    }

    fn pick_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(sm_core::t!("contacts.photo.choose").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut files))) = picked.await else { return };
            let Some(file) = files.pop() else { return };
            let photo = cx
                .background_executor()
                .spawn(async move { std::fs::read(&file).ok().and_then(|bytes| sm_engine::contact_photo(&bytes)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match photo {
                    Some(photo) => (this.photo, this.problem) = (photo, None),
                    None => this.problem = Some(sm_core::t!("contacts.photo.not_picture").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn row(label: impl Into<SharedString>, content: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(LABEL)).flex_none().child(label.into()))
        .child(div().flex_1().min_w_0().child(content))
}

fn area_row(label: String, hint: String, area: &Entity<TextareaState>, muted: Hsla) -> Div {
    h_flex()
        .items_start()
        .gap_3()
        .child(
            v_flex().w(px(LABEL)).flex_none().pt_1().child(label).child(div().text_xs().text_color(muted).child(hint)),
        )
        .child(div().flex_1().min_w_0().h(px(72.)).child(Textarea::new(area).h_full()))
}

impl Render for ContactDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let person = self.members.is_none();
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .when(person, |dialog| {
                dialog.child(row(
                    sm_core::t!("contacts.field.photo"),
                    h_flex()
                        .gap_2()
                        .child(match crate::people_view::photo(&self.photo) {
                            Some(image) => Avatar::new().src(image),
                            None => Avatar::new().name(self.name.read(cx).value().to_string()),
                        })
                        .child(
                            crate::ribbon::sized("contact-photo")
                                .outline()
                                .small()
                                .label(sm_core::t!("contacts.photo.choose"))
                                .on_click(cx.listener(|this, _, window, cx| this.pick_photo(window, cx))),
                        )
                        .when(!self.photo.is_empty(), |row| {
                            row.child(
                                crate::ribbon::sized("contact-photo-remove")
                                    .ghost()
                                    .small()
                                    .label(sm_core::t!("contacts.photo.remove"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.photo.clear();
                                        cx.notify();
                                    })),
                            )
                        }),
                ))
            })
            .child(row(sm_core::t!("contacts.field.name"), Input::new(&self.name)))
            .children(self.members.as_ref().map(|members| {
                area_row(
                    sm_core::t!("contacts.group.members"),
                    sm_core::t!("contacts.group.members_hint"),
                    members,
                    muted,
                )
            }))
            .when(person, |dialog| {
                dialog
                    .child(row(sm_core::t!("contacts.field.organization"), Input::new(&self.organization)))
                    .child(area_row(
                        sm_core::t!("contacts.field.email"),
                        sm_core::t!("contacts.field.one_per_line"),
                        &self.emails,
                        muted,
                    ))
                    .child(area_row(
                        sm_core::t!("contacts.field.phone"),
                        sm_core::t!("contacts.field.one_per_line"),
                        &self.phones,
                        muted,
                    ))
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
                        crate::ribbon::sized("contact-save")
                            .primary()
                            .label(sm_core::t!("contacts.save"))
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("contact-cancel")
                            .outline()
                            .label(sm_core::t!("contacts.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn takes_one_value_per_line() {
        assert_eq!(super::lines(" a@x \n\n b@y\n"), ["a@x", "b@y"]);
    }
}
