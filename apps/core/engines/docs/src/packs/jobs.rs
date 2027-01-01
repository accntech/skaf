//! One queue per profile. A cancelled transfer retains its slot until the
//! writer exits, so requesting the same locale again cannot race it on disk.
use super::{
    Arc, AtomicU64, BTreeMap, BTreeSet, Cancel, MAX_DOC_LANGUAGES, MAX_LOCALE_LEN, Ordering, Pack, PoisonError, Profile, RwLock, Serialize, locked,
    normalized, pack_for_tag, profile,
};

pub type Notify = Arc<dyn Fn() + Send + Sync>;
static NOTIFY: RwLock<Option<Notify>> = RwLock::new(None);
static COMPLETED: AtomicU64 = AtomicU64::new(0);
const PARALLEL: usize = 8;

#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
pub struct Progress<Locale = String> {
    pub locale: Locale,
    #[serde(flatten)]
    pub bytes: TransferBytes,
}

/// Distinguish a streaming response from a known file size. The UI uses zero
/// for an unknown total and must never divide by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferBytes {
    pub done: u64,
    pub expected: Option<std::num::NonZeroU64>,
}

impl TransferBytes {
    fn measure(done: u64, total: u64) -> Self {
        Self { done, expected: std::num::NonZeroU64::new(total) }
    }
    pub fn total(&self) -> u64 {
        self.expected.map_or(0, std::num::NonZeroU64::get)
    }
}

impl Serialize for TransferBytes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut record = serializer.serialize_struct("TransferBytes", 2)?;
        record.serialize_field("done", &self.done)?;
        record.serialize_field("total", &self.total())?;
        record.end()
    }
}

#[test]
fn streamed_and_known_download_sizes_keep_the_public_fields() {
    for total in [0, 4096, u64::MAX] {
        let progress = Progress { locale: "pl", bytes: TransferBytes::measure(42, total) };
        assert_eq!(progress.expected.is_some(), total != 0);
        assert_eq!(serde_json::to_value(progress).unwrap(), serde_json::json!({"locale":"pl", "done":42, "total":total}));
    }
}

impl<Locale> std::ops::Deref for Progress<Locale> {
    type Target = TransferBytes;

    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}

struct Transfer {
    token: Cancel,
    phase: TransferPhase,
}

enum TransferPhase {
    Running(TransferBytes),
    Stopping,
    RestartQueued { pack: Pack, progress: TransferBytes },
}

impl Transfer {
    fn stop(&mut self) {
        self.token.cancel();
        self.phase = TransferPhase::Stopping;
    }

    fn queue_restart(&mut self, pack: Pack, progress: TransferBytes) {
        if self.token.is_cancelled() {
            self.phase = TransferPhase::RestartQueued { pack, progress };
        }
    }

    fn begin_next(&mut self, pack: &mut Pack) -> Cancel {
        if let TransferPhase::RestartQueued { pack: next, progress } = &mut self.phase {
            std::mem::swap(pack, next);
            self.phase = TransferPhase::Running(*progress);
            self.token = Cancel::new();
        }
        self.token.clone()
    }

    fn has_restart(&self) -> bool {
        matches!(self.phase, TransferPhase::RestartQueued { .. })
    }

    fn visible_progress(&self) -> Option<TransferBytes> {
        match &self.phase {
            TransferPhase::Running(progress) => (!self.token.is_cancelled()).then_some(*progress),
            TransferPhase::Stopping => None,
            TransferPhase::RestartQueued { progress, .. } => Some(*progress),
        }
    }

    fn update_progress(&mut self, progress: TransferBytes) {
        if let TransferPhase::Running(previous) = &mut self.phase {
            *previous = progress;
        }
    }
}

#[derive(Default)]
enum CatalogRefresh {
    #[default]
    Idle,
    Fetching {
        token: Cancel,
        wanted: BTreeSet<String>,
    },
}

impl CatalogRefresh {
    fn request(&mut self, tag: Option<&str>) -> Result<Option<Cancel>, String> {
        match self {
            Self::Idle => {
                let token = Cancel::new();
                let wanted = tag.into_iter().map(str::to_owned).collect();
                *self = Self::Fetching { token: token.clone(), wanted };
                Ok(Some(token))
            }
            Self::Fetching { wanted, .. } => {
                if let Some(tag) = tag {
                    if wanted.len() >= MAX_DOC_LANGUAGES && !wanted.contains(tag) {
                        return Err("Too many language requests".into());
                    }
                    wanted.insert(tag.into());
                }
                Ok(None)
            }
        }
    }

    fn active(&self) -> bool {
        matches!(self, Self::Fetching { .. })
    }

    fn take_wanted(&mut self) -> BTreeSet<String> {
        match self {
            Self::Idle => BTreeSet::new(),
            Self::Fetching { wanted, .. } => std::mem::take(wanted),
        }
    }

    fn stop(&mut self) {
        if let Self::Fetching { token, wanted } = self {
            token.cancel();
            wanted.clear();
        }
    }
}

#[derive(Default)]
pub(super) struct Queue {
    transfers: BTreeMap<String, Transfer>,
    failures: BTreeMap<String, String>,
    refresh: CatalogRefresh,
}

impl Queue {
    pub(super) fn stop(&mut self) {
        self.refresh.stop();
        for transfer in self.transfers.values_mut() {
            transfer.stop();
        }
    }
    pub(super) fn can_remove(&self, locale: &str) -> Result<(), String> {
        match self.transfers.get(locale) {
            None => Ok(()),
            Some(t) if t.token.is_cancelled() => Err(format!("The {locale} download is still stopping")),
            Some(_) => Err(format!("The {locale} pack is being installed")),
        }
    }
    fn record(&mut self, id: &str, reason: Option<String>) {
        if let Some(reason) = reason {
            if self.failures.len() >= super::MAX_PACKS {
                self.failures.pop_first();
            }
            self.failures.insert(id.into(), reason);
        } else {
            self.failures.remove(id);
        }
    }
}

pub fn set_background(notify: Option<Notify>) {
    drop(exchange_background(notify));
}

pub(crate) fn exchange_background(notify: Option<Notify>) -> Option<Notify> {
    let mut slot = NOTIFY.write().unwrap_or_else(PoisonError::into_inner);
    std::mem::replace(&mut *slot, notify)
}
fn notifier() -> Option<Notify> {
    if cfg!(target_arch = "wasm32") { None } else { NOTIFY.read().unwrap_or_else(PoisonError::into_inner).clone() }
}
pub fn runs_in_background() -> bool {
    notifier().is_some()
}
pub fn installing() -> Vec<Progress> {
    locked(&profile().queue)
        .transfers
        .iter()
        .filter_map(|(locale, transfer)| Some(Progress { locale: locale.clone(), bytes: transfer.visible_progress()? }))
        .collect()
}
pub fn fetching() -> bool {
    locked(&profile().queue).refresh.active()
}
pub fn error(locale: &str) -> Option<String> {
    locked(&profile().queue).failures.get(locale).cloned()
}
pub fn errors() -> Vec<(String, String)> {
    locked(&profile().queue).failures.iter().map(|(l, e)| (l.clone(), e.clone())).collect()
}
pub fn finished() -> u64 {
    COMPLETED.load(Ordering::Acquire)
}
pub fn cancel(locale: &str) {
    if let Some(t) = locked(&profile().queue).transfers.get_mut(locale) {
        t.stop();
    }
}

fn worker(run: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let roots = crate::file_access::current();
    std::thread::Builder::new()
        .name("docs-language".into())
        .spawn(move || crate::file_access::confine(roots.as_ref(), run))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn completed(state: &Profile, notify: &Notify) {
    if state.current() {
        COMPLETED.fetch_add(1, Ordering::Release);
        notify();
    }
}

fn transfer(owner: &Profile, mut pack: Pack, notify: Notify) {
    let locale = pack.locale.clone();
    loop {
        let token = {
            let mut queue = locked(&owner.queue);
            let Some(active) = queue.transfers.get_mut(&locale) else { return };
            active.begin_next(&mut pack)
        };
        let result = owner.put(&pack, &token, &mut |done, total| {
            if token.is_cancelled() {
                return;
            }
            if let Some(active) = locked(&owner.queue).transfers.get_mut(&locale) {
                active.update_progress(TransferBytes::measure(done, total));
            }
            if owner.current() {
                notify();
            }
        });
        let mut queue = locked(&owner.queue);
        if queue.transfers.get(&locale).is_some_and(Transfer::has_restart) {
            continue;
        }
        queue.transfers.remove(&locale);
        if !token.is_cancelled() {
            queue.record(&locale, result.err());
        }
        drop(queue);
        completed(owner, &notify);
        return;
    }
}

fn schedule(owner: Arc<Profile>, locale: &str) -> Result<bool, String> {
    if !owner.current() {
        return Err("Language profile changed during install".into());
    }
    let pack = owner.selected(locale)?;
    let Some(notify) = notifier() else {
        let result = owner.put(&pack, &Cancel::new(), &mut |_, _| {});
        locked(&owner.queue).record(locale, result.as_ref().err().cloned());
        return result.map(|_| false);
    };
    let mut queue = locked(&owner.queue);
    queue.record(locale, None);
    let status = TransferBytes::measure(0, pack.size);
    if let Some(active) = queue.transfers.get_mut(locale) {
        active.queue_restart(pack, status);
        return Ok(true);
    }
    if queue.transfers.len() >= PARALLEL {
        return Err("Wait for another language download to finish".into());
    }
    queue.transfers.insert(locale.into(), Transfer { token: Cancel::new(), phase: TransferPhase::Running(status) });
    let task = owner.clone();
    if let Err(e) = worker(move || transfer(&task, pack, notify)) {
        queue.transfers.remove(locale);
        return Err(e);
    }
    Ok(true)
}
pub fn start_install(locale: &str) -> Result<bool, String> {
    schedule(profile(), locale)
}

fn retrieve(owner: &Arc<Profile>, cancel: &Cancel) -> Result<Arc<[Pack]>, String> {
    let items = normalized(owner.connected()?.fetch_index(cancel)?);
    cancel.check()?;
    if !owner.current() {
        return Err("Language profile changed during refresh".into());
    }
    locked(&owner.catalog).publish_remote(items.clone());
    Ok(items)
}

fn dispatch(owner: &Arc<Profile>, items: &[Pack], wanted: BTreeSet<String>) {
    if wanted.is_empty() {
        return;
    }
    let installed = owner.service.as_ref().map(|s| s.installed()).unwrap_or_default();
    let mut requested = BTreeSet::new();
    for tag in wanted {
        let Some(pack) = pack_for_tag(&tag, items) else { continue };
        let id = pack.locale.as_str();
        if !requested.insert(id) || installed.iter().any(|p| p.locale == id) {
            continue;
        }
        if let Err(e) = schedule(owner.clone(), id) {
            locked(&owner.queue).record(id, Some(e));
        }
    }
}

pub fn refresh(cancel: &Cancel) -> Result<Vec<Pack>, String> {
    let owner = profile();
    let items = retrieve(&owner, cancel)?;
    let wanted = locked(&owner.queue).refresh.take_wanted();
    dispatch(&owner, &items, wanted);
    Ok(items.to_vec())
}

fn request(owner: Arc<Profile>, wanted: Option<&str>) -> Result<bool, String> {
    super::writable(owner.connected()?)?;
    let notify = notifier();
    let asynchronous = notify.is_some();
    let token = {
        let mut queue = locked(&owner.queue);
        let Some(token) = queue.refresh.request(wanted)? else { return Ok(true) };
        queue.record("", None);
        token
    };
    let task = owner.clone();
    let run = move || {
        let result = retrieve(&task, &token);
        let wanted = {
            let mut queue = locked(&task.queue);
            let mut refresh = std::mem::take(&mut queue.refresh);
            queue.record("", result.as_ref().err().cloned());
            refresh.take_wanted()
        };
        if let Ok(items) = &result {
            dispatch(&task, items, wanted);
        }
        if let Some(notify) = notify {
            completed(&task, &notify);
        }
        result.map(|_| false)
    };
    if !asynchronous {
        return run();
    }
    if let Err(reason) = worker(move || {
        let _ = run();
    }) {
        let mut queue = locked(&owner.queue);
        queue.refresh = CatalogRefresh::Idle;
        return Err(reason);
    }
    Ok(true)
}

pub fn start_refresh() -> Result<bool, String> {
    request(profile(), None)
}
pub fn start_get(tag: &str) -> Result<bool, String> {
    let tag = tag.trim();
    if tag.is_empty() || tag.len() > MAX_LOCALE_LEN {
        return Err("Invalid document language tag".into());
    }
    let owner = profile();
    let items = owner.catalog();
    match pack_for_tag(tag, &items) {
        Some(pack) => schedule(owner, &pack.locale),
        None => request(owner, Some(tag)),
    }
}
pub fn refresh_if_stale() -> bool {
    let owner = profile();
    if owner.service.is_none() || !runs_in_background() || !locked(&owner.catalog).claim_automatic_refresh() {
        return false;
    }
    if owner.connected().is_err() || locked(&owner.catalog).refreshed() {
        return false;
    }
    if !owner.catalog().is_empty() || locked(&owner.queue).refresh.active() {
        return false;
    }
    request(owner, None).is_ok()
}

#[cfg(test)]
impl Queue {
    pub(super) fn pending_for_test(&mut self, token: Cancel) {
        self.refresh = CatalogRefresh::Fetching { token, wanted: BTreeSet::new() };
        self.record("nl", Some("Old profile".into()));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn worker_inherits_the_callers_file_permissions() {
    use crate::file_access::{AutomationRoots, confine};
    let roots = AutomationRoots::none();
    let (tx, rx) = std::sync::mpsc::channel();
    confine(Some(&roots), || {
        worker(move || {
            let _ = tx.send(crate::file_access::current());
        })
    })
    .unwrap();
    let inherited = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap();
    assert!(Arc::ptr_eq(&inherited, &roots));
}
