use gpui_kit::assets::IconName;
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use sm_core::Contact;

use crate::{MailWindow, Status, loading, placeholder};

impl MailWindow {
    pub fn people_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (active, accent, muted, radius) =
            (theme.sidebar_accent, theme.primary, theme.muted_foreground, theme.radius);
        let hover = theme.list_hover;
        let content = self.contacts.get(&self.selected.0).map(|contacts| {
            let books = sm_core::books(contacts);
            let all = (None, sm_core::t!("contacts.all"), contacts.len());
            let rows = std::iter::once(all)
                .chain(books.into_iter().map(|(name, count)| (Some(name.clone()), name, count)))
                .enumerate()
                .map(|(at, (book, name, count))| {
                    let chosen = self.book == book;
                    h_flex()
                        .id(("address-book", at))
                        .h(px(30.))
                        .px_2()
                        .gap_1p5()
                        .rounded(radius)
                        .cursor_pointer()
                        .map(|row| if chosen { row.bg(active).font_semibold() } else { row.hover(|row| row.bg(hover)) })
                        .when(at > 0, |row| row.pl_6())
                        .child(Icon::new(IconName::BookUser).small().text_color(accent))
                        .child(div().flex_1().truncate().child(name))
                        .child(div().text_xs().text_color(muted).child(count.to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.book = book.clone();
                            cx.notify();
                        }))
                });
            v_flex().flex_1().p_2().gap_0p5().children(rows).into_any_element()
        });
        self.account_pane(content, IconName::Users, cx)
    }

    pub fn contact_list(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let account = self.selected.0;
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let header = h_flex().h(px(52.)).flex_none().px_3().border_b_1().border_color(border).child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_base()
                .font_semibold()
                .child(self.book.clone().unwrap_or_else(|| sm_core::t!("contacts.all"))),
        );
        let header = header.child(self.search_button(crate::Look::ICON, cx));
        let pane = v_flex().size_full().child(header).children(self.search_row(cx));
        let Some(contacts) = self.contacts.get(&account) else {
            let text = if matches!(self.status[account], Status::Failed(_) | Status::SignIn(_) | Status::Browser) {
                String::new()
            } else {
                sm_core::t!("contacts.loading")
            };
            return pane.child(loading("contacts-loading", IconName::Users, text, muted));
        };
        if contacts.is_empty() {
            return pane.child(placeholder(IconName::Users, sm_core::t!("contacts.none"), muted));
        }
        let mut lines = Vec::new();
        let mut last_letter = None;
        let in_book = |contact: &&Contact| self.book.as_ref().is_none_or(|book| contact.book == *book);
        let mut shown: Vec<(usize, String)> = contacts
            .iter()
            .enumerate()
            .filter(|(_, contact)| in_book(contact))
            .filter(|(_, contact)| {
                let (emails, phones) = (contact.emails.join(" "), contact.phones.join(" "));
                crate::matches(&self.query[2], &[&contact.name, &contact.organization, &emails, &phones])
            })
            .map(|(index, contact)| (index, self.contact_name(contact)))
            .collect();
        if self.settings.last_name_first {
            shown.sort_by_key(|(_, name)| name.to_lowercase());
        }
        let favourites: Vec<usize> = shown
            .iter()
            .filter(|(index, _)| self.settings.favourite_contacts.contains(&contacts[*index].id))
            .map(|(index, _)| *index)
            .collect();
        if !favourites.is_empty() {
            lines.push(Line::Letter(sm_core::t!("contacts.favourites")));
            lines.extend(favourites.into_iter().map(|index| Line::Contact(index, true)));
        }
        for (index, name) in shown {
            let letter = name.chars().next().map(|letter| letter.to_uppercase().to_string());
            if letter != last_letter {
                lines.push(Line::Letter(letter.clone().unwrap_or_default()));
                last_letter = letter;
            }
            lines.push(Line::Contact(index, false));
        }
        // The directory's people not already among the contacts, under their own heading.
        let query = self.query[2].trim();
        if query.chars().count() >= 3 && self.directory.query == query {
            let known = |email: &String| {
                contacts.iter().any(|contact| contact.emails.iter().any(|own| own.eq_ignore_ascii_case(email)))
            };
            let people: Vec<Contact> =
                self.directory_people().into_iter().filter(|person| !person.emails.iter().any(known)).collect();
            if !people.is_empty() {
                lines.push(Line::Letter(sm_core::t!("contacts.directory")));
                lines.extend(people.into_iter().map(|person| Line::Person(Box::new(person))));
            }
        }
        if lines.is_empty() {
            return pane.child(placeholder(IconName::Users, sm_core::t!("contacts.none_match"), muted));
        }
        let rem = window.rem_size();
        let density = self.settings.density;
        let sizes = lines.iter().map(|line| size(px(0.), line.height(density).to_pixels(rem))).collect();
        let list = v_virtual_list(cx.entity(), "contacts", Rc::new(sizes), move |this, range, _, cx| {
            range.map(|index| this.contact_line(&lines[index], cx)).collect::<Vec<_>>()
        })
        .track_scroll(&self.contact_scroll);
        pane.child(
            v_flex()
                .flex_1()
                .min_h_0()
                .relative()
                .overflow_hidden()
                .child(list)
                .child(Scrollbar::vertical(&self.contact_scroll)),
        )
    }

    fn contact_line(&self, line: &Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, active, hover, border) =
            (theme.muted_foreground, theme.list_active, theme.list_hover, theme.border);
        let found = match line {
            Line::Letter(letter) => {
                return div()
                    .w_full()
                    .h(line.height(self.settings.density))
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .text_xs()
                    .font_semibold()
                    .text_color(muted)
                    .child(letter.clone())
                    .into_any_element();
            }
            Line::Contact(index, _) => self.contacts.get(&self.selected.0).and_then(|contacts| contacts.get(*index)),
            Line::Person(person) => {
                let (account, start) = (self.selected.0, person.clone());
                return h_flex()
                    .id(SharedString::from(format!("person-{}", person.emails.first().cloned().unwrap_or_default())))
                    .w_full()
                    .h(line.height(self.settings.density))
                    .px_3()
                    .gap_3()
                    .border_b_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|style| style.bg(hover))
                    .child(Avatar::new().name(person.name.clone()).small())
                    .child(
                        v_flex().min_w_0().child(div().text_sm().truncate().child(person.name.clone())).child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(muted)
                                .child(person.emails.first().cloned().unwrap_or_default()),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_contact(account, None, (*start).clone(), window, cx)
                    }))
                    .into_any_element();
            }
        };
        let Some(contact) = found else { return div().into_any_element() };
        let selected = self.contact.as_deref() == Some(contact.id.as_str());
        let id = contact.id.clone();
        let detail = match contact.members.len() {
            0 => contact.emails.first().or(contact.phones.first()).cloned().unwrap_or_default(),
            count => sm_core::t!("contacts.group.people", count = count),
        };
        let favourite = matches!(line, Line::Contact(_, true));
        h_flex()
            .id(SharedString::from(format!("contact-{}-{favourite}", contact.id)))
            .w_full()
            .h(line.height(self.settings.density))
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(border)
            .cursor_pointer()
            .map(|row| if selected { row.bg(active) } else { row.hover(|style| style.bg(hover)) })
            .child(self.contact_avatar(contact).small())
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(self.contact_name(contact)))
                    .child(div().text_xs().truncate().text_color(muted).child(detail)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.contact = Some(id.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    pub fn contact_name(&self, contact: &Contact) -> String {
        // Groups and companies keep their names.
        let person = contact.members.is_empty() && contact.name != contact.organization;
        match self.settings.last_name_first && person {
            true => sm_core::names::last_first(&contact.name),
            false => contact.name.clone(),
        }
    }

    pub fn shown_contact(&self) -> Option<&Contact> {
        let contacts = self.contacts.get(&self.selected.0)?;
        contacts.iter().find(|contact| self.contact.as_deref() == Some(contact.id.as_str()))
    }

    pub fn toggle_favourite(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.change_settings(window, cx, |settings| {
            match settings.favourite_contacts.iter().position(|kept| *kept == id) {
                Some(at) => drop(settings.favourite_contacts.remove(at)),
                None => settings.favourite_contacts.push(id),
            }
        })
    }

    // The contact as a .vcf file on a new message.
    pub fn share_contact(&mut self, contact: &Contact, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.engine.files() else { return };
        let name = sm_engine::safe_name(&contact.name);
        let file = dir.join("shared").join(format!("{}.vcf", if name.is_empty() { "contact".into() } else { name }));
        let written = std::fs::create_dir_all(file.parent().unwrap_or(dir))
            .and_then(|_| std::fs::write(&file, sm_engine::contacts_text(std::slice::from_ref(contact))));
        if let Err(error) = written {
            use gpui_kit::component::{WindowExt, notification::Notification};
            return window.push_notification(Notification::error(error.to_string()), cx);
        }
        let draft = sm_core::respond::Draft { subject: contact.name.clone(), files: vec![file], ..Default::default() };
        self.compose(Some(draft), window, cx)
    }

    pub fn contact_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let found = self
            .contacts
            .get(&self.selected.0)
            .and_then(|contacts| contacts.iter().find(|contact| self.contact.as_deref() == Some(contact.id.as_str())));
        let Some(contact) = found else {
            return v_flex().size_full().child(placeholder(IconName::User, sm_core::t!("contacts.select"), muted));
        };
        let account = self.selected.0;
        let (edited, deleted, members) = (contact.clone(), contact.clone(), contact.members.clone());
        let group = !contact.members.is_empty();
        let actions = h_flex()
            .gap_1()
            .when(group, |actions| {
                actions.child(
                    crate::ribbon::sized("write-group")
                        .ghost()
                        .small()
                        .icon(IconName::Mail)
                        .label(sm_core::t!("contacts.write_to_all"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let draft = sm_core::respond::Draft { to: members.clone(), ..Default::default() };
                            this.compose(Some(draft), window, cx)
                        })),
                )
            })
            .when(!group || self.writes_groups(account), |actions| {
                actions.child(
                    crate::ribbon::sized("edit-contact")
                        .ghost()
                        .small()
                        .icon(IconName::Pencil)
                        .tooltip(sm_core::t!("contacts.edit"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_contact(account, Some(edited.clone()), edited.clone(), window, cx)
                        })),
                )
            })
            .child(
                crate::ribbon::sized("delete-contact")
                    .ghost()
                    .small()
                    .icon(IconName::Trash)
                    .tooltip(sm_core::t!("contacts.delete"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_delete_contact(account, deleted.clone(), window, cx)
                    })),
            );
        let section = |title: String, icon: IconName, values: &[String]| {
            v_flex().gap_1().child(div().text_xs().font_semibold().text_color(muted).child(title)).children(
                values.iter().map(|value| {
                    h_flex().gap_2().text_sm().child(Icon::new(icon).small().text_color(muted)).child(value.clone())
                }),
            )
        };
        v_flex()
            .size_full()
            .p_6()
            .gap_5()
            .child(
                h_flex()
                    .gap_4()
                    .child(self.contact_avatar(contact).large())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_2xl().font_semibold().child(contact.name.clone()))
                            .when(!contact.organization.is_empty(), |name| {
                                name.child(div().text_sm().text_color(muted).child(contact.organization.clone()))
                            }),
                    )
                    .child(actions),
            )
            .child(div().h_px().flex_none().bg(cx.theme().border))
            .when(!contact.emails.is_empty(), |card| {
                card.child(section(sm_core::t!("contacts.card.email"), IconName::Mail, &contact.emails))
            })
            .when(!contact.phones.is_empty(), |card| {
                card.child(section(sm_core::t!("contacts.card.phone"), IconName::Phone, &contact.phones))
            })
            .children(sm_core::birthdays::parse(&contact.birthday).and_then(|(year, month, day)| {
                let date = chrono::NaiveDate::from_ymd_opt(year.unwrap_or(2000), month, day)?;
                let pattern = if year.is_some() {
                    sm_core::t!("calendar.date.short_year")
                } else {
                    sm_core::t!("calendar.date.short")
                };
                let shown = sm_core::dates::day(date, &pattern);
                Some(section(sm_core::t!("contacts.card.birthday"), IconName::Calendar, &[shown]))
            }))
            .when(group, |card| {
                let people: Vec<String> = contact.members.iter().map(sm_core::respond::shown).collect();
                card.child(section(sm_core::t!("contacts.card.people"), IconName::User, &people))
            })
    }
}

enum Line {
    Letter(String),
    // Its index; true when listed among the favourites.
    Contact(usize, bool),
    // Found in the directory; a click keeps them as a contact.
    Person(Box<Contact>),
}

impl Line {
    // Fixed row height so only visible rows are built.
    fn height(&self, density: sm_engine::Density) -> Rems {
        match (self, density) {
            (Line::Letter(_), _) => rems(2.25),
            (_, sm_engine::Density::Compact) => rems(2.75),
            (_, sm_engine::Density::Normal) => rems(3.375),
            (_, sm_engine::Density::Roomy) => rems(4.),
        }
    }
}

pub fn photo(bytes: &[u8]) -> Option<Arc<Image>> {
    let format = match sm_core::preview::picture_kind(bytes)? {
        "png" => ImageFormat::Png,
        "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        _ => ImageFormat::Bmp,
    };
    Some(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

// Each picture once, under its card's id and each of its addresses.
pub fn photos<'a>(contacts: impl Iterator<Item = &'a Contact>) -> HashMap<String, Arc<Image>> {
    let mut photos = HashMap::new();
    for contact in contacts {
        let Some(image) = photo(&contact.photo) else { continue };
        photos.insert(contact.id.clone(), image.clone());
        for email in &contact.emails {
            photos.entry(email.to_lowercase()).or_insert_with(|| image.clone());
        }
    }
    photos
}

impl MailWindow {
    fn contact_avatar(&self, contact: &Contact) -> Avatar {
        match contact.members.is_empty() {
            true => self.avatar(&contact.id, &contact.name),
            false => Avatar::new().placeholder(IconName::Users),
        }
    }

    // The contact's picture under `key` (a card id or an address), else initials.
    pub fn avatar(&self, key: &str, name: &str) -> Avatar {
        let avatar = Avatar::new().name(name.to_string());
        match self.photos.get(&key.to_lowercase()).or_else(|| self.photos.get(key)) {
            Some(image) => avatar.src(image.clone()),
            None => avatar,
        }
    }
}
