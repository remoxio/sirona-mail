// Folders made, renamed, moved, deleted and emptied from the folder pane.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, responses};
use sm_core::commands::Command as Do;
use sm_core::{Folder, FolderChange, FolderRole};
use sm_engine::Command;

use crate::{MailWindow, account_dialog, folder_tree};

// A folder being dragged onto another, or onto the FOLDERS heading for the top.
#[derive(Clone)]
pub struct DraggedFolder {
    pub account: usize,
    pub id: String,
    pub name: String,
}

impl Render for DraggedFolder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_2()
            .px_3()
            .py_1p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_md()
            .text_sm()
            .child(Icon::new(IconName::Folder).small())
            .child(self.name.clone())
    }
}

// The server's own folders keep their place and name.
pub fn own_folder(folder: &Folder) -> bool {
    folder.role.is_none()
}

fn holds(folder: &Folder, id: &str) -> bool {
    folder.id == id || folder.children.iter().any(|child| holds(child, id))
}

type Run = Box<dyn Fn(&mut MailWindow, &mut Window, &mut Context<MailWindow>)>;

#[derive(Clone)]
enum Naming {
    New(Option<String>),
    Rename(String),
}

impl MailWindow {
    pub fn folder_menu(account: usize, folder: &Folder, menu: PopupMenu, mail: WeakEntity<Self>) -> PopupMenu {
        let item = |label: String, icon: IconName, run: Run| {
            let mail = mail.clone();
            PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                let _ = mail.update(cx, |mail, cx| run(mail, window, cx));
            })
        };
        let (id, name) = (folder.id.clone(), folder.name.clone());
        let mut menu = menu.item(item(sm_core::t!("folder.menu.new"), IconName::FolderPlus, {
            let id = id.clone();
            Box::new(move |mail, window, cx| {
                mail.ask_folder_name(account, Naming::New(Some(id.clone())), String::new(), window, cx)
            })
        }));
        if own_folder(folder) {
            let (rename, delete) = ((id.clone(), name.clone()), (id.clone(), name.clone()));
            menu = menu
                .item(item(
                    sm_core::t!("folder.menu.rename"),
                    IconName::Pencil,
                    Box::new(move |mail, window, cx| {
                        mail.ask_folder_name(account, Naming::Rename(rename.0.clone()), rename.1.clone(), window, cx)
                    }),
                ))
                .item(item(
                    sm_core::t!("folder.menu.delete"),
                    IconName::Trash,
                    Box::new(move |mail, window, cx| mail.ask_delete_folder(account, &delete.0, &delete.1, window, cx)),
                ));
        }
        menu = menu.item(item(sm_core::t!("folder.menu.import"), IconName::FileInput, {
            let id = id.clone();
            Box::new(move |mail, window, cx| mail.import_into(account, id.clone(), window, cx))
        }));
        if matches!(folder.role, Some(FolderRole::Trash | FolderRole::Junk)) {
            menu = menu.separator().item(item(
                sm_core::t!("folder.menu.empty"),
                IconName::Trash,
                Box::new(move |mail, window, cx| mail.ask_empty_folder(account, &id, &name, window, cx)),
            ));
        }
        menu
    }

    // .eml files or mbox files, put into the folder as read.
    fn import_into(&mut self, account: usize, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(sm_core::t!("folder.import.button").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(files))) = picked.await {
                let _ = this.update(cx, |this, _| this.engine.send(account, Command::Import(folder, files)));
            }
        })
        .detach();
    }

    pub fn imported(
        &mut self,
        account: usize,
        folder: String,
        result: Result<usize, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = match result {
            Ok(count) => Notification::info(sm_core::t!("folder.import.done", count = count)),
            Err(reason) => Notification::error(sm_core::t!("folder.import.failed", reason = reason)),
        };
        window.push_notification(note, cx);
        self.engine.send(account, Command::Messages(folder));
        self.engine.send(account, Command::Refresh);
    }

    // The menu bar's and the ribbon's Folder commands, on the open folder.
    pub(crate) fn on_open_folder(&mut self, command: Do, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.selected.0;
        let Some((id, name)) = self.current().map(|folder| (folder.id.clone(), folder.name.clone())) else {
            return;
        };
        match command {
            Do::NewFolder => self.ask_folder_name(account, Naming::New(Some(id)), String::new(), window, cx),
            Do::RenameFolder => self.ask_folder_name(account, Naming::Rename(id), name, window, cx),
            Do::DeleteFolder => self.ask_delete_folder(account, &id, &name, window, cx),
            Do::EmptyFolder => self.ask_empty_folder(account, &id, &name, window, cx),
            Do::ImportMail => self.import_into(account, id, window, cx),
            Do::MarkAllRead => {
                // shortcut: only the loaded messages, as no backend marks a whole folder yet; a command when one does.
                let unread: Vec<String> = self
                    .messages
                    .get(&(account, id.clone()))
                    .into_iter()
                    .flatten()
                    .filter(|message| message.unread)
                    .map(|message| message.id.clone())
                    .collect();
                for message in unread {
                    self.set_read(&id, &message, true, cx);
                }
            }
            _ => {}
        }
    }

    pub fn new_top_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_folder_name(self.selected.0, Naming::New(None), String::new(), window, cx);
    }

    fn ask_folder_name(
        &mut self,
        account: usize,
        naming: Naming,
        name: String,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mail, address) = (cx.weak_entity(), self.address(account));
        let title = if matches!(naming, Naming::New(_)) {
            sm_core::t!("folder.new.title")
        } else {
            sm_core::t!("folder.rename.title")
        };
        let build = move |_, window: &mut Window, cx: &mut App| {
            cx.new(|cx| FolderDialog::new(mail, address, naming, name, window, cx))
        };
        let save = |view: &Entity<FolderDialog>, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.save(window, cx));
            false
        };
        dialog_window::show(title, size(px(400.), px(150.)), parent, cx, build, save);
    }

    // Into Trash, as Outlook and Thunderbird do; only from Trash, or on Gmail where mail stays in All Mail, for good.
    fn ask_delete_folder(&mut self, account: usize, id: &str, name: &str, parent: &mut Window, cx: &mut Context<Self>) {
        let folders = &self.accounts[account].folders;
        let trash = folder_tree::with_role(folders, FolderRole::Trash).filter(|trash| !holds(trash, id));
        let gmail = self.configs.get(account).is_some_and(account_dialog::gmail);
        let (title, text, change) = match trash.filter(|_| !gmail) {
            Some(trash) => (
                sm_core::t!("folder.delete.to_trash.title", folder = name, trash = trash.name),
                sm_core::t!("folder.delete.to_trash.text", trash = trash.name),
                FolderChange::Move { id: id.into(), parent: Some(trash.id.clone()) },
            ),
            None if gmail => (
                sm_core::t!("folder.delete.label.title", label = name),
                sm_core::t!("folder.delete.label.text"),
                FolderChange::Delete { id: id.into() },
            ),
            None => (
                sm_core::t!("folder.delete.title", folder = name),
                sm_core::t!("folder.delete.text"),
                FolderChange::Delete { id: id.into() },
            ),
        };
        let (mail, address) = (cx.weak_entity(), self.address(account));
        dialog_window::question(title, text, sm_core::t!("folder.delete.button"), true, parent, cx, move |_, cx| {
            let change = change.clone();
            let _ = mail.update(cx, |mail, _| mail.send_to(&address, Command::ChangeFolder(change)));
        });
    }

    pub fn ask_empty_folder(
        &mut self,
        account: usize,
        id: &str,
        name: &str,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mail, id, address) = (cx.weak_entity(), id.to_string(), self.address(account));
        let title = sm_core::t!("folder.empty.title", folder = name);
        let text = sm_core::t!("folder.empty.text");
        dialog_window::question(title, text, sm_core::t!("folder.empty.button"), true, parent, cx, move |_, cx| {
            let change = FolderChange::Empty { id: id.clone() };
            let _ = mail.update(cx, |mail, _| mail.send_to(&address, Command::ChangeFolder(change)));
        });
    }

    pub fn drop_folder(&mut self, dragged: &DraggedFolder, onto: Option<&Folder>, cx: &mut Context<Self>) {
        let folders = &self.accounts[dragged.account].folders;
        let Some(moved) = folder_tree::path(folders, &dragged.id)
            .and_then(|path| folder_tree::folder(&self.accounts, &(dragged.account, path)).cloned())
        else {
            return;
        };
        // Not into itself or a folder in it.
        if onto.is_some_and(|onto| holds(&moved, &onto.id)) || dragged.account != self.selected.0 {
            return;
        }
        let change = FolderChange::Move { id: dragged.id.clone(), parent: onto.map(|onto| onto.id.clone()) };
        self.engine.send(dragged.account, Command::ChangeFolder(change));
        cx.notify();
    }

    pub fn folder_changed(
        &mut self,
        account: usize,
        change: FolderChange,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(reason) = result {
            let text = match change {
                FolderChange::Create { .. } => sm_core::t!("folder.failed.create", reason = reason),
                FolderChange::Rename { .. } => sm_core::t!("folder.failed.rename", reason = reason),
                FolderChange::Move { .. } => sm_core::t!("folder.failed.move", reason = reason),
                FolderChange::Delete { .. } => sm_core::t!("folder.failed.delete", reason = reason),
                FolderChange::Empty { .. } => sm_core::t!("folder.failed.empty", reason = reason),
            };
            window.push_notification(Notification::error(text), cx);
        }
        self.engine.send(account, Command::Refresh);
        if let FolderChange::Empty { id } = change {
            if self.storages.contains_key(&account) {
                self.ask_storage(account);
            }
            self.engine.send(account, Command::Messages(id));
        }
    }
}

struct FolderDialog {
    mail: WeakEntity<MailWindow>,
    address: String,
    naming: Naming,
    name: Entity<InputState>,
    problem: Option<SharedString>,
    _enter: gpui_kit::Subscription,
}

impl FolderDialog {
    fn new(
        mail: WeakEntity<MailWindow>,
        address: String,
        naming: Naming,
        before: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(sm_core::t!("folder.name.placeholder")).default_value(before)
        });
        name.update(cx, |input, cx| input.focus(window, cx));
        let _enter = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save(window, cx);
            }
        });
        Self { mail, address, naming, name, problem: None, _enter }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.problem = Some(sm_core::t!("folder.name.missing").into());
            return cx.notify();
        }
        let change = match self.naming.clone() {
            Naming::New(parent) => FolderChange::Create { parent, name },
            Naming::Rename(id) => FolderChange::Rename { id, name },
        };
        let _ = self.mail.update(cx, |mail, _| mail.send_to(&self.address, Command::ChangeFolder(change)));
        dialog_window::close(window, cx);
    }
}

impl Render for FolderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .text_sm()
            .child(Input::new(&self.name))
            .children(self.problem.clone().map(|problem| div().text_color(danger).child(problem)))
            .child(div().flex_1())
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        crate::ribbon::sized("folder-save")
                            .primary()
                            .label(sm_core::t!("folder.save"))
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
                    (
                        Role::Dismiss,
                        crate::ribbon::sized("folder-cancel")
                            .outline()
                            .label(sm_core::t!("folder.cancel"))
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
