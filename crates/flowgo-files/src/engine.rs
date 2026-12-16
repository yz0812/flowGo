//! The desktop holds a single worker. Notification handles and all writes stay
//! on this thread. Readers see immutable generations and never scan on demand.
use super::{ChangeSignal, Snapshot, walk};
use flowgo_core::{
    Generation, Ticket,
    index::{IndexSettings, Root, covered},
    now,
};
use flowgo_platform::windows::{directory_identity, journal_window};
use flowgo_storage::atomic_write_with;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

mod cache;
mod incremental;
mod journal;
mod mft;
mod volume;
pub use journal::{
    JournalCheckpoint, JournalEntry, JournalEvent, JournalState, ReplayOutcome, apply_journal_batch,
};
mod maintenance;
pub use maintenance::clear_offline_cache;
const CACHE: &str = "file-index-v1.cache";
const HISTORY_LIMIT: usize = 4096;
const JOURNAL_POLL: Duration = Duration::from_secs(1);
const CACHE_INTERVAL: Duration = Duration::from_secs(120);
const CACHE_INTERVAL_MAX: Duration = Duration::from_secs(20 * 60);

/// Serializing the whole view costs time proportional to its rows, so large
/// indexes coalesce busy volume writes for longer.
fn cache_interval(entries: usize) -> Duration {
    let millions = entries.div_ceil(1_000_000).max(1) as u32;
    CACHE_INTERVAL
        .saturating_mul(millions)
        .min(CACHE_INTERVAL_MAX)
}
const ROOT_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// Discover readable fixed volumes using the same validation as manual grants.
pub fn fixed_drive_index(private: &Path) -> IndexSettings {
    let mut scope = IndexSettings {
        enabled: true,
        use_journal: true,
        ..Default::default()
    };
    for drive in 'A'..='Z' {
        let path = PathBuf::from(format!(r"{drive}:\"));
        if let Ok(root) = authorize(&path, &drive.to_string(), &scope, private) {
            scope.roots.push(root);
        }
    }
    scope
}

pub fn authorize(
    path: &Path,
    alias: &str,
    settings: &IndexSettings,
    private: &Path,
) -> io::Result<Root> {
    if covered(path, flowgo_core::portable::data_boundary(private)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let root = Root {
        path: path.into(),
        identity: directory_identity(path)?,
        alias: alias.trim().to_lowercase(),
    };
    let mut check = settings.clone();
    check.roots.push(root.clone());
    if !check.valid() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::read_dir(path)?;
    Ok(root)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Waiting,
    Building,
    CatchingUp,
    Ready,
    Paused,
    Offline,
    Failed,
}
impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "待索引",
            Self::Building => "正在索引",
            Self::CatchingUp => "正在追赶变更日志",
            Self::Ready => "已就绪",
            Self::Paused => "已暂停",
            Self::Offline => "离线或身份变更",
            Self::Failed => "无法完整读取",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Coverage {
    pub root: Root,
    pub phase: Phase,
    pub watching: bool,
    #[serde(skip)]
    pub verified: bool,
    pub visited: usize,
    pub updated: u64,
    pub entries: Arc<Snapshot>,
}
impl Coverage {
    fn discard_baseline(&mut self) {
        self.entries = Arc::default();
        self.updated = 0;
        self.visited = 0;
        self.verified = false;
        self.phase = Phase::Waiting;
        self.watching = false;
    }

    pub fn visible(&self) -> bool {
        self.verified
            && self.updated != 0
            && matches!(
                self.phase,
                Phase::Ready | Phase::Paused | Phase::Building | Phase::CatchingUp
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
    Renamed,
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<(std::num::NonZeroU64, std::time::SystemTime)>,
    pub sequence: u64,
    pub observed: u64,
    pub root: String,
    pub path: PathBuf,
    pub kind: ChangeKind,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct FileView {
    pub revision: u64,
    pub coverage: Vec<Coverage>,
    pub changes: Arc<VecDeque<Change>>,
    pub gap: bool,
    pub cache_failed: bool,
    sequence: u64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    checkpoints: HashMap<String, JournalCheckpoint>,
}
impl FileView {
    pub fn journal_checkpoint(&self, root_identity: &str) -> Option<JournalCheckpoint> {
        self.checkpoints.get(root_identity).copied()
    }
    pub fn count(&self) -> usize {
        self.coverage
            .iter()
            .filter(|c| c.visible())
            .map(|c| c.entries.len())
            .sum()
    }
    fn diff(&mut self, idx: usize, current: &Snapshot, stamp: u64) {
        let previous = &self.coverage[idx];
        let events = Arc::make_mut(&mut self.changes);
        events.retain(|e| stamp.saturating_sub(e.observed) < 7 * 86400);
        if previous.updated == 0 {
            return;
        }
        let mut append = |path: &Path, kind, entry: &crate::Entry| {
            self.sequence = self.sequence.saturating_add(1);
            events.push_front(Change {
                object: entry.number.zip(entry.created),
                sequence: self.sequence,
                observed: stamp,
                root: previous.root.identity.clone(),
                path: path.to_owned(),
                kind,
            });
            if events.len() > HISTORY_LIMIT {
                events.pop_back();
                self.gap = true;
            }
        };
        // A path may already have been reused when we catch up after downtime.
        // Keep the metadata-only fallback if the filesystem lacks stable IDs.
        let replaced = |a: crate::Entry, b: crate::Entry| {
            a.directory != b.directory
                || a.number.zip(b.number).is_some_and(|(x, y)| x != y)
                || a.created.zip(b.created).is_some_and(|(x, y)| x != y)
        };
        let identity = |e: crate::Entry| e.number.zip(e.created).map(|key| (key, e.directory));
        // Only keys whose entries differ can produce an event. The structural
        // diff skips every directory both snapshots share, so the cost follows
        // the change, not the size of the root.
        let mut changed = Vec::new();
        let _ = previous.entries.diff(current, |path, old, new| {
            changed.push((path.to_owned(), old.copied(), new.copied()));
            std::ops::ControlFlow::<()>::Continue(())
        });
        // Pair only unambiguous identities, independently for each verified root.
        // Never publish an old path alongside the new name.
        let unique = |side: fn(&Pair) -> (Option<crate::Entry>, Option<crate::Entry>)| {
            let mut objects = HashMap::new();
            for item in &changed {
                let (this, other) = side(item);
                if let Some(e) = this
                    && let Some(key) = identity(e)
                    && other.is_none_or(|o| replaced(e, o))
                {
                    objects
                        .entry(key)
                        .and_modify(|p: &mut Option<&Path>| *p = None)
                        .or_insert_with(|| Some(item.0.as_path()));
                }
            }
            objects
        };
        type Pair = (PathBuf, Option<crate::Entry>, Option<crate::Entry>);
        let removed = unique(|(_, old, new)| (*old, *new));
        let added = unique(|(_, old, new)| (*new, *old));
        for (path, old, new) in &changed {
            let Some(old) = *old else {
                continue;
            };
            match new.filter(|new| !replaced(old, *new)) {
                None => {
                    if !identity(old).is_some_and(|k| {
                        matches!(added.get(&k), Some(Some(_)))
                            && matches!(removed.get(&k), Some(Some(_)))
                    }) {
                        append(path, ChangeKind::Removed, &old);
                    }
                }
                Some(new) if old != new => append(path, ChangeKind::Modified, &new),
                _ => (),
            }
        }
        for (path, old, new) in &changed {
            let Some(new) = *new else {
                continue;
            };
            if old.is_none_or(|old| replaced(old, new)) {
                let old = identity(new).and_then(|key| {
                    added.get(&key)?.as_ref()?;
                    removed.get(&key)?.as_ref()
                });
                let kind = match old {
                    Some(old) if old.parent() == path.parent() => ChangeKind::Renamed,
                    Some(_) => ChangeKind::Moved,
                    None => ChangeKind::Added,
                };
                append(path, kind, &new);
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    // Keep the envelope readable by older builds on rollback. They discard
    // the new proof and walk the tree, but can still retain scoped history.
    #[serde(default)]
    proof_version: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proof: Vec<u8>,
    version: u32,
    scope: IndexSettings,
    view: FileView,
}
fn read_cache(path: &Path, scope: &IndexSettings) -> io::Result<Option<FileView>> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let file = match directory_identity(parent)
        .and_then(|id| flowgo_platform::windows::ScopedFile::open(parent, &id, path))
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    read_cache_file(file, scope)
}

fn read_cache_file(
    file: flowgo_platform::windows::ScopedFile,
    scope: &IndexSettings,
) -> io::Result<Option<FileView>> {
    if file.metadata()?.len() > cache::DISK_LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    decode_cache(file, scope)
}

fn decode_cache(file: impl Read, scope: &IndexSettings) -> io::Result<Option<FileView>> {
    let mut state = cache::read(file)?;
    if state.version != 1 || state.scope != *scope || state.view.coverage.len() != scope.roots.len()
    {
        return Ok(None);
    }
    if state.proof_version == 0 {
        // Legacy history predates the combined seal. Keep only validated,
        // in-scope events and require enumeration before exposing any names.
        state.view.gap = true;
        state.view.checkpoints.clear();
    } else if state.proof_version != 2
        || ((scope.history || scope.use_journal) && !incremental::trusted(&state))
    {
        // Do not diff against a broken baseline, even on a non-USN volume.
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !scope.use_journal {
        state.view.checkpoints.clear();
    }
    let mut previous = None;
    if state.view.changes.len() > HISTORY_LIMIT
        || state.view.sequence == u64::MAX
        || state.view.changes.iter().any(|event| {
            event.sequence == 0
                || event.sequence > state.view.sequence
                || previous
                    .replace(event.sequence)
                    .is_some_and(|n| n <= event.sequence)
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for (row, root) in state.view.coverage.iter_mut().zip(&scope.roots) {
        if row.root != *root
            || row
                .entries
                .keys()
                .any(|p| !relative(&p) || scope.excludes(&root.path.join(&p)))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if state.proof_version == 0 {
            // Hiding the old rows is not enough. diff() must also treat the
            // first verified walk as an initial scan, including offline roots.
            row.discard_baseline();
        } else {
            row.phase = Phase::Waiting;
            row.watching = false;
        }
    }
    // A missing cursor, failed replay or expired journal still marks a gap.
    state.view.gap |= scope
        .roots
        .iter()
        .any(|r| !state.view.checkpoints.contains_key(&r.identity));
    let stamp = now();
    Arc::make_mut(&mut state.view.changes).retain(|e| {
        scope.history
            && relative(&e.path)
            && stamp.saturating_sub(e.observed) < 7 * 86400
            && scope
                .roots
                .iter()
                .any(|root| root.identity == e.root && !scope.excludes(&root.path.join(&e.path)))
    });
    state
        .view
        .checkpoints
        .retain(|id, _| scope.roots.iter().any(|root| root.identity == *id));
    Ok(Some(state.view))
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.components().all(|c| {
            matches!(c,std::path::Component::Normal(name)
        if name.to_str().is_some_and(|s|!s.contains([':', '\0']) && !s.ends_with([' ','.'])))
        })
}

struct CacheWriter<'a, W> {
    writer: W,
    remaining: u64,
    ticket: &'a Ticket,
}
impl<W: Write> Write for CacheWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.ticket.current() {
            // Interrupted would cause write_all to retry an already cancelled task.
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if buf.len() as u64 > self.remaining {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let n = self.writer.write(buf)?;
        self.remaining -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}
fn too_large(result: &io::Result<()>) -> bool {
    result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::FileTooLarge)
}
fn save_cache(
    path: &Path,
    scope: &IndexSettings,
    view: &FileView,
    ticket: &Ticket,
) -> io::Result<()> {
    atomic_write_with(
        path,
        |file| {
            cache::write(
                file,
                &Stored {
                    version: 1,
                    proof_version: 2,
                    proof: incremental::seal(scope, view, ticket)?,
                    scope: scope.clone(),
                    view: view.clone(),
                },
                ticket,
            )
        },
        || ticket.current(),
    )
}
fn clear(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

struct Request {
    purge: bool,
    pending: maintenance::Pending,
    scope: IndexSettings,
    paused: bool,
    ticket: Ticket,
}
type Latest = Arc<Mutex<Option<(Ticket, FileView)>>>;
pub struct Controller {
    commands: maintenance::Commands,
    generation: Generation,
    tx: Option<Sender<Request>>,
    latest: Latest,
    worker: Option<JoinHandle<()>>,
}
impl Controller {
    pub fn start(private: PathBuf, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let latest = Latest::default();
        let out = latest.clone();
        let worker = thread::Builder::new()
            .name("flowgo-file-index".into())
            .spawn(move || {
                let publish = |ticket: &Ticket, view: &FileView| {
                    if ticket.current() {
                        *out.lock().unwrap() = Some((ticket.clone(), view.clone()));
                        wake();
                    }
                };
                run(private, &rx, publish);
            })?;
        Ok(Self {
            commands: Default::default(),
            generation: Generation::default(),
            tx: Some(tx),
            latest,
            worker: Some(worker),
        })
    }
    pub fn configure(&self, scope: IndexSettings, paused: bool) -> io::Result<()> {
        self.configure_inner(scope, paused, false)
    }
    fn configure_inner(&self, scope: IndexSettings, paused: bool, purge: bool) -> io::Result<()> {
        if !scope.valid() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let ticket = self.generation.begin();
        self.tx
            .as_ref()
            .unwrap()
            .send(Request {
                purge,
                pending: self.commands.replace(&scope, paused),
                scope,
                paused,
                ticket,
            })
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
    pub fn take(&self) -> Option<FileView> {
        let (ticket, view) = self.latest.lock().unwrap().take()?;
        ticket.current().then_some(view)
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.generation.cancel();
        self.tx.take();
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests;

fn current(root: &Root) -> bool {
    directory_identity(&root.path).is_ok_and(|id| id == root.identity)
}

// Pausing stops enumeration, not authorization checks. Keep each last complete
// snapshot for comparison on resume, but never re-expose an invalidated one.
fn check_paused(view: &mut FileView, private: &Path) -> bool {
    let mut changed = false;
    for row in &mut view.coverage {
        let next = if !covered(&row.root.path, private) && current(&row.root) {
            Phase::Paused
        } else {
            row.verified = false;
            Phase::Offline
        };
        changed |= next != row.phase;
        row.watching = false;
        row.visited = row.entries.len();
        row.phase = next;
    }
    if changed {
        view.revision = view.revision.wrapping_add(1);
    }
    changed
}

fn run(private: PathBuf, rx: &Receiver<Request>, publish: impl Fn(&Ticket, &FileView)) {
    let path = private.join(CACHE);
    let private = flowgo_core::portable::data_boundary(&private);
    let mut scope = None;
    let mut view = FileView::default();
    let mut purged = vec![];
    let mut paused_ticket: Option<Ticket> = None;
    loop {
        let request = if let Some(ticket) = &paused_ticket {
            match rx.recv_timeout(ROOT_CHECK_INTERVAL) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if ticket.current() && check_paused(&mut view, private) {
                        publish(ticket, &view);
                    }
                    continue;
                }
            }
        } else {
            let Ok(request) = rx.recv() else { break };
            request
        };
        paused_ticket = None;
        let Request {
            purge,
            pending,
            scope: config,
            paused,
            ticket,
        } = request;
        if !config.enabled || config.roots.is_empty() {
            scope = None;
            view = FileView {
                cache_failed: !clear(&path),
                ..Default::default()
            };
            publish(&ticket, &view);
            continue;
        }
        if scope.as_ref() != Some(&config) {
            // Apply revocations even if the desktop exits before another scan starts.
            // The file on disk can only describe the previous scope during a live switch.
            let initial = if scope.is_some() {
                Ok(None)
            } else {
                read_cache(&path, &config)
            };
            let cache_error = initial.is_err();
            view = initial.ok().flatten().unwrap_or_else(|| FileView {
                coverage: config
                    .roots
                    .iter()
                    .map(|r| Coverage {
                        root: r.clone(),
                        phase: Phase::Waiting,
                        watching: false,
                        verified: false,
                        visited: 0,
                        updated: 0,
                        entries: Arc::default(),
                    })
                    .collect(),
                cache_failed: !clear(&path),
                gap: cache_error,
                ..Default::default()
            });
            purged = vec![false; config.roots.len()];
            scope = Some(config.clone());
        }
        if purge {
            // The FIFO worker owns the cache. A superseding scan cancels
            // enumeration and publication, never an accepted deletion.
            purged.fill(true);
            view.checkpoints.clear();
            view.cache_failed = maintenance::purge(&path, &config, &view).is_err();
        }
        if !ticket.current() {
            continue;
        }
        if paused {
            check_paused(&mut view, private);
            view.gap = true;
            publish(&ticket, &view);
            paused_ticket = Some(ticket);
            continue;
        }
        let mut signals: Vec<_> = config
            .roots
            .iter()
            .map(|r| {
                if r.path.parent().is_some() && !covered(&r.path, private) && current(r) {
                    ChangeSignal::watch(&r.path).ok()
                } else {
                    None
                }
            })
            .collect();
        let mut dirty = vec![true; signals.len()];
        let mut force: Vec<_> = view
            .coverage
            .iter()
            .zip(&purged)
            .map(|(c, cleared)| *cleared || c.phase == Phase::Ready)
            .collect();
        let mut parents: Vec<std::cell::RefCell<volume::Parents>> =
            (0..signals.len()).map(|_| Default::default()).collect();
        let mut last_poll = Instant::now();
        let mut last_save: Option<Instant> = None;
        let mut pending_save = false;
        // An oversized view fails the same way on every retry. Keep the last
        // sealed cache and stop rewriting until the scope changes.
        let mut oversized = false;
        let has_volumes = config.roots.iter().any(|r| r.path.parent().is_none());
        let mut last_check = Instant::now();
        let mut last_scan = vec![Instant::now(); signals.len()];
        while ticket.current() {
            pending.mark(&config, &mut dirty, &mut force);
            let mut changed = false;
            let mut committed = false;
            let previous_gap = view.gap;
            let mut batch = VecDeque::new();
            for (i, root) in config.roots.iter().enumerate() {
                if !ticket.current() {
                    break;
                }
                if !std::mem::take(&mut dirty[i]) {
                    continue;
                }
                if batch.is_empty()
                    && dirty.get(i + 1) == Some(&true)
                    && volume::cold_pair(&view.coverage[i..i + 2], private)
                {
                    batch = volume::start_pair(
                        &config,
                        i,
                        private,
                        &ticket,
                        &mut parents[i..i + 2],
                        |idx, phase, n| {
                            let row = &mut view.coverage[idx];
                            row.phase = phase;
                            row.visited = n;
                            publish(&ticket, &view);
                        },
                    );
                }
                let prefetched = batch.pop_front();
                let saved = view.journal_checkpoint(&root.identity);
                let row = &mut view.coverage[i];
                let tail = row.phase == Phase::Ready
                    && !force[i]
                    && root.path.parent().is_none()
                    && saved.is_some();
                if covered(&root.path, private) || !current(root) {
                    signals[i] = None;
                    row.visited = row.entries.len();
                    row.phase = Phase::Offline;
                    row.watching = false;
                    row.verified = false;
                    view.gap = true;
                    changed = true;
                    continue;
                }
                // Volume notifications include our own cache and continuous OS writes.
                // Poll the journal instead. Only untracked drives need periodic walks.
                if root.path.parent().is_some() && signals[i].is_none() {
                    signals[i] = ChangeSignal::watch(&root.path).ok();
                }
                row.watching = signals[i].is_some();
                if !tail && prefetched.is_none() {
                    row.phase = Phase::Building;
                    row.visited = 0;
                    publish(&ticket, &view);
                }
                let previous = view.coverage[i].entries.clone();
                let result = prefetched.unwrap_or_else(|| {
                    incremental::Scan {
                        root,
                        scope: &config,
                        private,
                        ticket: &ticket,
                        volume: root.path.parent().is_none().then_some(&parents[i]),
                    }
                    .refresh(&previous, saved, force[i], |phase, n| {
                        if tail && phase == Phase::CatchingUp {
                            return;
                        }
                        let row = &mut view.coverage[i];
                        let step = if phase == Phase::CatchingUp { 8 } else { 2048 };
                        if phase != row.phase || n >= row.visited + step {
                            row.phase = phase;
                            row.visited = n;
                            publish(&ticket, &view);
                        }
                    })
                });
                if !ticket.current() {
                    break;
                }
                if let Ok(incremental::Update {
                    entries,
                    checkpoint,
                    gap,
                }) = result
                    && current(root)
                {
                    if tail
                        && !gap
                        && let Some(cp) = checkpoint
                        && entries.ptr_eq(&previous)
                    {
                        // Changes outside visible parents (including our own
                        // cache writes) need no publication or cache rewrite.
                        view.checkpoints.insert(root.identity.clone(), cp);
                        last_scan[i] = Instant::now();
                        continue;
                    }
                    let stamp = now();
                    if config.history {
                        view.diff(i, &entries, stamp);
                    }
                    view.gap |= gap || (signals[i].is_none() && checkpoint.is_none());
                    // A failed attempt must not turn a requested full rebuild
                    // into a journal replay on the next retry.
                    force[i] = false;
                    purged[i] = false;
                    committed = true;
                    if let Some(cp) = checkpoint {
                        view.checkpoints.insert(root.identity.clone(), cp);
                    } else {
                        view.checkpoints.remove(&root.identity);
                    }
                    let row = &mut view.coverage[i];
                    row.phase = Phase::Ready;
                    row.verified = true;
                    row.updated = stamp;
                    row.visited = entries.len();
                    row.entries = Arc::new(entries);
                } else {
                    let row = &mut view.coverage[i];
                    if row.phase == Phase::CatchingUp {
                        row.visited = row.entries.len();
                    }
                    row.phase = Phase::Failed;
                    row.verified = false;
                    view.gap = true;
                }
                last_scan[i] = Instant::now();
                changed = true;
            }
            if !ticket.current() {
                break;
            }
            if changed {
                view.revision = view.revision.wrapping_add(1);
                // Save completed roots even when a sibling is unavailable. Offline
                // rows retain their last complete entries/cursor, never a half walk.
                // Do not rewrite the same snapshot on every offline retry.
                pending_save |= committed
                    || (!previous_gap && view.gap && view.coverage.iter().any(|c| c.updated != 0));
                if pending_save && !oversized && (!has_volumes || last_save.is_none()) {
                    let disk = maintenance::disk_view(
                        &view,
                        &purged,
                        config.history || config.use_journal,
                    );
                    let result = save_cache(&path, &config, &disk, &ticket);
                    oversized = too_large(&result);
                    view.cache_failed = result.is_err();
                    last_save = Some(Instant::now());
                    pending_save = false;
                }
                publish(&ticket, &view);
            }
            while !dirty.iter().any(|v| *v) && ticket.current() {
                // A sealed snapshot from an earlier cursor remains recoverable.
                // Coalesce busy volume writes, including the final quiet interval.
                if pending_save
                    && !oversized
                    && last_save.is_some_and(|t| t.elapsed() >= cache_interval(view.count()))
                {
                    let disk = maintenance::disk_view(
                        &view,
                        &purged,
                        config.history || config.use_journal,
                    );
                    let result = save_cache(&path, &config, &disk, &ticket);
                    oversized = too_large(&result);
                    let failed = result.is_err();
                    if view.cache_failed != failed {
                        view.cache_failed = failed;
                        publish(&ticket, &view);
                    }
                    last_save = Some(Instant::now());
                    pending_save = false;
                }
                thread::sleep(Duration::from_millis(180));
                pending.mark(&config, &mut dirty, &mut force);
                let poll = last_poll.elapsed() >= JOURNAL_POLL;
                if poll {
                    last_poll = Instant::now();
                }
                let retry = last_check.elapsed() >= ROOT_CHECK_INTERVAL;
                if retry {
                    last_check = Instant::now();
                }
                for (i, signal) in signals.iter_mut().enumerate() {
                    let row = &view.coverage[i];
                    let checkpoint = view
                        .journal_checkpoint(&row.root.identity)
                        .filter(|_| row.phase == Phase::Ready && row.root.path.parent().is_none());
                    if poll
                        && let Some(cp) = checkpoint
                        && let Some(drive) = row.root.drive()
                    {
                        dirty[i] |= journal_window(char::from(drive)).map_or(true, |w| {
                            !w.contains(cp.journal_id, cp.next_usn) || w.end != cp.next_usn
                        });
                    }
                    let sweep = checkpoint.is_none()
                        && last_scan[i].elapsed() >= Duration::from_secs(15 * 60);
                    force[i] |= sweep;
                    if row.phase == Phase::Offline {
                        // A still-absent root must not invalidate a ready sibling's
                        // query results and name index every five seconds.
                        if retry && !covered(&row.root.path, private) && current(&row.root) {
                            dirty[i] = true;
                        }
                        continue;
                    }
                    if sweep
                        || (retry
                            && (!current(&row.root)
                                || (row.root.path.parent().is_some()
                                    && (row.phase != Phase::Ready || signal.is_none()))))
                    {
                        dirty[i] = true;
                    }
                    if let Some(watcher) = signal {
                        match watcher.changed(Duration::ZERO) {
                            Ok(true) => dirty[i] = true,
                            Ok(false) => (),
                            Err(_) => {
                                *signal = None;
                                force[i] = true;
                                dirty[i] = true;
                                view.gap = true;
                            }
                        }
                    }
                }
            }
        }
    }
}
