// Mail searches: what is kept here at once, then the server's answers, on a connection of their own.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sm_core::wide_search::Found;
use sm_core::{Error, MailBackend};
use tokio::sync::mpsc::UnboundedSender;

use crate::{Command, Event, Input, LIMIT, Shared, Worker, logged, misrouted};

// The server is asked once typing rests this long.
const REST: Duration = Duration::from_millis(300);

// The search wanted last; older ones are dropped.
pub(crate) type Wanted = Arc<Mutex<Option<Command>>>;

fn wants(wanted: &Wanted, command: &Command) -> bool {
    wanted.lock().unwrap().as_ref() == Some(command)
}

pub(crate) struct Searches<B> {
    pub backend: B,
    pub wanted: Wanted,
    pub shared: Shared,
}

pub(crate) async fn begin(command: Command, wanted: Wanted, shared: Shared, queue: UnboundedSender<Input>) {
    *wanted.lock().unwrap() = Some(command.clone());
    if let Some((store, address)) = shared.store.clone() {
        let (command, wanted) = (command.clone(), wanted.clone());
        let looking = tokio::task::spawn_blocking(move || {
            let Command::Search(folders, query) = &command else { return None };
            // Overtaken while it waited for its turn.
            if !wants(&wanted, &command) {
                return None;
            }
            let found = logged(store.search(&address, folders, &sm_core::search::parse(query)))?;
            Some(Event::Found(query.clone(), found))
        });
        if let Ok(Some(event)) = looking.await {
            let _ = shared.events.send((shared.account, event));
        }
    }
    tokio::time::sleep(REST).await;
    if wants(&wanted, &command) {
        let _ = queue.send(Input::Run(Box::new(command)));
    }
}

impl<B: MailBackend + 'static> Worker for Searches<B> {
    fn set_secret(&mut self, secret: String) {
        self.backend.set_secret(secret);
    }

    async fn execute(&mut self, command: Command) -> sm_core::Result<Event> {
        let Command::Search(folders, query) = &command else { return Err(misrouted(command)) };
        let done = Event::Searched(folders.clone(), query.clone());
        let words = sm_core::search::parse(query);
        let (wanted, shared) = (&self.wanted, &self.shared);
        let mut answered = |mut found: Found| {
            let wanted = wants(wanted, &command);
            if wanted {
                found.iter_mut().for_each(|(_, list)| list.retain(|message| words.keeps(message)));
                let _ = shared.events.send((shared.account, Event::Found(query.clone(), found)));
            }
            wanted
        };
        if !wants(wanted, &command) {
            return Ok(done);
        }
        let result = self.backend.search_folders(folders, query, LIMIT, &mut answered).await;
        // A sign-in is tried again; any other failure ends the search.
        if matches!(&result, Err(error) if !matches!(error, Error::Auth(_))) {
            let _ = self.shared.events.send((self.shared.account, done.clone()));
        }
        result.map(|()| done)
    }
}
