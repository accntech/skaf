//! The UI owns deadlines and revision numbers. Only the worker owns open
//! files. One request and one reply can be outstanding at a time.
use super::*;
use std::sync::mpsc::{self, Receiver, SyncSender};

const OFFLINE: &str = "Cannot reach the recovery worker";
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    OpenCopy,
    ReplaceBlank { document: u64, revision: u64 },
}

#[derive(Debug, Clone)]
pub(crate) struct Slot {
    pub due: Instant,
    pub retry: Option<Instant>,
    pub id: Option<String>,
    pub revision: Option<u64>,
}
impl Default for Slot {
    fn default() -> Self {
        Self { id: None, revision: None, retry: None, due: Instant::now() + INTERVAL }
    }
}
impl Slot {
    fn scheduled(&self, wanted: bool, current: u64, now: Instant) -> Option<Instant> {
        if wanted {
            return (self.revision != Some(current)).then_some(self.due);
        }
        self.id.as_ref().map(|_| self.retry.unwrap_or(now))
    }
    pub(in crate::recovery) fn detach_current(&mut self, revision: u64) -> Option<String> {
        let key = self.id.take()?;
        self.revision = Some(revision);
        Some(key)
    }

    pub fn adopt(&mut self, id: String, revision: u64) {
        *self = Self { id: Some(id), revision: Some(revision), ..Self::default() };
    }
    pub fn apply(&mut self, event: &Applied) {
        match event {
            Applied::Failed { permanent, discard, .. } => {
                self.due = Instant::now() + INTERVAL;
                match (*discard, *permanent) {
                    (true, _) => self.retry = Some(self.due),
                    (false, false) => self.revision = None,
                    _ => (),
                }
            }
            Applied::Discarded(key) if self.id.as_ref() == Some(key) => {
                self.retry = None;
                self.id = None;
            }
            _ => (),
        }
    }
}

pub(crate) struct DocRecovery<'a> {
    pub slot: &'a mut Slot,
    pub doc: &'a Document,
    pub rev: u64,
    pub id: u64,
    pub wants_copy: bool,
    pub path: Option<&'a Path>,
}

pub(crate) enum Applied {
    Nothing,
    Loaded(Box<Snapshot>, Request),
    Discarded(String),
    Failed { document: u64, discard: bool, permanent: bool },
}

enum Task {
    Inspect,
    Prune,
    Read(Request, String),
    Write(u64, Box<Snapshot>),
    Delete(Option<u64>, String),
}
#[derive(Default)]
struct Report {
    items: Vec<RecoveryInfo>,
    retained: usize,
}
pub(crate) struct Event {
    report: Report,
    result: Applied,
    error: Option<String>,
    closed: Option<String>,
}
impl Event {
    fn failure(error: String) -> Self {
        Self { error: Some(error), closed: None, result: Applied::Nothing, report: Report::default() }
    }
}
impl Store {
    fn execute(&mut self, task: Task) -> Event {
        let mut closed = None;
        let mut failure = None;
        let outcome = match task {
            Task::Inspect => self.scan().map(|_| Applied::Nothing),
            Task::Prune => self.reclaim_retained_backups().map(|_| Applied::Nothing),
            Task::Read(request, key) => self.load(&key).map(|record| Applied::Loaded(Box::new(record), request)),
            Task::Write(document, data) => self.save(*data).map(|_| Applied::Nothing).map_err(|issue| {
                failure = Some(Applied::Failed { document, permanent: issue.permanent, discard: false });
                issue.message
            }),
            Task::Delete(source, key) => {
                closed = Some(key.clone());
                failure = source.map(|document| Applied::Failed { document, discard: true, permanent: false });
                self.discard(&key).map(|_| Applied::Discarded(key))
            }
        };
        let (items, retained) = self.inventory_and_retained();
        let report = Report { items, retained };
        let (result, error) = match outcome {
            Ok(event) => (event, None),
            Err(message) => (failure.unwrap_or(Applied::Nothing), Some(message)),
        };
        Event { report, result, error, closed }
    }
}

fn serve(path: PathBuf, inbox: Receiver<Task>, outbox: SyncSender<Event>, notify: Arc<dyn Fn() + Send + Sync>) {
    let mut store = match Store::new(path) {
        Ok(initial) => initial,
        Err(error) => {
            if outbox.send(Event::failure(error)).is_ok() {
                notify()
            }
            return;
        }
    };
    for action in std::iter::once(Task::Inspect).chain(inbox) {
        if outbox.send(store.execute(action)).is_err() {
            break;
        }
        notify();
    }
}
pub(crate) struct Recovery {
    root: PathBuf,
    sender: Option<SyncSender<Task>>,
    replies: Receiver<Event>,
    closing_ids: Vec<(String, bool)>,
    pub(super) refresh_pending: bool,
    pub busy: bool,
    pub ready: bool,
    pub error: Option<String>,
    pub held: Option<(Box<Snapshot>, Request)>,
    pub retained_backup_count: usize,
    pub documents: Vec<RecoveryInfo>,
}
impl Recovery {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn start(root: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let (requests, inbox) = mpsc::sync_channel(1);
        let (outbox, replies) = mpsc::sync_channel(1);
        let path = root.clone();
        std::thread::Builder::new().name("skaf-docs-recovery".into()).spawn(move || serve(path, inbox, outbox, wake)).map_err(describe)?;
        Ok(Self {
            root,
            sender: Some(requests),
            replies,
            closing_ids: vec![],
            refresh_pending: false,
            busy: true,
            ready: false,
            error: None,
            held: None,
            retained_backup_count: 0,
            documents: vec![],
        })
    }
    fn idle(&self) -> bool {
        self.ready && self.sender.is_some() && !self.busy
    }
    fn send(&mut self, task: Task) -> Result<(), String> {
        let sender = self.sender.as_ref().ok_or(OFFLINE)?;
        if self.busy {
            return Err("Wait for the current recovery to finish and try again".into());
        }
        sender.try_send(task).map_err(describe)?;
        self.error = None;
        self.busy = true;
        Ok(())
    }
    pub fn receive(&mut self, block: bool) -> Option<Event> {
        let result = match (block, self.busy) {
            (true, false) => return None,
            (true, true) => self.replies.recv().ok(),
            _ => match self.replies.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                other => other.ok(),
            },
        };
        self.busy = false;
        let Some(mut event) = result else {
            self.sender = None;
            self.error.get_or_insert_with(|| OFFLINE.to_string());
            return None;
        };
        self.documents = std::mem::take(&mut event.report.items);
        self.retained_backup_count = event.report.retained;
        self.ready = true;
        Some(event)
    }
    pub fn apply(&mut self, event: Event) -> Applied {
        if let Some(id) = event.closed {
            self.closing_ids.retain(|row| row.0 != id);
        }
        if let Some(message) = event.error {
            self.error = Some(message);
        }
        event.result
    }
    pub fn close(&mut self, key: String) {
        if !self.closing().any(|id| id == key) {
            self.closing_ids.push((key, false));
        }
    }
    pub fn closing(&self) -> impl Iterator<Item = &str> {
        self.closing_ids.iter().map(|record| record.0.as_str())
    }
    pub fn take_closed(&mut self) -> Vec<String> {
        let mut batch = Vec::new();
        for (key, sent) in &mut self.closing_ids {
            if !std::mem::replace(sent, true) {
                batch.push(key.clone());
            }
        }
        batch
    }
    pub fn discard_now(&mut self, id: &str, owner: Option<u64>) -> Result<Event, String> {
        self.send(Task::Delete(owner, id.into()))?;
        self.receive(true).ok_or_else(|| OFFLINE.into())
    }
    fn known(&self, id: &str) -> Result<String, String> {
        self.documents.iter().find(|item| item.id == id).map(|item| item.id.clone()).ok_or_else(|| "no such recovery copy".into())
    }
    pub fn restore(&mut self, id: &str, request: Request) -> Result<(), String> {
        let key = self.known(id)?;
        if self.held.is_some() {
            return Err("A restored copy is already waiting for a document".into());
        }
        self.send(Task::Read(request, key))
    }
    pub fn discard(&mut self, id: &str) -> Result<(), String> {
        self.send(Task::Delete(None, self.known(id)?))
    }
    pub fn refresh(&mut self) -> Result<(), String> {
        self.send(Task::Inspect)?;
        self.refresh_pending = false;
        Ok(())
    }
    pub fn request_refresh(&mut self) {
        if self.sender.is_none() {
            return;
        }
        if !self.idle() || self.refresh().is_err() {
            self.refresh_pending = true;
        }
    }
    pub fn reclaim_retained_backups(&mut self) -> Result<(), String> {
        self.send(Task::Prune)
    }
    pub fn wait<'a>(&self, docs: impl Iterator<Item = (bool, u64, &'a Slot)>) -> Option<Duration> {
        if !self.idle() {
            return None;
        }
        if self.refresh_pending || self.closing_ids.iter().any(|row| !row.1) || matches!(self.held.as_ref(), Some((_, Request::OpenCopy))) {
            return Some(POLL);
        }
        let now = Instant::now();
        let deadline = docs.filter_map(|(wanted, rev, slot)| slot.scheduled(wanted, rev, now)).min()?;
        Some(deadline.saturating_duration_since(now).max(POLL))
    }
    pub fn tick<'a>(&mut self, mut docs: impl Iterator<Item = DocRecovery<'a>>, now: Instant) -> Result<(), String> {
        if !self.idle() {
            return Ok(());
        }
        if self.refresh_pending {
            return self.refresh();
        }
        if let Some(index) = self.closing_ids.iter().position(|row| !row.1) {
            self.send(Task::Delete(None, self.closing_ids[index].0.clone()))?;
            self.closing_ids[index].1 = true;
            return Ok(());
        }
        let Some(next) = docs.find(|item| item.slot.scheduled(item.wants_copy, item.rev, now).is_some_and(|due| due <= now)) else { return Ok(()) };
        if !next.wants_copy {
            let key = next.slot.id.clone().ok_or("missing recovery record id")?;
            return self.send(Task::Delete(Some(next.id), key));
        }
        let key = next.slot.id.clone().map_or_else(new_id, Ok)?;
        let name = next.path.and_then(Path::file_name).map_or_else(|| String::from("Untitled draft"), |os| os.to_string_lossy().into_owned());
        let info = RecoveryInfo { id: key.clone(), saved_at: crate::cmd::now_iso(), name };
        let copy = Snapshot::new(info, next.doc.clone());
        self.send(Task::Write(next.id, Box::new(copy)))?;
        next.slot.adopt(key, next.rev);
        next.slot.due = now + INTERVAL;
        Ok(())
    }
}
