// The app's commands and the menus they sit in: the menu bar, the ribbon and the toolbar draw from here.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    NewMail,
    NewEvent,
    NewContact,
    NewTask,
    NewNote,
    CloseTab,
    Settings,
    Quit,
    Find,
    SelectAll,
    ShowMail,
    ShowCalendar,
    ShowContacts,
    ShowTasks,
    ShowNotes,
    FolderPane,
    CollapseRibbon,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Reply,
    ReplyAll,
    Forward,
    Delete,
    Archive,
    Junk,
    ReadUnread,
    Flag,
    Summarize,
    Translate,
    NewFolder,
    RenameFolder,
    DeleteFolder,
    MarkAllRead,
    EmptyFolder,
    ImportMail,
    NextMail,
    PreviousMail,
    NextTab,
    PreviousTab,
    Today,
    Back,
    Ahead,
    SendReceive,
    Accounts,
    AccountSettings,
    AddAccount,
    Rules,
    Shortcuts,
    About,
}

use Command::*;

// None is a separator.
pub type Items = &'static [Option<Command>];

pub const MENUS: [(&str, Items); 8] = [
    (
        "menu.file",
        &[
            Some(NewMail),
            Some(NewEvent),
            Some(NewContact),
            Some(NewTask),
            Some(NewNote),
            None,
            Some(CloseTab),
            None,
            Some(Settings),
            None,
            Some(Quit),
        ],
    ),
    ("menu.edit", &[Some(Find), Some(SelectAll)]),
    (
        "menu.view",
        &[
            Some(ShowMail),
            Some(ShowCalendar),
            Some(ShowContacts),
            Some(ShowTasks),
            Some(ShowNotes),
            None,
            Some(FolderPane),
            Some(CollapseRibbon),
            None,
            Some(ZoomIn),
            Some(ZoomOut),
            Some(ZoomReset),
        ],
    ),
    (
        "menu.message",
        &[
            Some(Reply),
            Some(ReplyAll),
            Some(Forward),
            None,
            Some(Delete),
            Some(Archive),
            Some(Junk),
            None,
            Some(ReadUnread),
            Some(Flag),
            None,
            Some(Summarize),
            Some(Translate),
        ],
    ),
    (
        "menu.folder",
        &[
            Some(NewFolder),
            Some(RenameFolder),
            Some(DeleteFolder),
            None,
            Some(MarkAllRead),
            Some(EmptyFolder),
            None,
            Some(ImportMail),
        ],
    ),
    (
        "menu.go",
        &[
            Some(NextMail),
            Some(PreviousMail),
            None,
            Some(NextTab),
            Some(PreviousTab),
            None,
            Some(Today),
            Some(Back),
            Some(Ahead),
        ],
    ),
    (
        "menu.tools",
        &[Some(SendReceive), None, Some(Accounts), Some(AddAccount), Some(AccountSettings), None, Some(Rules)],
    ),
    ("menu.help", &[Some(Shortcuts), Some(About)]),
];

// The ribbon's tabs after Home, which holds the open module's own buttons.
pub type Group = (&'static str, &'static [Command]);

pub const RIBBON: [(&str, &[Group]); 4] = [
    (
        "menu.folder",
        &[
            ("ribbon.new", &[NewFolder]),
            ("ribbon.actions", &[RenameFolder, DeleteFolder]),
            ("ribbon.clean_up", &[MarkAllRead, EmptyFolder]),
            ("ribbon.import", &[ImportMail]),
        ],
    ),
    ("menu.view", &[("ribbon.zoom", &[ZoomIn, ZoomOut, ZoomReset])]),
    (
        "menu.tools",
        &[
            ("ribbon.send_receive", &[SendReceive]),
            ("ribbon.accounts", &[Accounts, AddAccount, AccountSettings]),
            ("ribbon.mail", &[Rules]),
            ("ribbon.options", &[Settings]),
        ],
    ),
    ("menu.help", &[("menu.help", &[Shortcuts, About])]),
];

// Kept by macOS's application menu, not in the app's own.
pub const APP_MENU: [Command; 4] = [About, Settings, Shortcuts, Quit];

pub fn label(command: Command) -> String {
    match command {
        NewMail => crate::t!("command.new_mail"),
        NewEvent => crate::t!("command.new_event"),
        NewContact => crate::t!("command.new_contact"),
        NewTask => crate::t!("command.new_task"),
        NewNote => crate::t!("command.new_note"),
        CloseTab => crate::t!("command.close_tab"),
        Settings => crate::t!("command.settings"),
        Quit => crate::t!("command.quit"),
        Find => crate::t!("command.find"),
        SelectAll => crate::t!("command.select_all"),
        ShowMail => crate::t!("app.view.mail"),
        ShowCalendar => crate::t!("app.view.calendar"),
        ShowContacts => crate::t!("app.view.contacts"),
        ShowTasks => crate::t!("app.view.tasks"),
        ShowNotes => crate::t!("app.view.notes"),
        FolderPane => crate::t!("command.side_pane"),
        CollapseRibbon => crate::t!("command.collapse_ribbon"),
        ZoomIn => crate::t!("viewer.zoom.in"),
        ZoomOut => crate::t!("viewer.zoom.out"),
        ZoomReset => crate::t!("command.zoom_reset"),
        Reply => crate::t!("toolbar.reply"),
        ReplyAll => crate::t!("toolbar.reply_all"),
        Forward => crate::t!("toolbar.forward_mail"),
        Delete => crate::t!("toolbar.delete"),
        Archive => crate::t!("toolbar.archive"),
        Junk => crate::t!("toolbar.report_junk"),
        ReadUnread => crate::t!("toolbar.read_unread"),
        Flag => crate::t!("toolbar.flag"),
        Summarize => crate::t!("command.summarize"),
        Translate => crate::t!("command.translate"),
        NewFolder => crate::t!("command.new_folder"),
        RenameFolder => crate::t!("command.rename_folder"),
        DeleteFolder => crate::t!("command.delete_folder"),
        MarkAllRead => crate::t!("command.mark_all_read"),
        EmptyFolder => crate::t!("command.empty_folder"),
        ImportMail => crate::t!("command.import_mail"),
        SendReceive => crate::t!("command.send_receive"),
        NextMail => crate::t!("command.next_mail"),
        PreviousMail => crate::t!("command.previous_mail"),
        NextTab => crate::t!("command.next_tab"),
        PreviousTab => crate::t!("command.previous_tab"),
        Today => crate::t!("toolbar.today"),
        Back => crate::t!("command.back"),
        Ahead => crate::t!("command.ahead"),
        Accounts => crate::t!("rail.menu.accounts"),
        AddAccount => crate::t!("rail.menu.add_account"),
        AccountSettings => crate::t!("rail.menu.account_settings"),
        Rules => crate::t!("rail.menu.rules"),
        Shortcuts => crate::t!("rail.menu.shortcuts"),
        About => crate::t!("rail.menu.about"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_each_command_once() {
        let mut seen: Vec<Command> = MENUS.iter().flat_map(|(_, items)| items.iter().flatten().copied()).collect();
        let all = seen.len();
        seen.sort_by_key(|command| *command as usize);
        seen.dedup();
        assert_eq!(seen.len(), all);
        assert_eq!(all, About as usize + 1);
    }
}
