// What the engine tells, applied to the window.
use crate::*;
use sm_core::t;

impl MailWindow {
    pub(crate) fn apply(&mut self, account: usize, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if event == Event::SignedIn {
            return self.retry(account, cx);
        }
        let Some(status) = self.status.get_mut(account) else { return };
        match event {
            Event::Folders(mut folders) => {
                sm_core::name_folders(&mut folders);
                *status = Status::Ready;
                let selected = self.current().map(|folder| folder.id.clone());
                self.accounts[account].folders = folders;
                self.show_badge(cx);
                self.snooze_waiting(account, window, cx);
                if self.selected.0 == account {
                    match selected.and_then(|id| folder_tree::path(&self.accounts[account].folders, &id)) {
                        Some(path) => self.selected.1 = path,
                        None => match self.resume.take() {
                            Some(place) => {
                                self.resume_list = Some(place.list);
                                self.enter(account, place, cx);
                            }
                            None => self.select((account, vec![folder_tree::inbox(&self.accounts[account])]), cx),
                        },
                    }
                }
            }
            Event::Messages(folder, messages) => {
                let messages = self.without_pending(account, &folder, messages);
                self.announce(account, &folder, &messages, window, cx);
                self.run_rules(account, &folder, &messages, false);
                self.clean_up(account, &folder, &messages);
                let open = account == self.selected.0 && self.current().is_some_and(|open| open.id == folder);
                // Restore list scroll once there's a list.
                if open && let Some(y) = self.resume_list.take() {
                    self.list_scroll.set_offset(point(px(0.), px(y)));
                }
                let key = (account, folder);
                if open
                    && self.query[0].is_empty()
                    && !cx.reduce_motion()
                    && let Some(old) = self.messages.get(&key)
                    && let Some(changes) =
                        list_changes::Changes::between(key.clone(), old, &messages, &self.heights.borrow())
                {
                    self.changes = Some(changes);
                }
                self.close_gone_tabs(account, &key.1, &messages, cx);
                self.messages.insert(key, messages);
            }
            Event::Body(folder, id, body) => {
                // The local store answers again quickly; past a few dozen keep only what is open.
                if self.bodies.len() >= 48 {
                    let (selected, open, tabs) = (self.selected.0, self.message.as_deref(), &self.tabs);
                    self.bodies.retain(|(at, folder, id), _| {
                        *at == selected
                            && (open == Some(id.as_str())
                                || tabs.iter().any(|tab| tab.folder == *folder && tab.id == *id))
                    });
                }
                if let Some(reply) = body.invitation.clone().filter(|text| text.contains("METHOD:REPLY"))
                    && self.replies_taken.insert(reply.clone())
                {
                    self.engine.send(account, Command::TakeReply(reply, self.me(account)));
                }
                self.bodies.insert((account, folder, id), *body);
            }
            Event::Calendar(start, end, calendars, events) => {
                // Calendars and contacts work apart from mail: they may not clear a mail failure.
                if matches!(status, Status::Connecting) {
                    *status = Status::Ready;
                }
                self.calendars.insert(account, calendars);
                self.events.insert((account, start, end), events);
                self.add_birthdays(account);
            }
            Event::EventChanged(result) => {
                if let Err(reason) = result {
                    window
                        .push_notification(Notification::error(t!("notify.calendar.not_changed", reason = reason)), cx);
                }
                // Other weeks are fetched again when shown.
                self.events.retain(|(at, ..), _| *at != account);
                if account == self.selected.0 {
                    self.load(true);
                }
            }
            Event::CalendarFile(result) => {
                let note = match result {
                    Ok(done) => Notification::info(done),
                    Err(reason) => Notification::error(t!("notify.calendar_file.failed", reason = reason)),
                };
                window.push_notification(note, cx);
                self.events.retain(|(at, ..), _| *at != account);
                if account == self.selected.0 {
                    self.load(true);
                }
            }
            Event::Invite(texts) => {
                for text in texts {
                    self.invite(account, text, window, cx);
                }
            }
            Event::Tasks(loaded) => self.tasks_loaded(account, loaded),
            Event::Directory(query, found) => self.directory_found(account, query, found, cx),
            Event::FreeBusy(found) => {
                if let Some(dialog) = self.free_busy_for.take().and_then(|dialog| dialog.upgrade()) {
                    dialog.update(cx, |dialog, cx| dialog.show_busy(found, cx));
                }
            }
            Event::TaskChanged(result) => self.task_changed(account, result, window, cx),
            Event::Notes(loaded) => self.notes_loaded(account, loaded, window, cx),
            Event::Unoffered(module) => self.unoffered(account, module, window, cx),
            Event::NoteChanged(result) => {
                self.note_sending = false;
                self.note_changed(account, result, window, cx)
            }
            Event::FeedChecked(link, result) => self.feed_checked(link, result, cx),
            Event::Standing(text, standing) => self.stands(account, &text, standing),
            Event::Answered(text, answer, result) => self.answered(account, text, answer, result, window, cx),
            Event::ReplyTaken(changed) => {
                if changed {
                    self.events.retain(|(at, ..), _| *at != account);
                    if account == self.selected.0 {
                        self.load(true);
                    }
                }
            }
            Event::DraftSaved(number, result) => self.draft_saved(account, number, result, window, cx),
            Event::FolderChanged(change, result) => self.folder_changed(account, change, result, window, cx),
            Event::Imported(folder, result) => self.imported(account, folder, result, window, cx),
            Event::Found(query, found) => {
                if let Some(search) = self.found.as_mut() {
                    search.found(account, &query, found);
                }
            }
            Event::Searched(folders, query) => {
                if let Some(search) = self.found.as_mut() {
                    search.finished(account, &folders, &query);
                }
            }
            Event::Read(..) | Event::Flagged(..) => {}
            Event::Moved(folder, ids, result) => self.moved(account, folder, ids, result, window, cx),
            Event::Attachment(folder, id, part, file) => {
                self.attachment_ready((account, folder, id, part), file, window, cx)
            }
            Event::Sent(number, result) => self.sent(account, number, result, window, cx),
            Event::ContactsFile(result) => {
                let note = match result {
                    Ok(done) => Notification::info(done),
                    Err(reason) => Notification::error(t!("notify.contacts_file.failed", reason = reason)),
                };
                window.push_notification(note, cx);
                self.engine.send(account, Command::Contacts);
            }
            Event::ContactChanged(result) => {
                if let Err(reason) = result {
                    window
                        .push_notification(Notification::error(t!("notify.contact.not_changed", reason = reason)), cx);
                }
                self.engine.send(account, Command::Contacts);
            }
            Event::Contacts(contacts) => {
                if matches!(status, Status::Connecting) {
                    *status = Status::Ready;
                }
                self.contacts.insert(account, contacts);
                self.photos = people_view::photos(self.contacts.values().flatten());
                self.add_birthdays(account);
            }
            Event::SecretNeeded(reason) => *status = Status::SignIn(reason),
            Event::Browse(url) => {
                *status = Status::Browser;
                cx.open_url(&url);
            }
            Event::SignedIn => {}
            Event::Labelled(_, _, Err(reason)) => {
                window.push_notification(Notification::error(t!("notify.labels.not_changed", reason = reason)), cx);
            }
            Event::Changed | Event::Labelled(_, _, Ok(())) => {
                self.engine.send(account, Command::Refresh);
                let inbox = self.accounts[account].folders.iter().find(|folder| folder.role == Some(FolderRole::Inbox));
                if let Some(inbox) = inbox.map(|inbox| inbox.id.clone()) {
                    self.engine.send(account, Command::Messages(inbox));
                }
            }
            Event::Failed(reason) => *status = Status::Failed(reason),
            Event::Identities(mut found) => {
                // Exchange doesn't say which address it is.
                for identity in found.iter_mut().filter(|identity| identity.address.is_empty()) {
                    identity.address = self.accounts[account].address.clone();
                }
                self.identities.insert(account, found);
            }
            Event::AutoReply(result) => {
                let number = self.auto_replies.get(&account).map_or(1, |(number, _)| number + 1);
                self.auto_replies.insert(account, (number, result));
            }
            Event::Categories(result) => {
                // A list once read stays when it can't be read again.
                if result.is_ok() || !matches!(self.categories.get(&account), Some(Ok(_))) {
                    self.categories.insert(account, result);
                }
            }
            Event::CategorySaved(result) => {
                if result.is_ok() {
                    self.engine.send(account, Command::Categories);
                }
                let number = self.category_saves.get(&account).map_or(1, |(number, _)| number + 1);
                self.category_saves.insert(account, (number, result));
            }
            Event::SignatureSaved(result) => {
                if result.is_ok() {
                    self.engine.send(account, Command::Identities);
                }
                let number = self.signature_saves.get(&account).map_or(1, |(number, _)| number + 1);
                self.signature_saves.insert(account, (number, result));
            }
            Event::Storage(result) => {
                self.storages.insert(account, result);
            }
            Event::SharedMailboxes(result) => {
                let number = self.shared_found.get(&account).map_or(1, |(number, _)| number + 1);
                self.shared_found.insert(account, (number, result));
            }
            Event::Rules(result) => {
                let number = self.rules.get(&account).map_or(1, |(number, _)| number + 1);
                self.rules.insert(account, (number, result));
            }
            Event::RuleChanged(result) => {
                if let Err(reason) = result {
                    window.push_notification(Notification::error(t!("notify.rule.not_saved", reason = reason)), cx);
                }
                self.engine.send(account, Command::Rules);
            }
        }
        cx.notify();
    }
}

impl MailWindow {
    // The contacts' birthdays as a calendar of their own, in every span fetched.
    fn add_birthdays(&mut self, account: usize) {
        use sm_core::birthdays::{self, CALENDAR};
        let contacts = self.contacts.get(&account).map(Vec::as_slice).unwrap_or_default();
        let any = contacts.iter().any(|contact| birthdays::parse(&contact.birthday).is_some());
        if let Some(calendars) = self.calendars.get_mut(&account) {
            calendars.retain(|calendar| calendar.id != CALENDAR);
            if any {
                calendars.push(birthdays::calendar(t!("calendar.birthdays")));
            }
        }
        let title = |name: &str, age: Option<i32>| match age {
            Some(age) => t!("calendar.birthday.age", name = name, age = age),
            None => t!("calendar.birthday", name = name),
        };
        for ((_, start, end), events) in self.events.iter_mut().filter(|((at, ..), _)| *at == account) {
            events.retain(|event| event.calendar != CALENDAR);
            if any {
                events.extend(birthdays::events(contacts, *start, *end, title));
                events.sort_by_key(|event| event.start);
            }
        }
    }
}
