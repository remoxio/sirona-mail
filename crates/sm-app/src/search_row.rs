// Search: a button in each module's header opens a row with the box under it.
use crate::*;

impl MailWindow {
    pub(crate) fn search_button(&self, look: Look, cx: &mut Context<Self>) -> Button {
        look.button(Button::new("search"), IconName::Search, search_hint(self.view))
            .tooltip_with_action(search_hint(self.view), &FocusSearch, None)
            .selected(self.search_open[self.view as usize])
            .on_click(cx.listener(|this, _, window, cx| match this.search_open[this.view as usize] {
                true => this.close_search(window, cx),
                false => this.open_search(window, cx),
            }))
    }

    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The list has to be there: a mail read over it gives way.
        if self.view == View::Mail {
            self.reading_open = false;
        }
        self.search_open[self.view as usize] = true;
        self.search[self.view as usize].update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    // Closed, it hides nothing: the search ends with it.
    pub(crate) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.view as usize;
        self.search_open[at] = false;
        self.search[at].update(cx, |input, cx| input.set_value("", window, cx));
        if !self.query[at].is_empty() {
            self.typed(at, String::new(), cx);
        }
        window.focus(if self.view == View::Mail { &self.list_focus } else { &self.focus }, cx);
        cx.notify();
    }

    pub(crate) fn search_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let at = self.view as usize;
        let row = h_flex()
            .key_context("SearchRow")
            .on_action(cx.listener(|this, _: &CloseSearch, window, cx| this.close_search(window, cx)))
            .flex_none()
            .p_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.search[at]).prefix(Icon::new(IconName::Search).small()).cleanable(true)),
            )
            .when(self.view == View::Mail, |row| row.child(self.scope_button(cx)));
        self.search_open[at].then_some(row)
    }

    // Where a mail search looks.
    fn scope_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (mail, scope) = (cx.weak_entity(), self.scope);
        Button::new("scope").ghost().tool_button().small().label(scope_name(scope)).dropdown_caret(true).dropdown_menu(
            move |menu, _, _| {
                wide_search::SCOPES.iter().fold(menu, |menu, &(of, _)| {
                    let mail = mail.clone();
                    menu.item(PopupMenuItem::new(scope_name(of)).checked(of == scope).on_click(move |_, _, cx| {
                        let _ = mail.update(cx, |mail, cx| {
                            mail.scope = of;
                            mail.search_mail(cx);
                        });
                    }))
                })
            },
        )
    }
}

fn scope_name(scope: wide_search::Scope) -> String {
    match scope {
        wide_search::Scope::Folder => sm_core::t!("mail.search.scope.folder"),
        wide_search::Scope::Account => sm_core::t!("mail.search.scope.account"),
        wide_search::Scope::All => sm_core::t!("mail.search.scope.all"),
    }
}
