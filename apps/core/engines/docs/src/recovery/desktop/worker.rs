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

pub(crate) enum BlankTarget {
    Parked,
    Current,
    Changed,
}

pub(crate) enum RestoreDelivery {
    Unavailable,
    AwaitingTab,
    Rejected,
    OpenCopy(Box<Snapshot>),
    ReplaceBlank(Box<Snapshot>),
}

#[derive(Default)]
enum RestoreState {
    #[default]
    Idle,
    Reading(Request),
    OpenCopy(Box<Snapshot>),
    ReplaceBlank {
        snapshot: Box<Snapshot>,
        document: u64,
        revision: u64,
    },
}

impl RestoreState {
    fn finish_read(&mut self, result: Result<Box<Snapshot>, String>) -> Result<(), String> {
        let Self::Reading(request) = *self else { return Ok(()) };
        *self = Self::Idle;
        *self = match (request, result?) {
            (Request::OpenCopy, snapshot) => Self::OpenCopy(snapshot),
            (Request::ReplaceBlank { document, revision }, snapshot) => Self::ReplaceBlank { snapshot, document, revision },
        };
        Ok(())
    }

    fn loaded_id(&self) -> Option<&str> {
        match self {
            Self::Idle | Self::Reading(_) => None,
            Self::OpenCopy(snapshot) | Self::ReplaceBlank { snapshot, .. } => Some(&snapshot.info.id),
        }
    }

    fn deliver(&mut self, blank_target: impl FnOnce(u64, u64) -> BlankTarget) -> RestoreDelivery {
        match std::mem::take(self) {
            Self::Idle => RestoreDelivery::Unavailable,
            Self::Reading(request) => {
                *self = Self::Reading(request);
                RestoreDelivery::Unavailable
            }
            Self::OpenCopy(snapshot) => RestoreDelivery::OpenCopy(snapshot),
            Self::ReplaceBlank { snapshot, document, revision } => match blank_target(document, revision) {
                BlankTarget::Parked => {
                    *self = Self::ReplaceBlank { snapshot, document, revision };
                    RestoreDelivery::AwaitingTab
                }
                BlankTarget::Current => RestoreDelivery::ReplaceBlank(snapshot),
                BlankTarget::Changed => RestoreDelivery::Rejected,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Slot {
    pub due: Instant,
    copy: RecoveryCopy,
    revision: Option<u64>,
}
#[derive(Debug, Clone)]
enum RecoveryCopy {
    Absent,
    Tracked { id: String, retry_delete_at: Option<Instant> },
}
impl Default for Slot {
    fn default() -> Self {
        Self { copy: RecoveryCopy::Absent, revision: None, due: Instant::now() + INTERVAL }
    }
}
impl Slot {
    fn scheduled(&self, wanted: bool, current: u64, now: Instant) -> Option<Instant> {
        if wanted {
            return (self.revision != Some(current)).then_some(self.due);
        }
        match &self.copy {
            RecoveryCopy::Absent => None,
            RecoveryCopy::Tracked { retry_delete_at, .. } => Some(retry_delete_at.unwrap_or(now)),
        }
    }
    pub fn record_id(&self) -> Option<&str> {
        match &self.copy {
            RecoveryCopy::Absent => None,
            RecoveryCopy::Tracked { id, .. } => Some(id.as_str()),
        }
    }
    pub fn into_record_id(self) -> Option<String> {
        match self.copy {
            RecoveryCopy::Absent => None,
            RecoveryCopy::Tracked { id, .. } => Some(id),
        }
    }
    pub(in crate::recovery) fn detach_current(&mut self, revision: u64) -> Option<String> {
        let RecoveryCopy::Tracked { id, .. } = std::mem::replace(&mut self.copy, RecoveryCopy::Absent) else { return None };
        self.revision = Some(revision);
        Some(id)
    }

    pub(in crate::recovery) fn invalidate_revision(&mut self) {
        self.revision = None;
    }

    pub fn adopt(&mut self, id: String, revision: u64) {
        *self = Self { copy: RecoveryCopy::Tracked { id, retry_delete_at: None }, revision: Some(revision), due: Instant::now() + INTERVAL };
    }
    pub fn apply(&mut self, event: &Applied) {
        match event {
            Applied::Failed { failure, .. } => {
                self.due = Instant::now() + INTERVAL;
                match failure {
                    CopyFailure::Delete => {
                        if let RecoveryCopy::Tracked { retry_delete_at, .. } = &mut self.copy {
                            *retry_delete_at = Some(self.due);
                        }
                    }
                    CopyFailure::RetryWrite => self.invalidate_revision(),
                    CopyFailure::KeepRevision => {}
                }
            }
            Applied::Discarded(key) if self.record_id() == Some(key.as_str()) => {
                self.copy = RecoveryCopy::Absent;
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
    RestoreRead(Result<Box<Snapshot>, String>),
    Discarded(String),
    Failed { document: u64, failure: CopyFailure },
}

pub(crate) enum CopyFailure {
    Delete,
    RetryWrite,
    KeepRevision,
}

enum Task {
    Inspect,
    Prune,
    Read(String),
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
            Task::Read(key) => Ok(Applied::RestoreRead(self.load(&key).map(Box::new))),
            Task::Write(document, data) => self.save(*data).map(|_| Applied::Nothing).map_err(|issue| {
                let cause = if issue.permanent { CopyFailure::KeepRevision } else { CopyFailure::RetryWrite };
                failure = Some(Applied::Failed { document, failure: cause });
                issue.message
            }),
            Task::Delete(source, key) => {
                closed = Some(key.clone());
                failure = source.map(|document| Applied::Failed { document, failure: CopyFailure::Delete });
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

enum WorkerState {
    Starting(SyncSender<Task>),
    Idle(SyncSender<Task>),
    Running(SyncSender<Task>),
    DisconnectedBeforeReady,
    DisconnectedAfterReady,
}

impl WorkerState {
    fn busy(&self) -> bool {
        matches!(self, Self::Starting(_) | Self::Running(_))
    }

    fn ready(&self) -> bool {
        matches!(self, Self::Idle(_) | Self::Running(_) | Self::DisconnectedAfterReady)
    }

    fn connected(&self) -> bool {
        matches!(self, Self::Starting(_) | Self::Idle(_) | Self::Running(_))
    }

    fn send(&mut self, task: Task) -> Result<(), String> {
        match self {
            Self::Idle(sender) => {
                sender.try_send(task).map_err(describe)?;
                *self = Self::Running(sender.clone());
                Ok(())
            }
            Self::Starting(_) | Self::Running(_) => Err("Wait for the current recovery to finish and try again".into()),
            Self::DisconnectedBeforeReady | Self::DisconnectedAfterReady => Err(OFFLINE.into()),
        }
    }

    fn received(&mut self) {
        match self {
            Self::Starting(sender) | Self::Running(sender) => *self = Self::Idle(sender.clone()),
            Self::Idle(_) | Self::DisconnectedBeforeReady | Self::DisconnectedAfterReady => {}
        }
    }

    fn disconnected(&mut self) {
        *self = if self.ready() { Self::DisconnectedAfterReady } else { Self::DisconnectedBeforeReady };
    }
}

enum ClosingCopy {
    Queued(String),
    Deleting(String),
}

impl ClosingCopy {
    fn id(&self) -> &str {
        match self {
            Self::Queued(id) | Self::Deleting(id) => id,
        }
    }

    fn queued(&self) -> bool {
        matches!(self, Self::Queued(_))
    }
}

#[derive(Clone, Copy)]
enum InventoryRefresh {
    Idle,
    Deferred,
    Inspecting,
    InspectingThenRefresh,
}

impl InventoryRefresh {
    fn defer(&mut self) {
        *self = match self {
            Self::Idle | Self::Deferred => Self::Deferred,
            Self::Inspecting | Self::InspectingThenRefresh => Self::InspectingThenRefresh,
        };
    }

    fn finish(&mut self) {
        *self = match self {
            Self::Inspecting | Self::Idle => Self::Idle,
            Self::InspectingThenRefresh | Self::Deferred => Self::Deferred,
        };
    }

    fn deferred(self) -> bool {
        matches!(self, Self::Deferred | Self::InspectingThenRefresh)
    }
}

pub(crate) struct Recovery {
    root: PathBuf,
    worker: WorkerState,
    replies: Receiver<Event>,
    closing_ids: Vec<ClosingCopy>,
    inventory: InventoryRefresh,
    pub error: Option<String>,
    restore: RestoreState,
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
            worker: WorkerState::Starting(requests),
            replies,
            closing_ids: vec![],
            inventory: InventoryRefresh::Idle,
            error: None,
            restore: RestoreState::Idle,
            retained_backup_count: 0,
            documents: vec![],
        })
    }
    pub fn busy(&self) -> bool {
        self.worker.busy()
    }
    pub fn ready(&self) -> bool {
        self.worker.ready()
    }
    fn idle(&self) -> bool {
        matches!(self.worker, WorkerState::Idle(_))
    }
    fn send(&mut self, task: Task) -> Result<(), String> {
        self.worker.send(task)?;
        self.error = None;
        Ok(())
    }
    pub fn receive(&mut self, block: bool) -> Option<Event> {
        let result = match (block, self.busy()) {
            (true, false) => return None,
            (true, true) => self.replies.recv().ok(),
            _ => match self.replies.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                other => other.ok(),
            },
        };
        let Some(mut event) = result else {
            self.worker.disconnected();
            self.inventory.finish();
            if matches!(self.restore, RestoreState::Reading(_)) {
                self.restore = RestoreState::Idle;
            }
            self.error.get_or_insert_with(|| OFFLINE.to_string());
            return None;
        };
        self.documents = std::mem::take(&mut event.report.items);
        self.retained_backup_count = event.report.retained;
        self.worker.received();
        self.inventory.finish();
        Some(event)
    }
    pub fn apply(&mut self, event: Event) -> Applied {
        if let Some(id) = event.closed {
            self.closing_ids.retain(|copy| copy.id() != id);
        }
        if let Some(message) = event.error {
            self.error = Some(message);
        }
        event.result
    }
    pub fn close(&mut self, key: String) {
        if !self.closing().any(|id| id == key) {
            self.closing_ids.push(ClosingCopy::Queued(key));
        }
    }
    pub fn closing(&self) -> impl Iterator<Item = &str> {
        self.closing_ids.iter().map(ClosingCopy::id)
    }
    pub fn take_closed(&mut self) -> Vec<String> {
        let mut batch = Vec::new();
        for copy in &mut self.closing_ids {
            if let ClosingCopy::Queued(key) = copy {
                batch.push(key.clone());
                *copy = ClosingCopy::Deleting(std::mem::take(key));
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
        if self.restore.loaded_id().is_some() {
            return Err("A restored copy is already waiting for a document".into());
        }
        self.send(Task::Read(key))?;
        self.restore = RestoreState::Reading(request);
        Ok(())
    }
    pub fn loaded_restore_id(&self) -> Option<&str> {
        self.restore.loaded_id()
    }
    pub fn complete_restore(&mut self, result: Result<Box<Snapshot>, String>) {
        if let Err(error) = self.restore.finish_read(result) {
            self.error = Some(error);
        }
    }
    pub fn deliver_restore(&mut self, blank_target: impl FnOnce(u64, u64) -> BlankTarget) -> RestoreDelivery {
        self.restore.deliver(blank_target)
    }
    pub fn discard(&mut self, id: &str) -> Result<(), String> {
        self.send(Task::Delete(None, self.known(id)?))
    }
    pub fn refresh(&mut self) -> Result<(), String> {
        self.send(Task::Inspect)?;
        self.inventory = InventoryRefresh::Inspecting;
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::recovery::desktop) fn refresh_deferred(&self) -> bool {
        self.inventory.deferred()
    }
    pub fn request_refresh(&mut self) {
        if !self.worker.connected() {
            return;
        }
        if !self.idle() || self.refresh().is_err() {
            self.inventory.defer();
        }
    }
    pub fn reclaim_retained_backups(&mut self) -> Result<(), String> {
        self.send(Task::Prune)
    }
    pub fn wait<'a>(&self, docs: impl Iterator<Item = (bool, u64, &'a Slot)>) -> Option<Duration> {
        if !self.idle() {
            return None;
        }
        if self.inventory.deferred() || self.closing_ids.iter().any(ClosingCopy::queued) || matches!(self.restore, RestoreState::OpenCopy(_)) {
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
        if self.inventory.deferred() {
            return self.refresh();
        }
        if let Some(index) = self.closing_ids.iter().position(ClosingCopy::queued) {
            let id = self.closing_ids[index].id().to_owned();
            self.send(Task::Delete(None, id.clone()))?;
            self.closing_ids[index] = ClosingCopy::Deleting(id);
            return Ok(());
        }
        let Some(next) = docs.find(|item| item.slot.scheduled(item.wants_copy, item.rev, now).is_some_and(|due| due <= now)) else { return Ok(()) };
        if !next.wants_copy {
            let key = next.slot.record_id().ok_or("missing recovery record id")?.to_owned();
            return self.send(Task::Delete(Some(next.id), key));
        }
        let key = next.slot.record_id().map_or_else(new_id, |id| Ok(id.to_owned()))?;
        let name = next.path.and_then(Path::file_name).map_or_else(|| String::from("Untitled draft"), |os| os.to_string_lossy().into_owned());
        let info = RecoveryInfo { id: key.clone(), saved_at: crate::cmd::now_iso(), name };
        let copy = Snapshot::new(info, next.doc.clone());
        self.send(Task::Write(next.id, Box::new(copy)))?;
        next.slot.adopt(key, next.rev);
        next.slot.due = now + INTERVAL;
        Ok(())
    }
}
