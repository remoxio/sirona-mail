// The composer's buttons on the main window's ribbon while it is written in a tab, as Outlook on the web's.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::*;
use sm_core::l10n::tr;
use sm_core::t;

use super::{Composer, FIELDS, Size};
use crate::ribbon::Look;

pub const TABS: [&str; 4] =
    ["composer.tab.message", "composer.tab.insert", "composer.tab.format", "composer.tab.options"];

impl Composer {
    pub(crate) fn attach_button(&self, look: Look) -> Button {
        look.button(Button::new("attach"), IconName::Paperclip, t!("composer.attach"))
            .disabled(self.sending)
            .on_click(self.act(|this, window, cx| this.pick_files(window, cx)))
    }

    pub(crate) fn receipt_button(&self, look: Look) -> Button {
        look.button(Button::new("receipt"), IconName::MailCheck, t!("composer.receipt"))
            .selected(self.receipt)
            .tooltip(t!("composer.receipt.tooltip"))
            .on_click(self.act(|this, _, cx| {
                this.receipt = !this.receipt;
                cx.notify();
            }))
    }

    // Font and size over the marks, as Office's small buttons.
    fn text_group(&self, look: Look, cx: &App) -> Vec<AnyElement> {
        // Two rows as tall as one large button.
        let size: Size = match look {
            Look::Large => |button| button.ghost().tool_button().xsmall(),
            _ => |button| button.ghost().tool_button().small(),
        };
        let (fonts, marks) = (self.font_buttons(size), self.mark_buttons(size, cx));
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

    fn paragraph_group(&self, cx: &App) -> Vec<AnyElement> {
        let size: Size = |button| button.ghost().tool_button().small();
        self.list_buttons(size, cx).into_iter().map(IntoElement::into_any_element).collect()
    }

    fn include_group(&self, look: Look, templates: bool, cx: &App) -> Vec<AnyElement> {
        let link = self.link_button(look.button(Button::new("link"), IconName::Link, t!("composer.format.link")), cx);
        let picture = self.picture_button(look.button(
            Button::new("picture"),
            IconName::ImagePlus,
            t!("composer.format.picture"),
        ));
        let mut items =
            vec![self.attach_button(look).into_any_element(), link.into_any_element(), picture.into_any_element()];
        if templates {
            items.push(self.templates_button(look).into_any_element());
        }
        items
    }

    // The groups of composer tab `tab`, with their captions.
    pub(crate) fn ribbon_groups(&self, tab: usize, look: Look, cx: &App) -> Vec<(String, Vec<AnyElement>)> {
        let text = || (t!("composer.group.text"), self.text_group(look, cx));
        let paragraph = || (t!("composer.group.paragraph"), self.paragraph_group(cx));
        match tab {
            0 => vec![text(), paragraph(), (t!("composer.group.include"), self.include_group(look, false, cx))],
            1 => vec![(t!("composer.group.include"), self.include_group(look, true, cx))],
            2 => vec![text(), paragraph()],
            _ => {
                let bcc = look
                    .button(Button::new("show-bcc-field"), IconName::Eye, tr(FIELDS[2]))
                    .selected(self.bcc)
                    .on_click(self.act(|this, _, cx| {
                        this.bcc = !this.bcc;
                        cx.notify();
                    }));
                let save = look.button(Button::new("save-draft"), IconName::Save, t!("composer.save_draft")).on_click(
                    self.act(|this, _, cx| {
                        this.save_draft(false, cx);
                    }),
                );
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
