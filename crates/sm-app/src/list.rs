// The message list: what is typed into search, filters, and the rows.
use crate::*;

impl MailWindow {
    pub(crate) fn typed(&mut self, index: usize, query: String, cx: &mut Context<Self>) {
        self.query[index] = query;
        if index == 0 {
            self.typing = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                let _ = this.update(cx, |this, cx| this.search_mail(cx));
            }));
        }
        if index == 2 {
            self.typing = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                let _ = this.update(cx, |this, cx| this.ask_directory(&this.query[2].clone(), cx));
            }));
        }
        self.load(false);
        cx.notify();
    }

    // The list shows a search beyond the open folder.
    pub fn wide(&self) -> bool {
        !self.query[0].is_empty() && self.scope != wide_search::Scope::Folder
    }

    pub(crate) fn search_mail(&mut self, cx: &mut Context<Self>) {
        let (account, query) = (self.selected.0, self.query[0].clone());
        if self.scope != wide_search::Scope::Folder {
            let key = (query.clone(), self.scope);
            if !query.is_empty() && self.found_wide.as_ref().is_none_or(|(searched, _)| *searched != key) {
                self.found_wide = Some((key, HashMap::new()));
                let accounts = match self.scope {
                    wide_search::Scope::All => {
                        (0..self.accounts.len()).filter(|at| self.offers(*at, View::Mail)).collect()
                    }
                    _ => vec![account],
                };
                for at in accounts {
                    let folders = wide_search::folders(&self.accounts[at].folders);
                    self.engine.send(at, Command::SearchFolders(folders, query.clone()));
                }
            }
            cx.notify();
            return;
        }
        if let Some(folder) = self.current().map(|folder| folder.id.clone())
            && !query.is_empty()
            && self.found.as_ref().is_none_or(|(key, _)| *key != (account, folder.clone(), query.clone()))
        {
            self.engine.send(account, Command::Search(folder, query));
        }
        cx.notify();
    }

    // The folder's list or the search's, before the filter.
    pub(crate) fn unfiltered(&self) -> Option<&Vec<MessageSummary>> {
        let key = (self.selected.0, self.current()?.id.clone());
        if self.query[0].is_empty() {
            return self.messages.get(&key);
        }
        let searched = (key.0, key.1, self.query[0].clone());
        self.found.as_ref().filter(|(found, _)| *found == searched).map(|(_, messages)| messages)
    }

    // Conversations only in the newest-first list, as in Outlook.
    pub(crate) fn threaded(&self) -> bool {
        self.settings.conversations && self.settings.sort == Sort::Date && !self.settings.sort_reversed
    }

    pub(crate) fn listed(&self) -> Option<Cow<'_, [MessageSummary]>> {
        let list = self.filtered()?;
        if self.threaded() {
            return Some(Cow::Owned(conversations::grouped(&list)));
        }
        Some(Cow::Owned(list_filter::sorted(list.into_owned(), self.settings.sort, self.settings.sort_reversed)))
    }

    pub(crate) fn filtered(&self) -> Option<Cow<'_, [MessageSummary]>> {
        let all = self.unfiltered()?;
        let account = self.selected.0;
        if self.filter == list_filter::Filter::All {
            return Some(Cow::Borrowed(all));
        }
        let own: Vec<String> = match self.filter {
            list_filter::Filter::ToMe => {
                let senders = self.senders(account).into_iter().filter(|(of, _)| *of == account);
                senders.map(|(_, identity)| identity.address.to_lowercase()).collect()
            }
            _ => Vec::new(),
        };
        // The open message stays while it is read, as Outlook keeps it.
        let keeps = |message: &&MessageSummary| {
            self.message.as_ref() == Some(&message.id) || list_filter::keeps(self.filter, message, &own)
        };
        Some(Cow::Owned(all.iter().filter(keeps).cloned().collect()))
    }

    pub(crate) fn message_list(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self.current();
        let name = folder.map(|folder| folder.name.clone()).unwrap_or_default();
        let messages = self.listed();
        let query = &self.query[0];
        let title = match self.scope {
            _ if self.unified => sm_core::t!("mail.list.all_inboxes"),
            _ if query.is_empty() => name.clone(),
            wide_search::Scope::Folder => sm_core::t!("mail.search.in_folder", query = query, folder = name),
            wide_search::Scope::Account => sm_core::t!("mail.search.in_all_folders", query = query),
            wide_search::Scope::All => sm_core::t!("mail.search.in_all_accounts", query = query),
        };
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let header = h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .gap_1()
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().min_w_0().text_base().font_semibold().truncate().child(title))
            .when(!query.is_empty() && !self.unified, |header| {
                let (mail, scope) = (cx.weak_entity(), self.scope);
                header.child(Button::new("scope").ghost().small().label(scope_name(scope)).dropdown_menu(
                    move |menu, _, _| {
                        wide_search::SCOPES.iter().fold(menu, |menu, &(of, _)| {
                            let mail = mail.clone();
                            menu.item(PopupMenuItem::new(scope_name(of)).checked(of == scope).on_click(
                                move |_, _, cx| {
                                    let _ = mail.update(cx, |mail, cx| {
                                        mail.scope = of;
                                        mail.search_mail(cx);
                                    });
                                },
                            ))
                        })
                    },
                ))
            })
            .when(!self.unified, |header| {
                header.child({
                    let (mail, sort, reversed) = (cx.weak_entity(), self.settings.sort, self.settings.sort_reversed);
                    let sorts = [
                        (Sort::Date, sm_core::t!("mail.sort.date")),
                        (Sort::From, sm_core::t!("mail.sort.from")),
                        (Sort::Subject, sm_core::t!("mail.sort.subject")),
                    ];
                    let button = Button::new("sort")
                        .ghost()
                        .small()
                        .icon(IconName::ChevronsUpDown)
                        .tooltip(sm_core::t!("mail.sort"));
                    let button = match (sort, reversed) {
                        (Sort::Date, false) => button,
                        _ => button.label(
                            sorts.iter().find(|(of, _)| *of == sort).map_or(String::new(), |(_, name)| name.clone()),
                        ),
                    };
                    button.dropdown_menu(move |menu, _, _| {
                        let item = |label: String, checked: bool, change: Box<dyn Fn(&mut Settings)>| {
                            let mail = mail.clone();
                            PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| {
                                let _ = mail.update(cx, |mail, cx| {
                                    mail.change_settings(window, cx, |settings| change(settings))
                                });
                            })
                        };
                        let menu = sorts.iter().fold(menu, |menu, (of, name)| {
                            let of = *of;
                            menu.item(item(
                                name.clone(),
                                of == sort,
                                Box::new(move |settings| (settings.sort, settings.sort_reversed) = (of, false)),
                            ))
                        });
                        let (top, bottom) = match sort {
                            Sort::Date => {
                                (sm_core::t!("mail.sort.newest_first"), sm_core::t!("mail.sort.oldest_first"))
                            }
                            _ => (sm_core::t!("mail.sort.a_first"), sm_core::t!("mail.sort.z_first")),
                        };
                        menu.separator()
                            .item(item(top, !reversed, Box::new(|settings| settings.sort_reversed = false)))
                            .item(item(bottom, reversed, Box::new(|settings| settings.sort_reversed = true)))
                    })
                })
            })
            .child({
                let (mail, chosen, threads) = (cx.weak_entity(), self.filter, self.settings.conversations);
                let button =
                    Button::new("filter").ghost().small().icon(IconName::Funnel).tooltip(sm_core::t!("mail.filter"));
                let button = match chosen {
                    list_filter::Filter::All => button,
                    _ => button.label(list_filter::name(chosen)).selected(true),
                };
                button.dropdown_menu(move |menu, _, _| {
                    let menu = list_filter::FILTERS.iter().fold(menu, |menu, &(filter, _)| {
                        let mail = mail.clone();
                        menu.item(PopupMenuItem::new(list_filter::name(filter)).checked(filter == chosen).on_click(
                            move |_, _, cx| {
                                let _ = mail.update(cx, |mail, cx| {
                                    mail.filter = filter;
                                    cx.notify();
                                });
                            },
                        ))
                    });
                    let mail = mail.clone();
                    let item = PopupMenuItem::new(sm_core::t!("mail.list.conversations")).checked(threads);
                    menu.separator().item(item.on_click(move |_, window, cx| {
                        let _ = mail.update(cx, |mail, cx| {
                            mail.change_settings(window, cx, |settings| settings.conversations = !threads)
                        });
                    }))
                })
            });
        let pane = v_flex().size_full().track_focus(&self.list_focus).key_context("MessageList").child(header);
        if self.unified {
            let rows = self.unified_rows();
            if rows.is_empty() {
                return pane.child(placeholder(IconName::Inbox, sm_core::t!("mail.list.inboxes_empty"), muted));
            }
            return pane.child(self.elsewhere_list(&rows, cx));
        }
        if self.wide() {
            return pane.child(self.wide_results(cx));
        }
        let Some(messages) = messages else {
            let text = match (folder, query.is_empty()) {
                (None, _) => String::new(),
                (_, true) => sm_core::t!("mail.list.loading"),
                (_, false) => sm_core::t!("mail.list.searching"),
            };
            return pane.child(loading("list-loading", IconName::Inbox, text, muted));
        };
        if messages.is_empty() {
            let text = match (query.is_empty(), self.filter) {
                (true, list_filter::Filter::All) => sm_core::t!("mail.list.empty", folder = name),
                (true, list_filter::Filter::Unread) => sm_core::t!("mail.list.empty.unread", folder = name),
                (true, list_filter::Filter::Flagged) => sm_core::t!("mail.list.empty.flagged", folder = name),
                (true, list_filter::Filter::Attachments) => sm_core::t!("mail.list.empty.attachments", folder = name),
                (true, list_filter::Filter::ToMe) => sm_core::t!("mail.list.empty.to_me", folder = name),
                (false, _) => sm_core::t!("mail.list.no_results_in", folder = name),
            };
            return pane.child(placeholder(IconName::Inbox, text, muted));
        }
        let now = chrono::Local::now();
        let moving = self
            .changes
            .as_ref()
            .filter(|changes| {
                query.is_empty() && folder.is_some_and(|open| changes.folder == (self.selected.0, open.id.clone()))
            })
            .and_then(|changes| Some((changes, changes.progress(window)?)));
        let rows = match moving {
            Some((changes, _)) => changes.rows(&messages),
            None => messages.iter().map(|message| (message, Motion::Stays)).collect(),
        };
        let place = |key: String, motion: Motion, element: AnyElement| match moving {
            Some((changes, progress)) => changes.show(key, motion, progress, element),
            None => element,
        };
        let members = match self.threaded() {
            true => conversations::members(&messages),
            false => HashMap::new(),
        };
        let sent = folder.and_then(|open| self.sent_beside(self.selected.0, &open.id));
        let sent_list = sent.as_ref().and_then(|sent| self.messages.get(&(self.selected.0, sent.clone())));
        let mut elsewhere: HashMap<&str, Vec<&MessageSummary>> = HashMap::new();
        for message in
            sent_list.into_iter().flatten().filter(|message| members.contains_key(conversations::key(message)))
        {
            elsewhere.entry(conversations::key(message)).or_default().push(message);
        }
        let thread = |message: &MessageSummary| {
            let key = conversations::key(message);
            let more = elsewhere.get(key).map_or(0, Vec::len);
            members.get(key).filter(|members| members.len() + more > 1)
        };
        // A conversation stays under the heading of its newest message.
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(message, motion)| {
                let newest = thread(message).map_or(message.date, |members| members[0].date);
                let group = match self.settings.sort {
                    Sort::Date => SharedString::from(group_label(dates::group_and_time(newest, now).0)),
                    Sort::From => message.from.clone().into(),
                    Sort::Subject => sm_core::topic(&message.subject).to_string().into(),
                };
                ((group, dates::group_and_time(message.date, now).1), message, motion)
            })
            .collect();
        let (mut list, mut keys) = (v_flex(), Vec::new());
        for group in rows.chunk_by(|a, b| a.0.0 == b.0.0) {
            let name = group[0].0.0.clone();
            // A heading animates with its rows when all do.
            let motion = [Motion::Arrives, Motion::Leaves]
                .into_iter()
                .find(|motion| group.iter().all(|row| row.2 == *motion))
                .unwrap_or(Motion::Stays);
            keys.push(format!("group-{name}"));
            list = list.child(place(format!("group-{name}"), motion, self.group_heading(name.clone(), cx)));
            if self.folded_groups.contains(&name) {
                continue;
            }
            for ((_, time), message, motion) in group {
                let gone = *motion == Motion::Leaves;
                let mut after: Vec<&MessageSummary> = Vec::new();
                let kind = match thread(message) {
                    Some(members) => {
                        let open = self.folded.as_deref() != Some(conversations::key(message))
                            && members.iter().any(|member| {
                                self.message.as_ref() == Some(&member.id) || self.selection.contains(&member.id)
                            });
                        let key = conversations::key(message);
                        let others = elsewhere.get(key).map_or(&[][..], Vec::as_slice);
                        if members[0].id == message.id {
                            let head = Row::Head(members, others.len(), open);
                            let row = self.message_row(message, time.clone(), gone, head, cx);
                            let key = format!("thread-{}", conversations::key(message));
                            keys.push(key.clone());
                            list = list.child(place(key, *motion, row));
                        }
                        if !open {
                            continue;
                        }
                        // Sent replies go between the folder's own by date.
                        if let Some(at) = members.iter().position(|member| member.id == message.id) {
                            let newer = at.checked_sub(1).map_or(i64::MAX, |at| members[at].date);
                            let last = at + 1 == members.len();
                            for other in others.iter().copied() {
                                if other.date > message.date && other.date <= newer {
                                    let row = self.message_row(
                                        other,
                                        dates::group_and_time(other.date, now).1,
                                        false,
                                        Row::Elsewhere {
                                            account: self.selected.0,
                                            folder: sent.as_deref().unwrap_or_default(),
                                            member: true,
                                        },
                                        cx,
                                    );
                                    keys.push(format!("sent-{}", other.id));
                                    list = list.child(row);
                                } else if last && other.date <= message.date {
                                    after.push(other);
                                }
                            }
                        }
                        Row::Member
                    }
                    None => Row::Plain,
                };
                let row = self.message_row(message, time.clone(), gone, kind, cx);
                keys.push(format!("row-{}", message.id));
                list = list.child(place(format!("row-{}", message.id), *motion, row));
                for other in after {
                    let row = self.message_row(
                        other,
                        dates::group_and_time(other.date, now).1,
                        false,
                        Row::Elsewhere {
                            account: self.selected.0,
                            folder: sent.as_deref().unwrap_or_default(),
                            member: true,
                        },
                        cx,
                    );
                    keys.push(format!("sent-{}", other.id));
                    list = list.child(row);
                }
            }
        }
        if let Some(at) = self.scroll_to.take().and_then(|key| keys.iter().position(|shown| *shown == key)) {
            self.list_scroll.scroll_to_item(at);
        }
        let heights = self.heights.clone();
        // Rows are the scroller's own children, so the keys can scroll one into view.
        let scrolled = list
            .on_children_prepainted(move |bounds, _, _| {
                *heights.borrow_mut() =
                    keys.iter().cloned().zip(bounds).map(|(key, bounds)| (key, bounds.size.height)).collect();
            })
            .id("messages")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll);
        pane.child(div().relative().flex_1().min_h_0().child(scrolled).vertical_scrollbar(&self.list_scroll))
    }

    // Every account's results, newest first, each opening in a tab.
    pub(crate) fn wide_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let wanted = (self.query[0].clone(), self.scope);
        let by = self.found_wide.as_ref().filter(|(searched, by)| *searched == wanted && !by.is_empty());
        let Some((_, by)) = by else {
            return placeholder(IconName::Search, sm_core::t!("mail.list.searching"), muted).into_any_element();
        };
        let mut rows: Vec<(usize, &str, &MessageSummary)> = by
            .iter()
            .flat_map(|(account, list)| list.iter().map(move |(folder, message)| (*account, folder.as_str(), message)))
            .collect();
        if rows.is_empty() {
            return placeholder(IconName::Search, sm_core::t!("mail.list.no_results"), muted).into_any_element();
        }
        rows.sort_by_key(|(_, _, message)| std::cmp::Reverse(message.date));
        self.elsewhere_list(&rows, cx)
    }

    pub(crate) fn show_unified(&mut self, cx: &mut Context<Self>) {
        for (at, account) in self.accounts.iter().enumerate().filter(|(at, _)| self.offers(*at, View::Mail)) {
            if let Some(inbox) = folder_tree::with_role(&account.folders, FolderRole::Inbox)
                && !self.messages.contains_key(&(at, inbox.id.clone()))
            {
                self.engine.send(at, Command::Messages(inbox.id.clone()));
            }
        }
        (self.unified, self.view) = (true, View::Mail);
        cx.notify();
    }

    pub(crate) fn leave_unified(&mut self, cx: &mut Context<Self>) {
        self.select(self.selected.clone(), cx);
        cx.notify();
    }

    // Every mail account's Inbox, narrowed by the search box and the filter.
    pub(crate) fn unified_rows(&self) -> Vec<(usize, &str, &MessageSummary)> {
        let own: Vec<String> = self.accounts.iter().map(|account| account.address.to_lowercase()).collect();
        let query = sm_core::search::parse(&self.query[0]);
        let mut rows = Vec::new();
        for (at, account) in self.accounts.iter().enumerate().filter(|(at, _)| self.offers(*at, View::Mail)) {
            let Some(inbox) = folder_tree::with_role(&account.folders, FolderRole::Inbox) else { continue };
            for message in self.messages.get(&(at, inbox.id.clone())).into_iter().flatten() {
                if query.matches(message) && list_filter::keeps(self.filter, message, &own) {
                    rows.push((at, inbox.id.as_str(), message));
                }
            }
        }
        rows.sort_by_key(|(_, _, message)| std::cmp::Reverse(message.date));
        rows
    }

    // Rows of other folders or accounts under date headings, each opening in a tab.
    pub(crate) fn elsewhere_list(&self, rows: &[(usize, &str, &MessageSummary)], cx: &mut Context<Self>) -> AnyElement {
        let now = chrono::Local::now();
        let group = |message: &MessageSummary| dates::group_and_time(message.date, now).0;
        let mut list = v_flex();
        for rows in rows.chunk_by(|a, b| group(a.2) == group(b.2)) {
            let name = SharedString::from(group_label(group(rows[0].2)));
            list = list.child(self.group_heading(name.clone(), cx));
            if self.folded_groups.contains(&name) {
                continue;
            }
            for &(account, folder, message) in rows {
                let time = dates::group_and_time(message.date, now).1;
                let kind = Row::Elsewhere { account, folder, member: false };
                list = list.child(self.message_row(message, time, false, kind, cx));
            }
        }
        div().flex_1().min_h_0().child(list.id("elsewhere").size_full().overflow_y_scroll()).into_any_element()
    }

    // A shaded bar that folds its group away on a click.
    fn group_heading(&self, name: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let open = !self.folded_groups.contains(&name);
        h_flex()
            .id(SharedString::from(format!("group-{name}")))
            .flex_none()
            .h(px(36.))
            .px_3()
            .gap_2()
            .bg(theme.muted)
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .font_bold()
            .cursor_pointer()
            .hover(|style| style.bg(theme.list_hover))
            .child(
                Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .xsmall()
                    .text_color(theme.muted_foreground),
            )
            .child(div().truncate().child(name.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.folded_groups.remove(&name) {
                    this.folded_groups.insert(name.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    // Gone rows are inert.
    pub(crate) fn message_row(
        &self,
        message: &MessageSummary,
        time: String,
        gone: bool,
        kind: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, unread, active, hover, border) =
            (theme.muted_foreground, theme.primary, theme.list_active, theme.list_hover, theme.border);
        let (folder, elsewhere) = match kind {
            Row::Elsewhere { account, folder, .. } => (folder.to_string(), Some(account)),
            _ => (self.current().map(|folder| folder.id.clone()).unwrap_or_default(), None),
        };
        let outside = elsewhere.is_some();
        let picked = !outside && self.selection.contains(&message.id);
        let selected = match self.tab.checked_sub(1).and_then(|at| self.tabs.get(at)) {
            _ if matches!(kind, Row::Head(..)) => false,
            _ if elsewhere.is_some_and(|account| account != self.selected.0) => false,
            Some(tab) => tab.folder == folder && tab.id == message.id,
            None => picked || (!outside && self.selection.is_empty() && self.message.as_ref() == Some(&message.id)),
        };
        let id = message.id.clone();
        let (from, unread_row, flagged_row) = match kind {
            Row::Head(members, _, _) => (
                conversations::senders(members),
                members.iter().any(|member| member.unread),
                members.iter().any(|member| member.flagged),
            ),
            _ => (message.from.clone(), message.unread, message.flagged),
        };
        let indent = if matches!(kind, Row::Member | Row::Elsewhere { member: true, .. }) { 16. } else { 0. };
        // Outlook's: every row's text in the same place, an unread one with a bar at its edge,
        // a semibold sender and a semibold accent subject and time.
        let text = theme.foreground;
        let bar = div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(unread);
        let row_id = match kind {
            Row::Head(..) => format!("thread-{id}"),
            Row::Elsewhere { account, folder, .. } => format!("elsewhere-{account}-{folder}-{id}"),
            _ => format!("message-{id}"),
        };
        let subject = h_flex()
            .gap_1()
            .min_w_0()
            .when_some(
                match kind {
                    Row::Head(members, more, open) => Some((members.len() + more, open)),
                    _ => None,
                },
                |line, (count, open)| {
                    let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
                    line.child(Icon::new(chevron).xsmall().text_color(muted))
                        .child(div().flex_none().text_xs().text_color(muted).child(count.to_string()))
                },
            )
            .when_some(elsewhere, |line, account| {
                let path = folder_tree::path(&self.accounts[account].folders, &folder);
                let name = path.and_then(|path| folder_tree::folder(&self.accounts, &(account, path)));
                let name = name.map(|found| found.name.clone()).unwrap_or_else(|| folder.clone());
                let name = match account == self.selected.0 {
                    true => name,
                    false => format!("{} · {name}", self.accounts[account].name),
                };
                line.child(div().flex_none().text_xs().italic().text_color(muted).child(name))
            })
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .truncate()
                    .map(|subject| match unread_row {
                        true => subject.font_semibold().text_color(unread),
                        false => subject.text_color(if selected { text } else { muted }),
                    })
                    .child(message.subject.clone()),
            )
            .children(message.categories.iter().take(3).map(|name| {
                let color = rgb(sm_core::category_color(name));
                div()
                    .flex_none()
                    .px_1p5()
                    .rounded(px(3.))
                    .text_xs()
                    .bg(Hsla::from(color).opacity(0.15))
                    .text_color(color)
                    .child(name.clone())
            }))
            .when_some(sm_core::checks::one_time_code(&message.subject, &message.preview), |line, code| {
                line.child(
                    Button::new(SharedString::from(format!("code-{id}")))
                        .xsmall()
                        .outline()
                        .icon(IconName::Copy)
                        .label(code.clone())
                        .tooltip(sm_core::t!("mail.code.copy"))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                            window.push_notification(
                                Notification::info(sm_core::t!("mail.code.copied", code = code)),
                                cx,
                            );
                        }),
                )
            });
        let row = v_flex()
            .id(SharedString::from(row_id))
            .relative()
            .pl(px(indent + 16.))
            .pr_4()
            .py(px(match self.settings.density {
                sm_engine::Density::Compact => 4.,
                sm_engine::Density::Normal => 9.,
                sm_engine::Density::Roomy => 14.,
            }))
            .gap(px(if self.settings.density == sm_engine::Density::Compact { 1. } else { 3. }))
            .border_b_1()
            .border_color(border)
            .cursor_pointer()
            .map(|item| if selected { item.bg(active) } else { item.hover(|style| style.bg(hover)) })
            .when(unread_row, |item| item.child(bar))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().text_base().truncate().when(unread_row, |from| from.font_semibold()).child(from))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .when(flagged_row, |row| {
                                row.child(Icon::new(IconName::Flag).xsmall().text_color(theme.danger))
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .map(|time| match unread_row {
                                        true => time.font_semibold().text_color(unread),
                                        false => time.text_color(muted),
                                    })
                                    .child(time),
                            ),
                    ),
            )
            .child(subject);
        if gone {
            return row.into_any_element();
        }
        if let Some(account) = elsewhere {
            let message = message.clone();
            let open = cx.listener(move |this, _: &ClickEvent, _, cx| {
                let unified = this.unified;
                this.switch(account, cx);
                this.unified = unified;
                this.open_tab(folder.clone(), &message, true, cx)
            });
            return row.on_click(open).into_any_element();
        }
        // A picked row brings the other picked ones along.
        let ids = match kind {
            Row::Head(members, _, _) => members.iter().map(|member| member.id.clone()).collect(),
            _ if picked && self.tab == 0 && self.selection.len() > 1 => self.selection.clone(),
            _ => vec![id.clone()],
        };
        let flagged = ids.iter().all(|id| self.unfiltered().into_iter().flatten().any(|m| m.id == *id && m.flagged));
        let dragged = message_tabs::DraggedMessage { folder, message: message.clone(), ids };
        let (clicked, middle, menu) = (dragged.clone(), dragged.clone(), dragged.clone());
        let (mail, dragging) = (cx.weak_entity(), self.dragging.clone());
        let (drag_mail, payload_mail) = (mail.clone(), mail.clone());
        let folding = match kind {
            Row::Head(_, _, true) => Some(conversations::key(message).to_string()),
            _ => None,
        };
        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let plain = !event.modifiers().secondary(cx) && !event.modifiers().shift;
            match event.click_count() {
                1 if plain && folding.is_some() => {
                    this.folded = folding.clone();
                    cx.notify();
                }
                2 if plain => this.open_tab(clicked.folder.clone(), &clicked.message, true, cx),
                _ => this.click_row(id.clone(), event.modifiers(), window, cx),
            }
        }))
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(move |this, _, _, cx| this.open_tab(middle.folder.clone(), &middle.message, false, cx)),
        )
        .on_drag(dragged, move |dragged, _, _, cx| {
            dragging.set(true);
            let (mail, folder, message) = (drag_mail.clone(), dragged.folder.clone(), dragged.message.clone());
            cx.defer(move |cx| _ = mail.update(cx, |this, _| this.keep_source(folder, &message)));
            cx.new(|_| dragged.clone())
        })
        .external_drag_payload(move |dragged: &message_tabs::DraggedMessage, _, cx| {
            let file = payload_mail.upgrade()?.read(cx).kept_source(&dragged.folder, &dragged.message.id)?;
            Some(ExternalDragPayload::Files(FileDragPaths::new([(file, false)])))
        })
        .context_menu(move |popup, window, cx| {
            let (mail, menu) = (mail.clone(), menu.clone());
            let names = mail.upgrade().map(|mail| mail.read(cx).known_categories()).unwrap_or_default();
            let on = menu.message.categories.clone();
            let categories = {
                let (mail, menu) = (mail.clone(), menu.clone());
                move |popup: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                    names.iter().fold(popup, |popup, name| {
                        let (mail, menu, name) = (mail.clone(), menu.clone(), name.clone());
                        let item = PopupMenuItem::new(name.clone()).checked(on.contains(&name));
                        popup.item(item.on_click(move |_, _, cx| {
                            let (folder, ids, name) = (menu.folder.clone(), menu.ids.clone(), name.clone());
                            let _ = mail.update(cx, |this, cx| this.categorize(folder, ids, name, cx));
                        }))
                    })
                }
            };
            let categorizes = mail.upgrade().is_some_and(|mail| !mail.read(cx).labels());
            let item = |label: String, icon: IconName, act: Option<Act>| {
                let (mail, menu) = (mail.clone(), menu.clone());
                PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                    let (folder, ids) = (menu.folder.clone(), menu.ids.clone());
                    let _ = mail.update(cx, |this, cx| match act.clone() {
                        Some(act) => this.act_on(act, folder, ids, window, cx),
                        None => this.flag_on(folder, ids, cx),
                    });
                })
            };
            let single = menu.ids.len() == 1;
            let open =
                PopupMenuItem::new(sm_core::t!("mail.menu.open_tab")).icon(IconName::SquareArrowOutUpRight).on_click({
                    let (mail, menu) = (mail.clone(), menu.clone());
                    move |_, _, cx| {
                        let _ = mail.update(cx, |this, cx| this.open_tab(menu.folder.clone(), &menu.message, true, cx));
                    }
                });
            let open_window =
                PopupMenuItem::new(sm_core::t!("mail.menu.open_window")).icon(IconName::AppWindow).on_click({
                    let (mail, menu) = (mail.clone(), menu.clone());
                    move |_, window, cx| {
                        let (folder, message) = (menu.folder.clone(), menu.message.clone());
                        let _ = mail.update(cx, |this, cx| this.open_window(folder, message, window, cx));
                    }
                });
            let rule = PopupMenuItem::new(sm_core::t!("mail.menu.create_rule")).icon(IconName::ListFilter).on_click({
                let (mail, message) = (mail.clone(), menu.message.clone());
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.rule_from(this.selected.0, &message, window, cx));
                }
            });
            let source = PopupMenuItem::new(sm_core::t!("mail.menu.view_source")).icon(IconName::FileCode).on_click({
                let (mail, menu) = (mail.clone(), menu.clone());
                move |_, window, cx| {
                    let (folder, id) = (menu.folder.clone(), menu.message.id.clone());
                    let _ = mail.update(cx, |this, cx| this.view_source(folder, id, window, cx));
                }
            });
            let save = PopupMenuItem::new(sm_core::t!("mail.menu.save_eml")).icon(IconName::Download).on_click({
                let (mail, menu) = (mail.clone(), menu.clone());
                move |_, window, cx| {
                    let _ =
                        mail.update(cx, |this, cx| this.save_message(menu.folder.clone(), &menu.message, window, cx));
                }
            });
            let print = PopupMenuItem::new(sm_core::t!("mail.menu.print")).icon(IconName::Printer).on_click({
                let (mail, menu) = (mail.clone(), menu.clone());
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.print_message(&menu.folder, &menu.message, window, cx));
                }
            });
            let block = PopupMenuItem::new(sm_core::t!("mail.menu.block_sender")).icon(IconName::Ban).on_click({
                let (mail, message, folder) = (mail.clone(), menu.message.clone(), menu.folder.clone());
                move |_, window, cx| {
                    let _ = mail.update(cx, |this, cx| this.block_sender(&folder, &message, window, cx));
                }
            });
            popup
                .when(single, |popup| popup.item(open).item(open_window).separator())
                .item(item(
                    if flagged { sm_core::t!("mail.menu.unflag") } else { sm_core::t!("mail.menu.flag") },
                    IconName::Flag,
                    None,
                ))
                .item(item(sm_core::t!("mail.menu.archive"), IconName::Archive, Some(Act::Archive)))
                .item(item(sm_core::t!("mail.menu.delete"), IconName::Trash, Some(Act::Delete)))
                .when(categorizes, |popup| {
                    popup.submenu_with_icon(
                        Some(Icon::new(IconName::Tag)),
                        sm_core::t!("mail.menu.categories"),
                        window,
                        cx,
                        categories,
                    )
                })
                .when(single, |popup| popup.separator().item(rule).item(block).item(print).item(save).item(source))
        })
        .into_any_element()
    }

    // The sender, when the account keeps contacts and they aren't one.
    pub(crate) fn unknown_sender(&self, account: usize, body: Option<&MessageBody>) -> Option<Mailbox> {
        let sender = body?.headers.from.first()?.clone();
        let known = self.contacts.get(&account).is_some_and(|contacts| {
            contacts
                .iter()
                .any(|contact| contact.emails.iter().any(|email| email.eq_ignore_ascii_case(&sender.address)))
        });
        (self.offers(account, View::People) && !known && !sender.address.is_empty()).then_some(sender)
    }
}

// `dates::group_and_time` names its groups in English.
fn group_label(group: &str) -> String {
    match group {
        "Today" => sm_core::t!("mail.group.today"),
        "Yesterday" => sm_core::t!("mail.group.yesterday"),
        "Last 7 days" => sm_core::t!("mail.group.last_week"),
        "Older" => sm_core::t!("mail.group.older"),
        other => other.to_string(),
    }
}

fn scope_name(scope: wide_search::Scope) -> String {
    match scope {
        wide_search::Scope::Folder => sm_core::t!("mail.search.scope.folder"),
        wide_search::Scope::Account => sm_core::t!("mail.search.scope.account"),
        wide_search::Scope::All => sm_core::t!("mail.search.scope.all"),
    }
}
