// The composer's own ribbon, classic or simplified as the main window's: Send and Discard beside its tabs.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::*;
use sm_core::l10n::tr;
use sm_core::t;
use sm_engine::CommandBar;

use super::{Composer, FIELDS, Size};
use crate::ribbon::{LOOKS, Look, card, group};

// Learns a width while drawing; the next frame draws with it.
fn measured(
    composer: WeakEntity<Composer>,
    keep: impl Fn(&mut Composer, Pixels) -> bool + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            if composer.update(cx, |composer, _| keep(composer, bounds.size.width)).unwrap_or(false) {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

pub const TABS: [&str; 4] =
    ["composer.tab.message", "composer.tab.insert", "composer.tab.format", "composer.tab.options"];

impl Composer {
    pub(crate) fn attach_button(&self, look: Look) -> Button {
        look.button(crate::ribbon::sized("attach"), IconName::Paperclip, t!("composer.attach"))
            .disabled(self.sending)
            .on_click(self.act(|this, window, cx| this.pick_files(window, cx)))
    }

    pub(crate) fn receipt_button(&self, look: Look) -> Button {
        look.button(crate::ribbon::sized("receipt"), IconName::MailCheck, t!("composer.receipt"))
            .selected(self.receipt)
            .tooltip(t!("composer.receipt.tooltip"))
            .on_click(self.act(|this, _, cx| {
                this.receipt = !this.receipt;
                cx.notify();
            }))
    }

    // Font and size over the marks, as Office's small buttons.
    fn text_group(&self, look: Look) -> Vec<AnyElement> {
        // Two rows as tall as one large button.
        let size: Size = match look {
            Look::Large => |button| button.ghost().xsmall(),
            _ => |button| button.ghost().small(),
        };
        let (fonts, marks) = (self.font_buttons(size), self.mark_buttons(size));
        match look {
            Look::Large => vec![
                v_flex()
                    .h(px(58.))
                    .justify_center()
                    .gap_1()
                    .child(h_flex().gap_0p5().children(fonts))
                    .child(h_flex().gap_0p5().children(marks))
                    .into_any_element(),
            ],
            _ => fonts.into_iter().chain(marks.into_iter().map(IntoElement::into_any_element)).collect(),
        }
    }

    fn paragraph_group(&self) -> Vec<AnyElement> {
        let size: Size = |button| button.ghost().small();
        self.list_buttons(size).into_iter().map(IntoElement::into_any_element).collect()
    }

    fn include_group(&self, look: Look, templates: bool) -> Vec<AnyElement> {
        let link =
            self.link_button(look.button(crate::ribbon::sized("link"), IconName::Link, t!("composer.format.link")));
        let picture = self.picture_button(look.button(
            crate::ribbon::sized("picture"),
            IconName::ImagePlus,
            t!("composer.format.picture"),
        ));
        let mut items =
            vec![self.attach_button(look).into_any_element(), link.into_any_element(), picture.into_any_element()];
        if templates {
            items.push(self.templates_button(look).into_any_element());
            items.push(self.signature_button(look).into_any_element());
        }
        items
    }

    // The toolbar: labels while they fit, then icons alone.
    pub(super) fn plain_bar(&self, send: Button, discard: Button) -> Div {
        const KEY: (usize, usize) = (TABS.len(), 0);
        let labels = self.ribbon_room.zip(self.ribbon_widths.get(&KEY)).is_none_or(|(room, width)| *width <= room);
        let look = Look::Bar { icons: true, labels };
        let width = measured(self.this.clone(), move |this, width| {
            labels && this.ribbon_widths.insert(KEY, width) != Some(width)
        });
        let room = measured(self.this.clone(), |this, width| this.ribbon_room.replace(width) != Some(width));
        let row = h_flex()
            .relative()
            .flex_none()
            .px_2()
            .gap_1()
            .child(width)
            .child(send)
            .child(self.later_button(look))
            .child(self.templates_button(look))
            .child(self.signature_button(look))
            .children(self.ai_button(look))
            .child(self.attach_button(look))
            .child(self.receipt_button(look))
            .child(discard);
        h_flex().relative().overflow_hidden().min_h(px(44.)).py(px(3.)).flex_shrink_0().child(room).child(row)
    }

    // Narrowed as the pane is, as the main ribbon: large buttons, small ones, icons alone.
    pub(super) fn ribbon_bar(&self, bar: CommandBar, send: Button, discard: Button, cx: &mut Context<Self>) -> Div {
        let open = self.ribbon_tab.min(TABS.len() - 1);
        let first = if bar == CommandBar::Ribbon { 0 } else { 1 };
        let fits = |level: usize| {
            let width = self.ribbon_widths.get(&(open, level));
            level == LOOKS.len() - 1 || self.ribbon_room.zip(width).is_none_or(|(room, width)| *width <= room)
        };
        let level = (first..LOOKS.len()).find(|level| fits(*level)).unwrap_or(first);
        let groups = self.ribbon_groups(open, LOOKS[level]).into_iter().map(|(caption, items)| group(caption, items));
        let tabs = TabBar::new("composer-tabs").underline().small().selected_index(open).children(
            TABS.iter().enumerate().map(|(at, name)| {
                Tab::new().label(tr(name)).on_click(cx.listener(move |this, _, _, cx| {
                    this.ribbon_tab = at;
                    cx.notify();
                }))
            }),
        );
        let head = h_flex()
            .px_2()
            .pt_1()
            .gap_1()
            .bg(cx.theme().title_bar)
            .child(tabs)
            .child(div().flex_1())
            .child(discard)
            .child(send);
        let key = (open, level);
        let row = measured(self.this.clone(), move |this, width| this.ribbon_widths.insert(key, width) != Some(width));
        // The card's padding and border off the pane's width.
        let room = measured(self.this.clone(), |this, width| {
            let room = width - px(36.);
            this.ribbon_room.replace(room) != Some(room)
        });
        let card = card(groups.collect(), level, row, cx).relative().child(room);
        v_flex().flex_none().child(head).child(card)
    }

    // The groups of composer tab `tab`, with their captions.
    pub(crate) fn ribbon_groups(&self, tab: usize, look: Look) -> Vec<(String, Vec<AnyElement>)> {
        let text = || (t!("composer.group.text"), self.text_group(look));
        let paragraph = || (t!("composer.group.paragraph"), self.paragraph_group());
        match tab {
            0 => vec![text(), paragraph(), (t!("composer.group.include"), self.include_group(look, false))],
            1 => vec![(t!("composer.group.include"), self.include_group(look, true))],
            2 => vec![text(), paragraph()],
            _ => {
                let bcc = look
                    .button(crate::ribbon::sized("show-bcc-field"), IconName::Eye, tr(FIELDS[2]))
                    .selected(self.bcc)
                    .on_click(self.act(|this, _, cx| {
                        this.bcc = !this.bcc;
                        cx.notify();
                    }));
                let save = look
                    .button(crate::ribbon::sized("save-draft"), IconName::Save, t!("composer.save_draft"))
                    .on_click(self.act(|this, _, cx| {
                        this.save_draft(false, cx);
                    }));
                let mut groups = vec![
                    (t!("composer.group.fields"), vec![bcc.into_any_element()]),
                    (t!("composer.group.tracking"), vec![self.receipt_button(look).into_any_element()]),
                    (
                        t!("composer.group.sending"),
                        vec![self.later_button(look).into_any_element(), save.into_any_element()],
                    ),
                ];
                groups.extend(self.ai_button(look).map(|ai| (t!("composer.ai"), vec![ai.into_any_element()])));
                groups
            }
        }
    }
}
