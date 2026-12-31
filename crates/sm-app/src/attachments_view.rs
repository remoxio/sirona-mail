use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use sm_core::{Attachment, MessageSummary};
use sm_engine::Command;

use crate::MailWindow;
use crate::html_view::HtmlHost;
use crate::preview_dialog::AttachmentView;
use crate::ribbon::Look;

// Account, folder, message and attachment id.
pub type AttachmentKey = (usize, String, String, String);

// The mail it is over, its name and the view.
pub type Pane = ((usize, String, String), String, Entity<AttachmentView>);

pub enum Want {
    Open,
    Preview(sm_core::preview::Preview, String, Show),
    // winmail.dat: its files into a folder, which opens.
    Unpack,
    Save(PathBuf),
    // Fetched ahead, so a drag out of the window has a file to give.
    Keep,
}

// Where a click puts the file.
#[derive(Clone, Copy, PartialEq)]
pub enum Show {
    Pane,
    Tab,
    Window,
    External,
}

#[derive(Clone)]
pub struct DraggedAttachment(SharedString);

impl Render for DraggedAttachment {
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
            .child(Icon::new(IconName::Paperclip).small())
            .child(self.0.clone())
    }
}

// Executable types: saved only, never opened.
const RISKY: [&str; 38] = [
    "ade",
    "adp",
    "app",
    "appimage",
    "application",
    "appref-ms",
    "bat",
    "chm",
    "cmd",
    "com",
    "command",
    "cpl",
    "desktop",
    "exe",
    "gadget",
    "hta",
    "inf",
    "ins",
    "isp",
    "jar",
    "js",
    "jse",
    "lnk",
    "msc",
    "msi",
    "msp",
    "pif",
    "ps1",
    "psm1",
    "reg",
    "run",
    "scf",
    "scr",
    "sh",
    "url",
    "vbe",
    "vbs",
    "wsf",
];

// The file saved and opened drops trailing dots and spaces, as Windows does.
fn risky(name: &str) -> bool {
    let extension = Path::new(name.trim().trim_end_matches(['.', ' ']))
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase());
    extension.is_some_and(|extension| RISKY.contains(&extension.as_str()))
}

pub fn size_text(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        1_048_576..1_073_741_824 => format!("{:.1} MB", bytes as f64 / 1_048_576.),
        _ => format!("{:.2} GB", bytes as f64 / 1_073_741_824.),
    }
}

// Spark Commander's file icons, by the file's name; a type's when the name has no extension.
pub fn icon_for(attachment: &Attachment, cx: &App) -> impl IntoElement + use<> {
    let name = match Path::new(&attachment.name).extension() {
        Some(_) => attachment.name.clone(),
        None => format!("file.{}", attachment.mime.rsplit('/').next().unwrap_or_default()),
    };
    img(file_icons::asset(&name, false, cx.theme().is_dark())).size(px(20.)).flex_none()
}

// Plain copy: drop the cache's read-only flag.
fn unpack(file: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let files = sm_core::tnef::files(&bytes).ok_or_else(|| sm_core::t!("attachments.winmail_unreadable"))?;
    let dir = file.with_extension("files");
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for (name, data) in files {
        let name = sm_engine::safe_name(&name);
        let free = (1..).map(|n| dir.join(sm_core::import::numbered(&name, n))).find(|path| !path.exists());
        if let Some(path) = free {
            std::fs::write(&path, data).map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }
    Ok(dir)
}

fn copy_out(from: &Path, to: &Path) -> std::io::Result<()> {
    std::io::copy(&mut std::fs::File::open(from)?, &mut std::fs::File::create(to)?).map(drop)
}

// The message as received, named by its subject.
fn eml(message: &MessageSummary) -> Attachment {
    let untitled = sm_core::t!("attachments.message_file");
    let subject = Some(message.subject.trim()).filter(|subject| !subject.is_empty()).unwrap_or(&untitled);
    Attachment {
        id: sm_core::SOURCE.into(),
        name: format!("{}.eml", sm_engine::safe_name(subject)),
        mime: "message/rfc822".into(),
        size: 0,
    }
}

impl MailWindow {
    pub fn attachment_chips(
        &self,
        key: (usize, String, String),
        attachments: &[Attachment],
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (border, muted, hover, radius) = (theme.border, theme.muted_foreground, theme.secondary, theme.radius);
        let all = (attachments.len() > 1).then(|| {
            let (key, attachments) = (key.clone(), attachments.to_vec());
            crate::ribbon::sized("save-all")
                .ghost()
                .small()
                .icon(IconName::Download)
                .label(sm_core::t!("attachments.save_all"))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.save_all(key.clone(), attachments.clone(), window, cx)),
                )
        });
        h_flex()
            .flex_wrap()
            .gap_2()
            .children(attachments.iter().enumerate().map(|(at, attachment)| {
                let (opened, middle, saved, kept) =
                    (attachment.clone(), attachment.clone(), attachment.clone(), attachment.clone());
                let (open_key, middle_key, save_key) = (key.clone(), key.clone(), key.clone());
                let (menu_key, menu_file, menu_mail) = (key.clone(), attachment.clone(), cx.weak_entity());
                let (more_key, more_file, more_mail) = (key.clone(), attachment.clone(), cx.weak_entity());
                let file_key = (key.0, key.1.clone(), key.2.clone(), attachment.id.clone());
                let (hover_key, mail) = (file_key.clone(), cx.weak_entity());
                h_flex()
                    .id(("attachment", at))
                    .max_w(px(280.))
                    .pl_2()
                    .pr_1()
                    .py_1()
                    .gap_2()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|style| style.bg(hover))
                    .tooltip({
                        let name: SharedString = attachment.name.clone().into();
                        move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_attachment(open_key.clone(), opened.clone(), Show::Pane, window, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.open_attachment(middle_key.clone(), middle.clone(), Show::Tab, window, cx);
                        }),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                        if *hovered && !this.fetched.contains_key(&hover_key) && !this.wanted.contains_key(&hover_key) {
                            this.wanted.insert(hover_key.clone(), Want::Keep);
                            let (account, folder, id, _) = hover_key.clone();
                            this.engine.send(account, Command::Attachment(folder, id, kept.clone()));
                        }
                    }))
                    .on_drag(DraggedAttachment(attachment.name.clone().into()), |dragged, _, _, cx| {
                        cx.new(|_| dragged.clone())
                    })
                    .external_drag_payload(move |_: &DraggedAttachment, _, cx| {
                        let file = mail.upgrade()?.read(cx).fetched.get(&file_key).cloned()?;
                        Some(ExternalDragPayload::Files(FileDragPaths::new([(file, false)])))
                    })
                    .child(icon_for(attachment, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(attachment.name.clone()))
                            .child(div().text_xs().text_color(muted).child(size_text(attachment.size))),
                    )
                    .child(
                        crate::ribbon::sized(("attachment-more", at))
                            .ghost()
                            .small()
                            .icon(IconName::ChevronDown)
                            .tooltip(sm_core::t!("attachments.open_as"))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .dropdown_menu(move |menu, _, _| {
                                open_menu(menu, more_mail.clone(), more_key.clone(), more_file.clone())
                            }),
                    )
                    .child(
                        crate::ribbon::sized(("save-attachment", at))
                            .ghost()
                            .small()
                            .icon(IconName::Download)
                            .tooltip(sm_core::t!("attachments.save"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.save_attachment(save_key.clone(), saved.clone(), window, cx);
                            })),
                    )
                    .context_menu(move |menu, _, _| {
                        open_menu(menu, menu_mail.clone(), menu_key.clone(), menu_file.clone())
                    })
            }))
            .children(all)
    }

    // Into one folder, each under a name not taken there.
    fn save_all(
        &mut self,
        (account, folder, id): (usize, String, String),
        attachments: Vec<Attachment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(sm_core::t!("attachments.save_here").into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut dirs))) = picked.await else { return };
            let Some(dir) = dirs.pop() else { return };
            let _ = this.update(cx, |this, _| {
                let mut taken = Vec::new();
                for attachment in attachments {
                    let name = sm_engine::safe_name(&attachment.name);
                    let free = (1..).map(|n| dir.join(sm_core::import::numbered(&name, n)));
                    let Some(target) = free.into_iter().find(|path| !path.exists() && !taken.contains(path)) else {
                        continue;
                    };
                    taken.push(target.clone());
                    this.wanted
                        .insert((account, folder.clone(), id.clone(), attachment.id.clone()), Want::Save(target));
                    this.engine.send(account, Command::Attachment(folder.clone(), id.clone(), attachment));
                }
            });
        })
        .detach();
    }

    // The system's print dialog on Linux; elsewhere into the browser, which prints it.
    pub fn print_message(
        &mut self,
        folder: &str,
        message: &MessageSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (self.selected.0, folder.to_string(), message.id.clone());
        let (Some(body), Some(dir)) = (self.bodies.get(&key), self.engine.files()) else {
            return window.push_notification(Notification::info(sm_core::t!("print.open_first")), cx);
        };
        if cfg!(target_os = "linux") {
            let remote = self.remote_pictures(&key);
            return crate::printing::print_mail(message, body, remote, dir.to_path_buf(), window, cx);
        }
        use std::hash::BuildHasher;
        let nonce = std::collections::hash_map::RandomState::new().hash_one(message.date);
        let page = sm_core::print::page(message, body, Some(nonce));
        let file = dir.join(format!("print-{nonce:x}.html"));
        let written =
            cx.background_spawn({
                let file = file.clone();
                async move {
                    std::fs::create_dir_all(file.parent().unwrap_or(&file)).and_then(|_| std::fs::write(&file, page))
                }
            });
        cx.spawn_in(window, async move |_, cx| match written.await {
            Ok(()) => {
                let _ = cx.update(|_, cx| cx.open_with_system(&file));
            }
            Err(error) => {
                let problem = sm_core::t!("print.write_failed", reason = error);
                let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
            }
        })
        .detach();
    }

    // The message as received, as an .eml file.
    pub fn save_message(
        &mut self,
        folder: String,
        message: &MessageSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_attachment((self.selected.0, folder, message.id.clone()), eml(message), window, cx);
    }

    // Fetched as a drag starts, so the drop outside the window finds it on disk.
    pub fn keep_source(&mut self, folder: String, message: &MessageSummary) {
        let key = (self.selected.0, folder.clone(), message.id.clone(), sm_core::SOURCE.to_string());
        if !self.fetched.contains_key(&key) && !self.wanted.contains_key(&key) {
            self.wanted.insert(key, Want::Keep);
            self.engine.send(self.selected.0, Command::Attachment(folder, message.id.clone(), eml(message)));
        }
    }

    pub fn kept_source(&self, folder: &str, id: &str) -> Option<PathBuf> {
        self.fetched.get(&(self.selected.0, folder.to_string(), id.to_string(), sm_core::SOURCE.to_string())).cloned()
    }

    // The message as received, opened as text.
    pub fn view_source(&mut self, folder: String, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let source = Attachment {
            id: sm_core::SOURCE.into(),
            name: format!("{}.txt", sm_core::t!("attachments.source_file")),
            mime: "text/plain".into(),
            size: 0,
        };
        self.open_attachment((self.selected.0, folder, id), source, Show::Window, window, cx);
    }

    fn open_attachment(
        &mut self,
        (account, folder, id): (usize, String, String),
        attachment: Attachment,
        show: Show,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if risky(&attachment.name) {
            return self.save_attachment((account, folder, id), attachment, window, cx);
        }
        let preview = crate::viewer::preview(&attachment.name, &attachment.mime);
        let want = match preview {
            _ if sm_core::tnef::is_tnef(&attachment.name, &attachment.mime) => Want::Unpack,
            Some(kind) if show != Show::External => Want::Preview(kind, attachment.name.clone(), show),
            _ => Want::Open,
        };
        self.wanted.insert((account, folder.clone(), id.clone(), attachment.id.clone()), want);
        self.engine.send(account, Command::Attachment(folder, id, attachment));
    }

    fn save_attachment(
        &mut self,
        (account, folder, id): (usize, String, String),
        attachment: Attachment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let picked = cx.prompt_for_new_path(&directory, Some(&attachment.name));
        cx.spawn_in(window, async move |this, cx| {
            let target = match picked.await {
                Ok(Ok(Some(target))) => target,
                Ok(Err(error)) => {
                    let problem = sm_core::t!("attachments.save_dialog_failed", reason = error);
                    let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
                    return;
                }
                _ => return,
            };
            let _ = this.update(cx, |this, _| {
                let key = (account, folder.clone(), id.clone(), attachment.id.clone());
                this.wanted.insert(key, Want::Save(target));
                this.engine.send(account, Command::Attachment(folder, id, attachment));
            });
        })
        .detach();
    }

    // The file over the whole mail, or in a tab: its name and where it opens, then its commands.
    pub fn attachment_frame(
        &self,
        name: String,
        view: Entity<AttachmentView>,
        in_pane: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let file = view.read(cx).file.clone();
        let moved = view.clone();
        let tool = |id: &'static str, icon: IconName, tip: String| {
            crate::ribbon::sized(id).ghost().small().icon(icon).tooltip(tip)
        };
        let download = {
            let (file, name) = (file.clone(), name.clone());
            Look::Bar { icons: true, labels: true }
                .button(
                    crate::ribbon::sized("attachment-download"),
                    IconName::Download,
                    sm_core::t!("attachments.download"),
                )
                .on_click(cx.listener(move |_, _, window, cx| save_copy(file.clone(), &name, window, cx)))
        };
        let print = {
            let file = file.clone();
            Look::Bar { icons: true, labels: true }
                .button(crate::ribbon::sized("attachment-print"), IconName::Printer, sm_core::t!("attachments.print"))
                .on_click(move |_, window, cx| crate::printing::print_file(&file, window, cx))
        };
        let tab = in_pane.then(|| {
            tool("attachment-tab", IconName::PanelTop, sm_core::t!("attachments.open_tab")).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(((_, folder, id), name, _)) = this.attachment_pane.take() {
                        this.open_attachment_tab(folder, id, name, moved.clone(), cx);
                    }
                },
            ))
        });
        let external = tool("attachment-external", IconName::ExternalLink, sm_core::t!("attachments.open_external"))
            .on_click(move |_, _, cx| cx.open_with_system(&file));
        let close = in_pane.then(|| {
            tool("attachment-close", IconName::Close, sm_core::t!("attachments.preview.close")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.attachment_pane = None;
                    cx.notify();
                },
            ))
        });
        let theme = cx.theme();
        let bar = || h_flex().flex_none().gap_1().border_b_1().border_color(theme.border);
        let title = bar()
            // As the mail list's header beside it.
            .h(px(52.))
            .pl_3()
            .pr_2()
            .child(div().flex_1().min_w_0().text_sm().font_semibold().truncate().child(name))
            .children(tab)
            .child(external)
            .children(close);
        let tools = bar().px_2().py_1().bg(theme.title_bar).child(download).child(print);
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(title)
            .child(tools)
            .child(div().flex_1().min_h_0().child(view))
            .into_any_element()
    }

    fn show_attachment(
        &mut self,
        (account, folder, id, _): AttachmentKey,
        file: PathBuf,
        (kind, name, show): (sm_core::preview::Preview, String, Show),
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| AttachmentView::new(file, kind, text, cx));
        match show {
            Show::Tab => self.open_attachment_tab(folder, id, name, view, cx),
            Show::Pane => {
                self.attachment_pane = Some(((account, folder, id), name, view));
                cx.notify();
            }
            _ => crate::preview_dialog::open(name, view, window, cx),
        }
    }

    pub fn attachment_ready(&mut self, key: AttachmentKey, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.fetched.insert(key.clone(), file.clone());
        match self.wanted.remove(&key) {
            Some(Want::Keep) => {}
            Some(Want::Open) => cx.open_with_system(&file),
            Some(Want::Preview(kind, name, show)) => {
                let read = file.clone();
                let text = cx.background_spawn(async move {
                    if kind != sm_core::preview::Preview::Text {
                        return (None, Vec::new());
                    }
                    let bytes = std::fs::read(&read).unwrap_or_default();
                    let events = match sm_core::preview::calendar(&bytes) {
                        true => sm_engine::file_events(&String::from_utf8_lossy(&bytes)),
                        false => Vec::new(),
                    };
                    (Some(sm_core::preview::text(&bytes)), events)
                });
                cx.spawn_in(window, async move |this, cx| {
                    let (text, events) = text.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        let account = key.0;
                        if events.is_empty() {
                            return this.show_attachment(key, file, (kind, name, show), text, window, cx);
                        }
                        let (mail, shown) = (cx.weak_entity(), file.clone());
                        let show_text = move |window: &mut Window, cx: &mut App| {
                            let (key, file, text) = (key.clone(), shown.clone(), text.clone());
                            let what = (kind, name.clone(), show);
                            let _ = mail.update(cx, |this, cx| this.show_attachment(key, file, what, text, window, cx));
                        };
                        this.offer_events(account, events, file, show_text, window, cx);
                    });
                })
                .detach();
            }
            Some(Want::Unpack) => {
                let unpacked = cx.background_spawn(async move { unpack(&file) });
                cx.spawn_in(window, async move |_, cx| {
                    let unpacked = unpacked.await;
                    let _ = cx.update(|window, cx| match unpacked {
                        Ok(dir) => cx.open_with_system(&dir),
                        Err(problem) => window.push_notification(Notification::error(problem), cx),
                    });
                })
                .detach();
            }
            Some(Want::Save(target)) => {
                let copied =
                    cx.background_spawn(async move { copy_out(&file, &target).map_err(|error| (target, error)) });
                cx.spawn_in(window, async move |_, cx| {
                    if let Err((target, error)) = copied.await {
                        let problem = sm_core::t!("attachments.save_failed", file = target.display(), reason = error);
                        let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
                    }
                })
                .detach();
            }
            None => {}
        }
    }
}

fn open_menu(
    menu: PopupMenu,
    mail: WeakEntity<MailWindow>,
    key: (usize, String, String),
    attachment: Attachment,
) -> PopupMenu {
    let item = |label: &str, icon: IconName, show: Show| {
        let (mail, key, attachment) = (mail.clone(), key.clone(), attachment.clone());
        PopupMenuItem::new(sm_core::l10n::tr(label)).icon(icon).on_click(move |_, window, cx| {
            let _ = mail.update(cx, |this, cx| this.open_attachment(key.clone(), attachment.clone(), show, window, cx));
        })
    };
    menu.item(item("attachments.open_preview", IconName::AppWindow, Show::Window))
        .item(item("attachments.open_tab", IconName::PanelTop, Show::Tab))
        .item(item("attachments.open_external", IconName::ExternalLink, Show::External))
}

// A copy of the opened file wherever the user picks.
fn save_copy(file: PathBuf, name: &str, window: &mut Window, cx: &mut Context<MailWindow>) {
    let directory = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let picked = cx.prompt_for_new_path(&directory, Some(name));
    cx.spawn_in(window, async move |_, cx| {
        let Ok(Ok(Some(target))) = picked.await else { return };
        if let Err(error) = std::fs::copy(&file, &target) {
            let problem = sm_core::t!("attachments.save_failed", reason = error);
            let _ = cx.update(|window, cx| window.push_notification(Notification::error(problem), cx));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{risky, size_text};

    #[test]
    fn only_saves_files_that_run_code() {
        assert!(risky("invoice.PDF.exe") && risky("setup.msi") && risky("run.sh") && risky("x.Desktop"));
        assert!(risky("invoice.exe.") && risky("invoice.exe . "));
        assert!(!risky("invoice.pdf") && !risky("exe") && !risky("notes"));
        assert_eq!(
            (size_text(900), size_text(4000), size_text(3_400_000)),
            ("900 B".into(), "4 KB".into(), "3.2 MB".into())
        );
    }
}
