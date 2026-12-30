use crate::respond::{self, shown};
use std::path::PathBuf;

use chrono::Local;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Copy, Cut, Input, InputEvent, InputState, Position, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::question;
use sm_core::l10n::tr;
use sm_core::rich::Mark;
use sm_core::t;
use sm_core::templates::{self, Template};
use sm_core::{Attachment, FolderRole, Identity, Mailbox, MessageSummary, Original, Outgoing, Respond};
use sm_engine::{Appearance, Command, CommandBar};

use crate::attachments_view::{icon_for, size_text};
use crate::respond::Draft;
use crate::ribbon::Look;
use crate::{MailWindow, folder_tree};

mod ai;
mod formatting;
mod quoted;
pub mod ribbon_tabs;
pub use formatting::{Bold, Italic, Underline};

actions!(composer, [SendMail]);

const AUTOSAVE: u64 = 30;
const FIELDS: [&str; 3] = ["composer.field.to", "composer.field.cc", "composer.field.bcc"];

type Choice = Entity<SelectState<Vec<SharedString>>>;
// How a button is drawn where it sits: the composer's own bars or the ribbon.
pub type Size = fn(Button) -> Button;

// Typed from the start of a word of the name or of the address, or the whole name.
// Someone, or a group with its people.
pub type Suggestion = (Mailbox, Vec<Mailbox>);

fn fits(name: &str, address: &str, typed: &str) -> bool {
    let words = name.split_whitespace().chain(address.split(['@', '.', '_', '-']));
    name.starts_with(typed) || address.starts_with(typed) || words.into_iter().any(|word| word.starts_with(typed))
}

fn mailbox(identity: &Identity) -> Mailbox {
    Mailbox { name: identity.name.clone(), address: identity.address.clone() }
}

// Standard "-- " delimiter.
fn signed(signature: &str) -> String {
    match signature.is_empty() {
        true => String::new(),
        false => format!("\n\n-- \n{signature}"),
    }
}

pub struct Composer {
    mail: WeakEntity<MailWindow>,
    this: WeakEntity<Self>,
    number: u64,
    // In a tab of the main window, not a window of its own.
    tabbed: bool,
    // Accounts may change meanwhile, so match by address.
    account: String,
    from: Mailbox,
    // The addresses to send from, each with its account's address.
    identities: Vec<(String, Identity)>,
    choice: Option<Choice>,
    // Signature last inserted, swapped while still present.
    signature: String,
    // The quoted original after the signature.
    quote: String,
    original: Option<Original>,
    forwarded: Vec<Attachment>,
    // The fields as first filled, to tell whether anything was written.
    untouched: String,
    appearance: Appearance,
    font: sm_core::rich::Font,
    recipients: [Entity<InputState>; 3],
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    // The body's formatting, the text it was last seen with, and a style picked to type in.
    rich: sm_core::rich::Rich,
    last: String,
    pending: Option<sm_core::rich::Style>,
    history: sm_core::rich::History,
    // A link being written for this range of the body.
    linking: Option<(std::ops::Range<usize>, Entity<InputState>)>,
    _link: Option<Subscription>,
    // The swatch row open under the bar.
    painting: Option<sm_core::rich::Paint>,
    files: Vec<(PathBuf, Attachment)>,
    bcc: bool,
    receipt: bool,
    sending: bool,
    // Discard confirmed; don't ask again.
    closing: bool,
    // People seen in mail here; contacts are read from the main window as typed.
    people: Vec<Mailbox>,
    // The recipient field and who it may mean, each with a group's people.
    suggest: Option<(usize, Vec<Suggestion>)>,
    // The field typed in last, and how many directory people were known then.
    typing: Option<(usize, usize)>,
    // Its copy in Drafts, and the fields as last saved there.
    draft: Option<String>,
    saved: String,
    _autosave: Task<()>,
    // A save is on its way; its answer gives the id the next save or the send replaces.
    saving: bool,
    send_after_save: Option<Outgoing>,
    // Chosen with Send later.
    later: Option<i64>,
    problem: Option<SharedString>,
    // The HTML original kept below the text, shown as the reader shows mail, and whether it is open.
    quoted: Option<sm_core::MessageBody>,
    quote_open: bool,
    html: crate::html_view::HtmlState,
    reading: FocusHandle,
    settings: sm_engine::Settings,
    // The model server is set up; its row under the bar.
    ai: bool,
    writing: Option<ai::Writing>,
    _subscriptions: Vec<Subscription>,
}

impl MailWindow {
    pub fn compose(&mut self, draft: Option<Draft>, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.selected.0;
        let identities: Vec<(String, Identity)> = self
            .senders(account)
            .into_iter()
            .map(|(at, identity)| (self.accounts[at].address.clone(), identity))
            .collect();
        if identities.is_empty() {
            let note = Notification::warning(t!("composer.no_sender"));
            return window.push_notification(note, cx);
        }
        // shortcut: read on the UI thread; move off it if many thousand messages make it slow.
        let people = self.engine.store().and_then(|store| store.people().ok()).unwrap_or_default();
        for at in (0..self.accounts.len()).filter(|at| !self.contacts.contains_key(at)) {
            self.engine.send(at, Command::Contacts);
        }
        self.composers.retain(|_, (_, composer)| composer.upgrade().is_some());
        self.composed += 1;
        let (number, mail, appearance) = (self.composed, cx.weak_entity(), self.settings.appearance);
        let app = cx.try_global::<gpui_look::frame::AppWindow>().cloned();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some(t!("composer.new").into()), ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(760.), px(640.)), cx))),
            window_min_size: Some(size(px(480.), px(360.))),
            app_id: app.as_ref().map(|app| app.app_id.to_string()),
            icon: app.and_then(|app| app.icon),
            ..Default::default()
        };
        let ai = self.settings.ai.ready();
        let font = draft.as_ref().and_then(|draft| draft.font.clone()).unwrap_or_else(|| self.settings.font.clone());
        // Popped out reading means windows for writing too.
        let tabbed = !self.settings.compose_in_window && self.settings.reading_pane != sm_engine::ReadingPane::Popout;
        let settings = self.settings.clone();
        if tabbed {
            let composer = cx.new(|cx| Composer {
                ai,
                font,
                settings,
                ..Composer::new(mail, number, (identities, people), (appearance, true), draft, window, cx)
            });
            self.composers.insert(number, (None, composer.downgrade()));
            return self.write_in_tab(composer, cx);
        }
        let build = |window: &mut Window, cx: &mut App| {
            cx.new(|cx| Composer {
                ai,
                font,
                settings,
                ..Composer::new(mail, number, (identities, people), (appearance, false), draft, window, cx)
            })
        };
        match gpui_kit::open_window(options, cx, build) {
            Ok((handle, composer)) => {
                self.composers.insert(number, (Some(handle), composer.downgrade()));
            }
            Err(error) => {
                let problem = t!("composer.open_failed", reason = error);
                window.push_notification(Notification::error(problem), cx);
            }
        }
    }

    // This account's addresses first, its own signature on each; then the other accounts' own.
    pub fn senders(&self, account: usize) -> Vec<(usize, Identity)> {
        let others = (0..self.accounts.len()).filter(|at| *at != account);
        let mut choices = Vec::new();
        for at in std::iter::once(account).chain(others) {
            let Some(own) = self.engine.sender(at).filter(|_| self.offers(at, crate::session::View::Mail)) else {
                continue;
            };
            let config = self.configs.iter().find(|config| config.address == own.address);
            let mut found = self.identities.get(&at).cloned().unwrap_or_default();
            if found.is_empty() {
                let (address, name) = (own.address.clone(), own.name.clone());
                found.push(Identity { address, name, signature: String::new(), default: true });
            }
            if at == account {
                let aliases = config.into_iter().flat_map(|config| &config.aliases);
                for mailbox in aliases.flat_map(|alias| sm_core::parse_addresses(alias).unwrap_or_default()) {
                    let name = if mailbox.name.is_empty() { own.name.clone() } else { mailbox.name };
                    found.push(Identity { address: mailbox.address, name, signature: String::new(), default: false });
                }
            } else {
                let main = found.iter().position(|identity| identity.default).unwrap_or(0);
                found = vec![found.swap_remove(main)];
            }
            if let Some(signature) = config.map(|config| &config.signature).filter(|signature| !signature.is_empty()) {
                found.iter_mut().for_each(|identity| identity.signature = signature.clone());
            }
            choices.extend(found.into_iter().map(|identity| (at, identity)));
        }
        choices
    }

    pub fn draft_saved(
        &mut self,
        account: usize,
        number: u64,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.composers.get(&number).and_then(|(_, composer)| composer.upgrade()) {
            // Deferred: the composer may hand the message back to this window.
            Some(composer) => {
                App::defer(cx, move |cx| composer.update(cx, |composer, cx| composer.draft_saved(result, cx)))
            }
            None if result.is_err() => {
                let reason = result.err().unwrap_or_default();
                window.push_notification(Notification::error(t!("composer.draft_failed", reason = reason)), cx);
            }
            None => {}
        }
        // A closed composer's draft shows up in an open Drafts folder.
        if account == self.selected.0
            && let Some(drafts) = self.current().filter(|folder| folder.role == Some(FolderRole::Drafts))
        {
            self.engine.send(account, Command::Messages(drafts.id.clone()));
        }
    }

    // Takes a saved draft up again; sending or saving replaces it.
    pub fn edit_draft(&mut self, folder: &str, message: &MessageSummary, window: &mut Window, cx: &mut Context<Self>) {
        let Some(body) = self.bodies.get(&(self.selected.0, folder.to_string(), message.id.clone())) else { return };
        let body = body.clone();
        self.unschedule(&message.id, window, cx);
        // The original it keeps stays as it looked.
        let (own, quote) = body.html.as_deref().map(respond::split_quote).unzip();
        let quoted = quote.flatten().map(|quote| sm_core::MessageBody {
            text: format!("\n\n{}", respond::readable(&quote).trim()),
            html: Some(quote),
            ..Default::default()
        });
        let (text, rich) =
            own.as_deref().map_or_else(|| (body.text.clone(), Default::default()), sm_core::rich::from_html);
        let draft = Draft {
            rich,
            font: body.html.as_deref().map(sm_core::rich::font_of),
            to: body.headers.to.clone(),
            cc: body.headers.cc.clone(),
            subject: message.subject.clone(),
            text,
            quote: String::new(),
            original: None,
            came_to: body.headers.from.first().map(|from| from.address.clone()),
            draft: Some(message.id.clone()),
            signed: true,
            quoted,
            ..Draft::default()
        };
        self.compose(Some(draft), window, cx);
    }

    // Contacts, then people written to.
    // People, then groups with their people.
    fn contact_people(&self) -> Vec<Suggestion> {
        let contacts = self.contacts.values().flatten();
        let groups = contacts
            .clone()
            .filter(|contact| !contact.members.is_empty())
            .map(|group| (Mailbox { name: group.name.clone(), address: String::new() }, group.members.clone()));
        contacts
            .flat_map(|contact| {
                contact.emails.iter().map(|address| Mailbox { name: contact.name.clone(), address: address.clone() })
            })
            .chain(self.collected.mailboxes())
            .map(|mailbox| (mailbox, Vec::new()))
            .chain(groups)
            .chain(self.directory_people().into_iter().flat_map(|person| {
                let name = person.name;
                person.emails.into_iter().map(move |address| (Mailbox { name: name.clone(), address }, Vec::new()))
            }))
            .collect()
    }

    pub fn sending(&self, cx: &App) -> bool {
        self.composers
            .values()
            .any(|(_, composer)| composer.upgrade().is_some_and(|composer| composer.read(cx).sending))
    }

    pub fn sent(
        &mut self,
        account: usize,
        number: u64,
        result: Result<Option<String>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.outbox_sent(number, &result, window, cx) && result.is_err() {
            return;
        }
        let reason = match result {
            Ok(note) => {
                self.drop_composer(number, cx);
                if let Some(note) = note {
                    window.push_notification(Notification::warning(note).autohide(false), cx);
                }
                // Shown, or beside the open folder's conversations.
                let sent = folder_tree::with_role(&self.accounts[account].folders, FolderRole::Sent);
                if let Some(sent) = sent.map(|sent| sent.id.clone())
                    && self.messages.contains_key(&(account, sent.clone()))
                {
                    self.engine.send(account, Command::Messages(sent));
                }
                return;
            }
            Err(reason) => reason,
        };
        match self.composers.get(&number).and_then(|(_, composer)| composer.upgrade()) {
            Some(composer) => composer.update(cx, |composer, cx| {
                composer.sending = false;
                composer.problem = Some(t!("composer.not_sent", reason = reason).into());
                cx.notify();
            }),
            None => window.push_notification(Notification::error(t!("composer.message_not_sent", reason = reason)), cx),
        }
    }
}

impl Composer {
    fn new(
        mail: WeakEntity<MailWindow>,
        number: u64,
        // From whom, and to whom it may go.
        (identities, people): (Vec<(String, Identity)>, Vec<Mailbox>),
        (appearance, tabbed): (Appearance, bool),
        mut draft: Option<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if !tabbed {
            crate::restyle(appearance, window, cx);
        }
        let recipients = FIELDS.map(|_| cx.new(|cx| InputState::new(window, cx)));
        let speller = cx.global::<crate::spelling::Speller>().clone();
        let subject = cx.new(|cx| InputState::new(window, cx).spell_checker(speller.clone()));
        let body = cx.new(|cx| TextareaState::new(window, cx).spell_checker(speller.clone()));
        // A reply goes out from the address it came to.
        let came_to = draft.as_ref().and_then(|draft| draft.came_to.as_deref());
        let chosen = identities
            .iter()
            .position(|(_, identity)| came_to.is_some_and(|address| identity.address.eq_ignore_ascii_case(address)))
            .or_else(|| identities.iter().position(|(_, identity)| identity.default))
            .unwrap_or(0);
        let (account, identity) = identities[chosen].clone();
        let (from, mut signature) = (mailbox(&identity), signed(&identity.signature));
        // A saved draft has its signature already.
        if draft.as_ref().is_some_and(|draft| draft.signed) {
            signature.clear();
        }
        let (written, quote) =
            draft.as_ref().map_or_else(Default::default, |draft| (draft.text.clone(), draft.quote.clone()));
        let rich = draft.as_ref().map(|draft| draft.rich.clone()).unwrap_or_default();
        let text = format!("{written}{signature}{quote}");
        if !text.is_empty() {
            body.update(cx, |body, cx| body.set_value(text, window, cx));
        }
        if let Some(draft) = &draft {
            let list = |list: &[Mailbox]| list.iter().map(shown).collect::<Vec<_>>().join(", ");
            let filled = [list(&draft.to), list(&draft.cc), list(&draft.bcc)];
            for (input, value) in recipients.iter().zip(filled) {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
            subject.update(cx, |input, cx| input.set_value(draft.subject.clone(), window, cx));
            if !tabbed {
                window.set_window_title(&draft.subject);
            }
        }
        let choice = (identities.len() > 1).then(|| {
            let labels: Vec<SharedString> =
                identities.iter().map(|(_, identity)| shown(&mailbox(identity)).into()).collect();
            cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(chosen)), window, cx))
        });
        let mut subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| {
                if !this.tabbed {
                    crate::restyle(this.appearance, window, cx)
                }
            }),
            cx.subscribe_in(&subject, window, move |_, subject, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event
                    && !tabbed
                {
                    let typed = subject.read(cx).value();
                    let title = Some(typed.trim())
                        .filter(|typed| !typed.is_empty())
                        .map_or_else(|| t!("composer.new"), str::to_string);
                    window.set_window_title(&title);
                }
            }),
        ];
        subscriptions.push(cx.subscribe_in(&body, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Change = event {
                this.body_changed(window, cx);
            }
        }));
        // The directory answers after the typing; its people join the suggestions then.
        if let Some(main) = mail.upgrade() {
            subscriptions.push(cx.observe(&main, |this: &mut Self, main, cx| {
                let known = main.read(cx).directory.found.values().map(Vec::len).sum::<usize>();
                if let Some((at, seen)) = this.typing.filter(|(_, seen)| *seen != known) {
                    this.typing = Some((at, seen));
                    this.suggest_for(at, cx);
                }
            }));
        }
        for (at, input) in recipients.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.suggest_for(at, cx),
                    InputEvent::PressEnter { .. } => this.take(at, 0, window, cx),
                    InputEvent::Focus if this.suggest.as_ref().is_some_and(|(field, _)| *field != at) => {
                        this.suggest = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ));
        }
        if let Some(choice) = &choice {
            subscriptions.push(cx.subscribe_in(
                choice,
                window,
                |this, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                    let SelectEvent::Confirm(Some(label)) = event else { return };
                    if let Some(at) =
                        this.identities.iter().position(|(_, identity)| shown(&mailbox(identity)) == label.as_ref())
                    {
                        this.pick(at, window, cx);
                    }
                },
            ));
        }
        // A tab is closed by the main window, which asks it first.
        if !tabbed {
            let composer = cx.weak_entity();
            window.on_window_should_close(cx, move |_, cx| {
                composer.update(cx, |composer, cx| composer.may_close(cx)).unwrap_or(true)
            });
        }
        let draft_id = draft.as_ref().and_then(|draft| draft.draft.clone());
        let quoted = draft.as_mut().and_then(|draft| draft.quoted.take());
        let (bcc, receipt, files) = draft
            .as_mut()
            .map(|draft| (!draft.bcc.is_empty(), draft.receipt, std::mem::take(&mut draft.files)))
            .unwrap_or_default();
        let (original, forwarded) = match draft.and_then(|draft| draft.original) {
            Some(original) => (Some(original.clone()), original.attachments),
            None => (None, Vec::new()),
        };
        match original.as_ref().filter(|original| original.respond != Respond::Forward) {
            Some(_) => body.update(cx, |body, cx| {
                body.focus(window, cx);
                body.set_cursor_position(Position::new(0, 0), window, cx);
            }),
            None => recipients[0].update(cx, |input, cx| input.focus(window, cx)),
        }
        let mut composer = Self {
            mail,
            this: cx.weak_entity(),
            number,
            tabbed,
            account,
            from,
            identities,
            choice,
            signature,
            quote,
            original,
            forwarded,
            untouched: String::new(),
            appearance,
            font: Default::default(),
            quote_open: true,
            quoted,
            html: Default::default(),
            reading: cx.focus_handle(),
            settings: Default::default(),
            recipients,
            subject,
            last: body.read(cx).value().to_string(),
            body,
            rich,
            pending: None,
            history: Default::default(),
            linking: None,
            _link: None,
            painting: None,
            files: Vec::new(),
            bcc: false,
            receipt: false,
            sending: false,
            closing: false,
            people,
            suggest: None,
            draft: draft_id,
            saved: String::new(),
            saving: false,
            send_after_save: None,
            later: None,
            _autosave: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(AUTOSAVE)).await;
                    if this.update(cx, |this, cx| this.save_draft(false, cx)).is_err() {
                        break;
                    }
                }
            }),
            problem: None,
            ai: false,
            writing: None,
            typing: None,
            _subscriptions: subscriptions,
        };
        (composer.bcc, composer.receipt) = (bcc, receipt);
        composer.attach(files, cx);
        composer.show_styles(cx);
        composer.untouched = composer.snapshot(cx);
        composer.saved = composer.untouched.clone();
        composer
    }

    fn snapshot(&self, cx: &App) -> String {
        let fields = self.recipients.iter().chain([&self.subject]).map(|input| input.read(cx).value().to_string());
        let body = [self.body.read(cx).value().to_string(), format!("{:?}", self.rich.spans())];
        fields.chain(body).collect::<Vec<_>>().join("\u{1}")
    }

    fn written(&self, cx: &App) -> bool {
        !self.files.is_empty() || self.snapshot(cx) != self.untouched
    }

    fn pick(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((account, identity)) = self.identities.get(at).cloned() else { return };
        let (from, signature) = (mailbox(&identity), signed(&identity.signature));
        self.account = account;
        let (text, fresh) = (self.body.read(cx).value().to_string(), !self.written(cx));
        if let Some(written) = text.strip_suffix(format!("{}{}", self.signature, self.quote).as_str()) {
            let text = format!("{written}{signature}{}", self.quote);
            self.body.update(cx, |body, cx| body.set_value(text, window, cx));
            self.body_set(cx);
            self.signature = signature;
        }
        if fresh {
            self.untouched = self.snapshot(cx);
        }
        self.from = from;
        cx.notify();
    }

    // Closing keeps what was written in Drafts.
    pub(crate) fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.closing || self.sending || self.save_draft(true, cx) {
            return true;
        }
        self.problem = Some(t!("composer.cannot_save").into());
        cx.notify();
        false
    }

    // Contacts first, then those seen in mail; by name or address, as typed after the last comma.
    fn suggest_for(&mut self, at: usize, cx: &mut Context<Self>) {
        let text = self.recipients[at].read(cx).value().to_lowercase();
        let typed = text.rsplit(',').next().unwrap_or_default().trim().to_string();
        self.suggest = None;
        if typed.chars().count() >= 2 && !typed.contains('>') {
            let known = self.mail.update(cx, |mail, cx| {
                mail.ask_directory(&typed, cx);
                mail.directory.found.values().map(Vec::len).sum::<usize>()
            });
            self.typing = Some((at, known.unwrap_or_default()));
            let contacts = self.mail.upgrade().map(|mail| mail.read(cx).contact_people()).unwrap_or_default();
            let mut taken: Vec<String> = Vec::new();
            let found: Vec<Suggestion> = contacts
                .into_iter()
                .chain(self.people.iter().map(|mailbox| (mailbox.clone(), Vec::new())))
                .filter(|(mailbox, members)| {
                    let address = mailbox.address.to_lowercase();
                    let fits = fits(&mailbox.name.to_lowercase(), &address, &typed);
                    let key = if members.is_empty() { address.clone() } else { mailbox.name.to_lowercase() };
                    let fresh = !taken.contains(&key) && (address.is_empty() || !text.contains(&format!("{address}>")));
                    taken.push(key);
                    fits && fresh
                })
                .take(6)
                .collect();
            if !found.is_empty() {
                self.suggest = Some((at, found));
            }
        }
        cx.notify();
    }

    fn take(&mut self, at: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let chosen =
            self.suggest.take().filter(|(field, _)| *field == at).and_then(|(_, list)| list.into_iter().nth(index));
        self.typing = None;
        let Some((mailbox, members)) = chosen else { return cx.notify() };
        let text = self.recipients[at].read(cx).value().to_string();
        let head = match text.rfind(',') {
            Some(comma) => format!("{}, ", text[..comma].trim_end()),
            None => String::new(),
        };
        let chosen = match members.is_empty() {
            true => shown(&mailbox),
            false => members.iter().map(shown).collect::<Vec<_>>().join(", "),
        };
        let written = format!("{head}{chosen}, ");
        let end = written.encode_utf16().count() as u32;
        self.recipients[at].update(cx, |input, cx| {
            input.set_value(written, window, cx);
            input.set_cursor_position(Position::new(0, end), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn suggestions(&self, at: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, list) = self.suggest.as_ref().filter(|(field, _)| *field == at)?;
        let theme = cx.theme();
        let rows = list.iter().enumerate().map(|(index, (mailbox, members))| {
            let detail = match members.len() {
                0 => mailbox.address.clone(),
                count => t!("composer.suggestion.group", count = count),
            };
            h_flex()
                .id(("suggestion", index))
                .px_3()
                .py_1()
                .gap_2()
                .cursor_pointer()
                .hover(|row| row.bg(theme.accent))
                .child(div().text_sm().child(if mailbox.name.is_empty() {
                    mailbox.address.clone()
                } else {
                    mailbox.name.clone()
                }))
                .when(!mailbox.name.is_empty(), |row| {
                    row.child(div().text_xs().text_color(theme.muted_foreground).child(detail))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.take(at, index, window, cx)))
        });
        let list = v_flex()
            .absolute()
            .top(px(36.))
            .left(px(70.))
            .min_w(px(320.))
            .py_1()
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded(px(6.))
            .shadow_md()
            .children(rows);
        Some(deferred(list).with_priority(1).into_any_element())
    }

    // Its window, or its tab.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabbed {
            false => window.remove_window(),
            true => {
                let number = self.number;
                let _ = self.mail.update(cx, |mail, cx| mail.drop_composer(number, cx));
            }
        }
    }

    // The tab's title.
    pub(crate) fn title(&self, cx: &App) -> String {
        Some(self.subject.read(cx).value().trim().to_string())
            .filter(|subject| !subject.is_empty())
            .unwrap_or_else(|| t!("composer.new"))
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.written(cx) && self.draft.is_none() {
            return self.close(window, cx);
        }
        let composer = cx.weak_entity();
        let (title, text) = (t!("composer.discard.title"), t!("composer.discard.text"));
        question(title, text, t!("composer.discard"), true, window, cx, move |window, cx| {
            let _ = composer.update(cx, |composer, cx| {
                composer.closing = true;
                if let Some(draft) = composer.draft.take() {
                    composer.to_account(cx, Command::DeleteDraft(draft));
                }
                composer.close(window, cx);
            });
        });
    }

    // Recipients as far as they read; a draft keeps what it can.
    fn message(&self, [to, cc, bcc]: [Vec<Mailbox>; 3], cx: &App) -> Outgoing {
        Outgoing {
            from: self.from.clone(),
            to,
            cc,
            bcc,
            subject: self.subject.read(cx).value().trim().to_string(),
            text: format!("{}{}", self.body.read(cx).value(), self.quoted.as_ref().map_or("", |quoted| &quoted.text)),
            html: self.html(cx),
            files: self.files.iter().map(|(path, _)| path.clone()).collect(),
            original: self
                .original
                .clone()
                .map(|original| Original { attachments: self.forwarded.clone(), ..original }),
            calendar: None,
            draft: self.draft.clone(),
            receipt: self.receipt,
        }
    }

    // False when it could not be handed to the account. Closing saves even while a save is on its way.
    fn save_draft(&mut self, closing: bool, cx: &mut Context<Self>) -> bool {
        let now = self.snapshot(cx);
        if self.sending || (self.saving && !closing) || now == self.saved || (!self.written(cx) && self.draft.is_none())
        {
            return true;
        }
        let lists = self
            .recipients
            .each_ref()
            .map(|input| sm_core::parse_addresses(&input.read(cx).value()).unwrap_or_default());
        let message = self.message(lists, cx);
        self.saved = now;
        self.saving = self.to_account(cx, Command::SaveDraft(self.number, message));
        self.saving
    }

    pub fn draft_saved(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.saving = false;
        match result {
            Ok(id) => self.draft = Some(id),
            Err(reason) => {
                self.saved.clear();
                self.problem = Some(t!("composer.draft_failed", reason = reason).into());
                // Not kept in Drafts, it is not sent later either.
                if self.later.is_some() {
                    (self.send_after_save, self.sending) = (None, false);
                }
            }
        }
        if let Some(mut message) = self.send_after_save.take() {
            message.draft = self.draft.clone();
            self.hand_over(message, cx);
        }
        cx.notify();
    }

    fn to_account(&self, cx: &mut Context<Self>, command: Command) -> bool {
        let address = self.account.clone();
        self.mail
            .update(cx, |mail, _| {
                let account = mail.account_of(&address)?;
                mail.engine.send(account, command);
                Some(())
            })
            .ok()
            .flatten()
            .is_some()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.later = None;
        self.send_checked(window, cx);
    }

    fn send_later(&mut self, at: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.later = Some(at);
        self.send_checked(window, cx);
    }

    fn send_checked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let mut lists = Vec::new();
        for (at, (input, field)) in self.recipients.iter().zip(FIELDS).enumerate() {
            match sm_core::parse_addresses(&input.read(cx).value()) {
                Ok(list) => lists.push(list),
                Err(wrong) => {
                    self.bcc |= at == 2;
                    self.problem = Some(t!("composer.bad_address", field = tr(field), wrong = wrong).into());
                    input.update(cx, |input, cx| input.focus(window, cx));
                    return cx.notify();
                }
            }
        }
        let Ok([to, cc, bcc]) = <[Vec<Mailbox>; 3]>::try_from(lists) else { return };
        if to.is_empty() && cc.is_empty() && bcc.is_empty() {
            self.problem = Some(t!("composer.no_recipient").into());
            self.recipients[0].update(cx, |input, cx| input.focus(window, cx));
            return cx.notify();
        }
        let message = self.message([to, cc, bcc], cx);
        let promised = sm_core::checks::promised_file(&message.text)
            .filter(|_| self.files.is_empty() && self.forwarded.is_empty())
            .map(|word| t!("composer.check.promised_file", word = word));
        let untitled = message.subject.is_empty().then(|| t!("composer.check.no_subject"));
        let found: Vec<String> = promised.into_iter().chain(untitled).collect();
        if found.is_empty() {
            return self.hand_over(message, cx);
        }
        let composer = cx.weak_entity();
        let title = match found.len() == 1 && message.subject.is_empty() {
            true => t!("composer.check.send_untitled"),
            false => t!("composer.check.send_anyway"),
        };
        question(title, found.join(" "), t!("composer.send"), false, window, cx, move |_, cx| {
            let _ = composer.update(cx, |composer, cx| composer.hand_over(message.clone(), cx));
        });
    }

    fn hand_over(&mut self, message: Outgoing, cx: &mut Context<Self>) {
        // Sent later, it waits in Drafts on the server, where opening it calls it off.
        let unsaved = self.later.is_some() && (self.draft.is_none() || self.snapshot(cx) != self.saved);
        if self.saving || unsaved {
            if !self.saving {
                self.saved = self.snapshot(cx);
                self.saving = self.to_account(cx, Command::SaveDraft(self.number, message.clone()));
            }
            self.send_after_save = self.saving.then_some(message);
            self.sending = self.saving;
            return cx.notify();
        }
        let (address, number, later) = (self.account.clone(), self.number, self.later);
        let held =
            self.mail.read_with(cx, |mail, _| (mail.settings.undo_send > 0 || later.is_some()).then_some(mail.home));
        if let Ok(Some(home)) = held {
            let mail = self.mail.clone();
            home.run(cx, move |window, cx| {
                let _ = mail.update(cx, |mail, cx| mail.hold((number, address), message, later, window, cx));
            });
            self.sending = true;
            return cx.notify();
        }
        let handed = self.mail.update(cx, |mail, _| {
            let account = mail.account_of(&address)?;
            mail.wrote(&message);
            mail.engine.send(account, Command::Send(number, message));
            Some(())
        });
        (self.sending, self.problem) = match handed {
            Ok(Some(())) => (true, None),
            Ok(None) => (false, Some(t!("composer.account_gone", address = address).into())),
            Err(_) => (false, Some(t!("composer.main_closed").into())),
        };
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("composer.attach.prompt").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |composer, cx| {
            let _ = match picked.await {
                Ok(Ok(Some(paths))) => composer.update(cx, |composer, cx| composer.attach(paths, cx)),
                Ok(Err(error)) => composer.update(cx, |composer, cx| {
                    composer.problem = Some(t!("composer.attach.chooser_failed", reason = error).into());
                    cx.notify();
                }),
                _ => Ok(()),
            };
        })
        .detach();
    }

    fn attach(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    if self.files.iter().all(|(known, _)| *known != path) {
                        let mime = mime_guess::from_path(&path).first_or_octet_stream().essence_str().to_string();
                        let id = path.display().to_string();
                        self.files.push((path, Attachment { id, name, mime, size: meta.len() }));
                    }
                }
                Ok(_) => self.problem = Some(t!("composer.attach.folder", name = name).into()),
                Err(error) => self.problem = Some(t!("composer.attach.failed", name = name, reason = error).into()),
            }
        }
        cx.notify();
    }

    fn chips(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (border, muted, radius) = (theme.border, theme.muted_foreground, theme.radius);
        let forwarded = self.forwarded.iter().enumerate().map(|(at, file)| (file, at, true));
        let local = self.files.iter().enumerate().map(|(at, (_, file))| (file, at, false));
        h_flex().flex_wrap().gap_2().px_3().py_2().border_b_1().border_color(border).children(
            forwarded.chain(local).map(|(file, at, original)| {
                h_flex()
                    .max_w(px(280.))
                    .pl_2()
                    .pr_1()
                    .py_1()
                    .gap_2()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .child(icon_for(file, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(file.name.clone()))
                            .child(div().text_xs().text_color(muted).child(size_text(file.size))),
                    )
                    .child(
                        Button::new((if original { "remove-forwarded" } else { "remove-file" }, at))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip(t!("composer.attachment.remove"))
                            .disabled(self.sending)
                            .on_click(cx.listener(move |composer, _, _, cx| {
                                match original {
                                    true => drop(composer.forwarded.remove(at)),
                                    false => drop(composer.files.remove(at)),
                                }
                                cx.notify();
                            })),
                    )
            }),
        )
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quote = self.quote_pane(window, cx);
        let theme = cx.theme();
        let (border, muted, danger, drop) = (theme.border, theme.muted_foreground, theme.danger, theme.drop_target);
        let title = self.title(cx);
        let sending = self.sending;
        // In a tab, the main window's ribbon holds the buttons the toolbar and format bar would.
        let ribbon = self.tabbed
            && self.mail.upgrade().is_some_and(|mail| mail.read(cx).settings.command_bar != CommandBar::Toolbar);
        // The main toolbar's buttons, so both bars are as tall.
        let look = Look::Bar { icons: true, labels: true };
        let bar = crate::hsla_of(crate::Surfaces::get(cx).panel);
        let field = |label: String, content: AnyElement| {
            h_flex()
                .px_3()
                .min_h(px(36.))
                .gap_2()
                .border_b_1()
                .border_color(border)
                .child(div().w(px(56.)).flex_shrink_0().text_sm().text_color(muted).child(label))
                .child(div().flex_1().min_w_0().child(content))
        };
        let line =
            |input: &Entity<InputState>| Input::new(input).appearance(false).disabled(sending).into_any_element();
        let from = match &self.choice {
            Some(choice) => Select::new(choice).appearance(false).disabled(sending).into_any_element(),
            // Aligned with the inputs' text.
            None => div().pl(px(10.)).text_sm().truncate().child(shown(&self.from)).into_any_element(),
        };
        let to = h_flex().child(div().flex_1().min_w_0().child(line(&self.recipients[0]))).when(!self.bcc, |row| {
            row.child(Button::new("show-bcc").ghost().xsmall().label(tr(FIELDS[2])).on_click(cx.listener(
                |composer, _, _, cx| {
                    composer.bcc = true;
                    cx.notify();
                },
            )))
        });
        let toolbar = h_flex()
            .min_h(px(44.))
            .py(px(3.))
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .bg(bar)
            .border_b_1()
            .border_color(border)
            .child(
                look.main(
                    Button::new("send"),
                    IconName::Send,
                    if sending { t!("composer.sending") } else { t!("composer.send") },
                )
                .disabled(sending)
                .tooltip_with_action(t!("composer.send"), &SendMail, Some("Composer"))
                .on_click(cx.listener(|composer, _, window, cx| composer.send(window, cx))),
            )
            .when(!ribbon, |bar| {
                bar.child(self.later_button(look))
                    .child(self.templates_button(look))
                    .children(self.ai_button(look))
                    .child(self.attach_button(look))
                    .child(self.receipt_button(look))
            })
            .child(
                Look::Bar { icons: true, labels: false }
                    .button(Button::new("discard"), IconName::Trash, t!("composer.discard"))
                    .on_click(cx.listener(|composer, _, window, cx| composer.discard(window, cx))),
            );
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .key_context("Composer")
            .on_action(cx.listener(|composer, _: &SendMail, window, cx| composer.send(window, cx)))
            .on_action(cx.listener(|composer, _: &Bold, window, cx| composer.toggle(Mark::Bold, window, cx)))
            .on_action(cx.listener(|composer, _: &Italic, window, cx| composer.toggle(Mark::Italic, window, cx)))
            .on_action(cx.listener(|composer, _: &Underline, window, cx| composer.toggle(Mark::Underline, window, cx)))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop))
            .on_drop(cx.listener(|composer, paths: &ExternalPaths, _, cx| composer.attach(paths.paths().to_vec(), cx)))
            .when(!self.tabbed, |composer| composer.children(gpui_look::frame::title_bar(title, window, cx)))
            .child(toolbar)
            .children(self.writing_row(cx))
            .child(field(t!("composer.field.from"), from))
            .child(field(tr(FIELDS[0]), to.into_any_element()).relative().children(self.suggestions(0, cx)))
            .child(field(tr(FIELDS[1]), line(&self.recipients[1])).relative().children(self.suggestions(1, cx)))
            .when(self.bcc, |composer| {
                composer
                    .child(field(tr(FIELDS[2]), line(&self.recipients[2])).relative().children(self.suggestions(2, cx)))
            })
            .child(field(t!("composer.field.subject"), line(&self.subject)))
            .when(!self.files.is_empty() || !self.forwarded.is_empty(), |composer| composer.child(self.chips(cx)))
            .children(self.problem.clone().map(|problem| {
                div().px_3().py_1p5().text_sm().text_color(danger).border_b_1().border_color(border).child(problem)
            }))
            .child(self.format_bar(!ribbon, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(120.))
                            .px_1()
                            .capture_action(cx.listener(Composer::paste))
                            .capture_action(
                                cx.listener(|composer, _: &Copy, window, cx| composer.copy(false, window, cx)),
                            )
                            .capture_action(
                                cx.listener(|composer, _: &Cut, window, cx| composer.copy(true, window, cx)),
                            )
                            .child(
                                Textarea::new(&self.body)
                                    .appearance(false)
                                    .disabled(sending)
                                    .h(relative(1.))
                                    .when_some(self.font.family.clone(), |body, family| body.font_family(family))
                                    .when_some(self.font.size, |body, size| body.text_size(px(size as f32 * 4. / 3.))),
                            ),
                    )
                    .children(quote),
            )
    }
}

impl Composer {
    // A click that reaches this composer from wherever its button is drawn.
    pub(crate) fn act(
        &self,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let this = self.this.clone();
        move |_, window, cx| drop(this.update(cx, |this, cx| act(this, window, cx)))
    }

    pub(crate) fn templates_button(&self, look: Look) -> impl IntoElement + use<> {
        let (composer, mail) = (self.this.clone(), self.mail.clone());
        look.button(Button::new("templates"), IconName::File, t!("composer.templates")).dropdown_menu(
            move |mut menu, _, cx| {
                let templates = mail.upgrade().map(|mail| mail.read(cx).settings.templates.clone()).unwrap_or_default();
                for template in templates {
                    let composer = composer.clone();
                    menu = menu.item(PopupMenuItem::new(template.label()).on_click(move |_, window, cx| {
                        let _ = composer.update(cx, |this, cx| this.use_template(&template, window, cx));
                    }));
                }
                let composer = composer.clone();
                menu.separator().item(PopupMenuItem::new(t!("composer.templates.save")).on_click(move |_, _, cx| {
                    let _ = composer.update(cx, |this, cx| this.save_template(cx));
                }))
            },
        )
    }

    fn use_template(&mut self, template: &Template, window: &mut Window, cx: &mut Context<Self>) {
        let (subject, body) = (self.subject.read(cx).value(), self.body.read(cx).value());
        let (subject, body) = templates::applied(template, &subject, &body);
        self.subject.update(cx, |input, cx| input.set_value(subject, window, cx));
        self.body.update(cx, |input, cx| input.set_value(body, window, cx));
        self.body_set(cx);
    }

    fn save_template(&mut self, cx: &mut Context<Self>) {
        let template = Template::of(&self.subject.read(cx).value(), &self.body.read(cx).value());
        let note = t!("composer.templates.saved", name = template.label());
        let mail = self.mail.clone();
        let Ok(home) = mail.read_with(cx, |mail, _| mail.home) else { return };
        home.run(cx, move |window, cx| {
            let _ = mail.update(cx, |mail, cx| {
                mail.change_settings(window, cx, |settings| templates::keep(&mut settings.templates, template))
            });
            window.push_notification(Notification::info(note), cx);
        });
    }

    pub(crate) fn later_button(&self, look: Look) -> impl IntoElement + use<> {
        let (composer, sending) = (self.this.clone(), self.sending);
        look.button(Button::new("send-later"), IconName::Clock, t!("composer.later")).disabled(sending).dropdown_menu(
            move |mut menu, _, _| {
                for (name, at) in sm_core::snooze::presets(Local::now()) {
                    let composer = composer.clone();
                    let label = format!("{name}  ·  {}", crate::snooze::shown(at));
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = composer.update(cx, |this, cx| this.send_later(at.timestamp(), window, cx));
                    }));
                }
                let composer = composer.clone();
                menu.separator().item(PopupMenuItem::new(t!("composer.later.pick")).on_click(move |_, window, cx| {
                    let composer = composer.clone();
                    crate::time_dialog::pick(
                        t!("composer.later.title"),
                        t!("composer.later"),
                        window,
                        cx,
                        move |at, window, cx| {
                            let _ = composer.update(cx, |this, cx| this.send_later(at, window, cx));
                        },
                    );
                }))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fits;

    #[test]
    fn suggests_from_the_start_of_a_word() {
        assert!(fits("lena fischer", "lena.fischer@example.com", "fis"));
        assert!(fits("", "sales@northwind.example", "north"));
        assert!(fits("lena fischer", "l@x.com", "lena f"));
        assert!(!fits("sam okafor", "sam.okafor@example.com", "le"));
    }
}
