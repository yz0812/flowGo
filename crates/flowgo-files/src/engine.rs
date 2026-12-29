//! The desktop holds a single worker. Notification handles and all writes stay
//! on this thread. Readers see immutable generations and never scan on demand.
use super::{ChangeSignal, walk, walk_to_disk};
use crate::{
    disk::{DiskSegment, SegmentWriter},
    tree::Snapshot,
};
use std::collections::HashSet;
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
        Arc, Mutex, Weak,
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
const JOURNAL_POLL: Duration = Duration::from_secs(5);
const CACHE_INTERVAL: Duration = Duration::from_secs(300);
const CACHE_INTERVAL_MAX: Duration = Duration::from_secs(60 * 60);
const DELTA_COMPACT_THRESHOLD: usize = 50_000;
const TIMED_COMPACT_MIN_DELTA: usize = 5_000;
const FALLBACK_SWEEP_INTERVAL: Duration = Duration::from_secs(60 * 60);
const JOURNAL_RECOVERY_BASE: Duration = Duration::from_secs(30);
const JOURNAL_RECOVERY_MAX: Duration = Duration::from_secs(10 * 60);

fn journal_recovery_interval(attempts: u32) -> Duration {
    JOURNAL_RECOVERY_BASE
        .saturating_mul(1u32 << attempts.min(10))
        .min(JOURNAL_RECOVERY_MAX)
}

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

use cache::{ManifestCoverage, ManifestRead, ManifestV2};

fn read_cache(path: &Path, scope: &IndexSettings) -> io::Result<Option<FileView>> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let file = match directory_identity(parent)
        .and_then(|id| flowgo_platform::windows::ScopedFile::open(parent, &id, path))
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(seg_dir) = cache::seg_dir_for(path) {
                cache::sweep_seg_dir(&seg_dir, &HashSet::new());
            }
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    read_cache_file(file, path, scope)
}

fn read_cache_file(
    file: flowgo_platform::windows::ScopedFile,
    path: &Path,
    scope: &IndexSettings,
) -> io::Result<Option<FileView>> {
    let manifest = match cache::read_manifest(file)? {
        ManifestRead::Legacy => {
            // Discard legacy v1 cache so the engine rescans cleanly into v2 segments.
            clear(path);
            return Ok(None);
        }
        ManifestRead::V2(m) => m,
    };
    decode_manifest(manifest, cache::seg_dir_for(path).as_deref(), scope)
}

fn decode_manifest(
    mut manifest: ManifestV2,
    seg_dir: Option<&Path>,
    scope: &IndexSettings,
) -> io::Result<Option<FileView>> {
    if manifest.version != 2
        || manifest.scope != *scope
        || manifest.coverage.len() != scope.roots.len()
    {
        return Ok(None);
    }
    if manifest.proof_version == 0 {
        manifest.gap = true;
        manifest.checkpoints.clear();
    } else if manifest.proof_version != 2
        || ((scope.history || scope.use_journal) && !incremental::trusted_manifest(&manifest))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !scope.use_journal {
        manifest.checkpoints.clear();
    }
    let mut previous = None;
    if manifest.changes.len() > HISTORY_LIMIT
        || manifest.sequence == u64::MAX
        || manifest.changes.iter().any(|event| {
            event.sequence == 0
                || event.sequence > manifest.sequence
                || previous
                    .replace(event.sequence)
                    .is_some_and(|n| n <= event.sequence)
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let has_segments = manifest.coverage.iter().any(|c| c.segment.is_some());
    let seg_dir_id = if has_segments {
        let dir = seg_dir.ok_or(io::ErrorKind::InvalidInput)?;
        Some((dir, directory_identity(dir)?))
    } else {
        None
    };

    for (row, root) in manifest.coverage.iter().zip(&scope.roots) {
        if row.root != *root {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if manifest.proof_version != 0
            && let Some(seg_name) = &row.segment
            && !cache::valid_seg_name(seg_name)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }

    let verify_sha = scope.history || scope.use_journal;
    let open_row = |row: &ManifestCoverage| -> io::Result<Option<(String, Arc<DiskSegment>)>> {
        if manifest.proof_version == 0 {
            return Ok(None);
        }
        let Some(seg_name) = &row.segment else {
            return Ok(None);
        };
        let (dir, dir_id) = seg_dir_id.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        let seg_path = dir.join(seg_name);
        let seg_file =
            flowgo_platform::windows::ScopedFile::open(dir, dir_id, &seg_path)?.into_file();
        let seg = DiskSegment::open_file(seg_file, seg_path)?;
        if row.segment_sha256 != Some(seg.content_sha256()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !verify_sha {
            seg.load_names();
        } else if !seg.verify_sha256()? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some((seg_name.clone(), seg)))
    };

    let seg_count = manifest
        .coverage
        .iter()
        .filter(|r| manifest.proof_version != 0 && r.segment.is_some())
        .count();
    let loaded: Vec<io::Result<Option<(String, Arc<DiskSegment>)>>> = if seg_count > 1 {
        thread::scope(|s| {
            let handles: Vec<_> = manifest
                .coverage
                .iter()
                .map(|row| s.spawn(|| open_row(row)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| Err(io::Error::other("segment check failed"))))
                .collect()
        })
    } else {
        manifest.coverage.iter().map(open_row).collect()
    };

    let mut referenced = HashSet::new();
    let mut coverage = Vec::with_capacity(manifest.coverage.len());
    for (row, res) in manifest.coverage.iter().zip(loaded) {
        let mut entries = Snapshot::new();
        let mut updated = row.updated;
        let mut visited = row.visited;
        if manifest.proof_version == 0 {
            updated = 0;
            visited = 0;
        } else if let Some((seg_name, seg)) = res? {
            referenced.insert(seg_name);
            entries = Snapshot::from_disk(seg);
        }
        coverage.push(Coverage {
            root: row.root.clone(),
            phase: Phase::Waiting,
            watching: false,
            verified: false,
            visited,
            updated,
            entries: Arc::new(entries),
        });
    }

    if let Some(dir) = seg_dir {
        cache::sweep_seg_dir(dir, &referenced);
    }

    let stamp = now();
    manifest.changes.retain(|e| {
        scope.history
            && relative(&e.path)
            && stamp.saturating_sub(e.observed) < 7 * 86400
            && scope
                .roots
                .iter()
                .any(|root| root.identity == e.root && !scope.excludes(&root.path.join(&e.path)))
    });
    manifest
        .checkpoints
        .retain(|id, _| scope.roots.iter().any(|root| root.identity == *id));

    let view = FileView {
        revision: manifest.revision,
        coverage,
        changes: Arc::new(manifest.changes),
        gap: manifest.gap
            || scope
                .roots
                .iter()
                .any(|r| !manifest.checkpoints.contains_key(&r.identity)),
        cache_failed: false,
        sequence: manifest.sequence,
        checkpoints: manifest.checkpoints,
    };
    view.warm_up();
    Ok(Some(view))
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
fn too_large<T>(result: &io::Result<T>) -> bool {
    result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::FileTooLarge)
}

#[derive(Default)]
struct SegmentState {
    // A scan can supply a new baseline cursor before the manifest is sealed.
    // Keep the previous manifest's reader separately until the swap succeeds.
    baseline: String,
    checkpoint: Option<JournalCheckpoint>,
    committed: Weak<DiskSegment>,
}

type PersistedSegments = HashMap<String, SegmentState>;

fn retire_segments(persisted: &PersistedSegments, keep: &HashSet<String>) {
    for state in persisted.values() {
        if let Some(seg) = state.committed.upgrade()
            && seg.file_name().is_some_and(|name| !keep.contains(name))
        {
            seg.set_persisted(false);
        }
    }
}

fn save_cache(
    path: &Path,
    scope: &IndexSettings,
    view: &FileView,
    ticket: &Ticket,
) -> io::Result<Vec<Option<Snapshot>>> {
    let mut persisted = PersistedSegments::new();
    save_cache_selective(path, scope, view, &mut persisted, 1, ticket)
}

fn save_cache_selective(
    path: &Path,
    scope: &IndexSettings,
    view: &FileView,
    persisted: &mut PersistedSegments,
    min_compact_delta: usize,
    ticket: &Ticket,
) -> io::Result<Vec<Option<Snapshot>>> {
    let seg_dir = cache::seg_dir_for(path).ok_or(io::ErrorKind::InvalidInput)?;
    let mut keep_names = HashSet::new();
    let mut compacted = vec![None; view.coverage.len()];
    let mut manifest_checkpoints = HashMap::new();
    let mut next_persisted = PersistedSegments::new();

    let mut coverage = Vec::with_capacity(view.coverage.len());
    for (i, row) in view.coverage.iter().enumerate() {
        if !ticket.current() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let current_cp = view.checkpoints.get(&row.root.identity).copied();
        let previous = persisted.get(&row.root.identity);
        let (segment, checkpoint) = if row.entries.is_empty() {
            (None, current_cp)
        } else if let Some((seg, has_delta)) = row.entries.disk_parts()
            && seg.path().parent() == Some(seg_dir.as_path())
            && seg.path().is_file()
            // Upgrade older name-only segments on the next cache save.
            && seg.has_parent_index()?
            && let Some(name) = seg.file_name()
            && (!has_delta
                || (row.entries.delta_len() < min_compact_delta
                    // A later history must not be paired with an older baseline.
                    // Otherwise a restart can report a rename as a second add.
                    && !(scope.history && view.changes.iter().any(|e| e.root == row.root.identity))
                    && previous.is_some_and(|state| state.baseline == name)))
        {
            let cp = if has_delta {
                previous.and_then(|state| state.checkpoint)
            } else {
                current_cp
            };
            (Some(seg.clone()), cp)
        } else {
            fs::create_dir_all(&seg_dir)?;
            let final_path = cache::next_seg_path(&seg_dir, &row.root);
            let mut writer = SegmentWriter::create(final_path, cache::DISK_LIMIT)?;
            for (n, (p, e)) in row.entries.iter().enumerate() {
                if n % 4096 == 0 && !ticket.current() {
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
                writer.push_path(&p, &e)?;
            }
            let new_seg = writer.finish(Some(ticket))?;
            compacted[i] = Some(Snapshot::from_disk(new_seg.clone()));
            (Some(new_seg), current_cp)
        };
        if let Some(cp) = checkpoint {
            manifest_checkpoints.insert(row.root.identity.clone(), cp);
        }
        let (segment, segment_sha256) = if let Some(seg) = segment {
            let name = seg
                .file_name()
                .ok_or(io::ErrorKind::InvalidData)?
                .to_owned();
            keep_names.insert(name.clone());
            next_persisted.insert(
                row.root.identity.clone(),
                SegmentState {
                    baseline: name.clone(),
                    checkpoint,
                    committed: Arc::downgrade(&seg),
                },
            );
            (Some(name), Some(seg.content_sha256()))
        } else {
            (None, None)
        };
        coverage.push(ManifestCoverage {
            root: row.root.clone(),
            phase: row.phase,
            watching: row.watching,
            visited: row.visited,
            updated: row.updated,
            segment,
            segment_sha256,
        });
    }

    let mut manifest = ManifestV2 {
        proof_version: 2,
        proof: Vec::new(),
        version: 2,
        scope: scope.clone(),
        revision: view.revision,
        changes: (*view.changes).clone(),
        gap: view.gap,
        sequence: view.sequence,
        checkpoints: manifest_checkpoints,
        coverage,
    };
    manifest.proof = incremental::seal_manifest(&manifest, ticket)?;

    atomic_write_with(
        path,
        |file| cache::write_manifest(file, &manifest, ticket),
        || ticket.current(),
    )?;

    // Both reused and compacted segments are still held by view or compacted.
    // Until the atomic rename above, a failed write must preserve the old files.
    for state in next_persisted.values() {
        if let Some(seg) = state.committed.upgrade() {
            seg.set_persisted(true);
        }
    }
    retire_segments(persisted, &keep_names);
    *persisted = next_persisted;
    cache::sweep_seg_dir(&seg_dir, &keep_names);
    Ok(compacted)
}

fn clear(path: &Path) -> bool {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        return false;
    }
    cache::seg_dir_for(path).is_none_or(|dir| cache::sweep_seg_dir(&dir, &HashSet::new()))
}

pub fn has_cache(private: &Path) -> bool {
    private.join(CACHE).is_file()
}

pub fn cache_bytes(private: &Path) -> Option<u64> {
    let mut total = 0u64;
    let mut any = false;
    if let Ok(meta) = fs::metadata(private.join(CACHE)) {
        total += meta.len();
        any = true;
    }
    if let Ok(entries) = fs::read_dir(private.join(cache::SEG_DIR)) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                total += meta.len();
                any = true;
            }
        }
    }
    any.then_some(total)
}

#[doc(hidden)]
pub fn read_cached_view_for_test(
    private: &Path,
    scope: &IndexSettings,
) -> io::Result<Option<FileView>> {
    read_cache(&private.join(CACHE), scope)
}

#[doc(hidden)]
pub fn open_v2_for_probe(dir: &Path) -> io::Result<FileView> {
    let dir = std::path::absolute(dir)?;
    let manifest_path = dir.join(CACHE);
    let file = fs::File::open(&manifest_path)?;
    let ManifestRead::V2(manifest) = cache::read_manifest(file)? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let scope = manifest.scope.clone();
    decode_manifest(manifest, Some(&dir.join(cache::SEG_DIR)), &scope)?
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
}

#[doc(hidden)]
pub fn convert_v1_cache_for_probe(v1_cache: &Path, out_dir: &Path) -> io::Result<IndexSettings> {
    #[derive(Deserialize)]
    struct LegacyStored {
        scope: IndexSettings,
        view: FileView,
    }
    fs::create_dir_all(out_dir)?;
    let file = BufReader::new(fs::File::open(v1_cache)?);
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let stored: LegacyStored = if std::io::BufRead::fill_buf(&mut reader)?.first() == Some(&0x1f) {
        let gz = flate2::bufread::GzDecoder::new(reader);
        serde_json::from_reader(BufReader::new(gz))?
    } else {
        serde_json::from_reader(reader)?
    };
    let scope = stored.scope.clone();
    save_cache(
        &out_dir.join(CACHE),
        &scope,
        &stored.view,
        &Generation::default().begin(),
    )?;
    Ok(scope)
}

enum WorkerMsg {
    Configure(Request),
    Wake,
}
trait IntoWorkerMsg {
    fn into_worker_msg(self) -> WorkerMsg;
}
impl IntoWorkerMsg for Request {
    fn into_worker_msg(self) -> WorkerMsg {
        WorkerMsg::Configure(self)
    }
}
impl IntoWorkerMsg for WorkerMsg {
    fn into_worker_msg(self) -> WorkerMsg {
        self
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
    tx: Option<Sender<WorkerMsg>>,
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
                run_messages(private, &rx, publish);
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
            .send(WorkerMsg::Configure(Request {
                purge,
                pending: self.commands.replace(&scope, paused),
                scope,
                paused,
                ticket,
            }))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
    pub(super) fn wake_worker(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(WorkerMsg::Wake);
        }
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

fn apply_compacted(
    view: &mut FileView,
    compacted: Vec<Option<Snapshot>>,
    parents: &mut [std::cell::RefCell<volume::Parents>],
) -> bool {
    let mut updated = false;
    for ((row, next), map) in view.coverage.iter_mut().zip(compacted).zip(parents) {
        if let Some(snap) = next {
            // The directory lookup cache also holds a snapshot of the old segment.
            *map.get_mut() = Default::default();
            row.entries = Arc::new(snap);
            updated = true;
        }
    }
    updated
}

fn persisted_from_view(view: &FileView) -> PersistedSegments {
    let mut out = PersistedSegments::new();
    for row in &view.coverage {
        if let Some((seg, _)) = row.entries.disk_parts()
            && let Some(name) = seg.file_name()
        {
            out.insert(
                row.root.identity.clone(),
                SegmentState {
                    baseline: name.to_owned(),
                    checkpoint: view.checkpoints.get(&row.root.identity).copied(),
                    committed: Arc::downgrade(seg),
                },
            );
        }
    }
    out
}

#[cfg(test)]
fn run(private: PathBuf, rx: &Receiver<Request>, publish: impl Fn(&Ticket, &FileView)) {
    run_messages(private, rx, publish);
}

fn run_messages<M: IntoWorkerMsg>(
    private: PathBuf,
    rx: &Receiver<M>,
    publish: impl Fn(&Ticket, &FileView),
) {
    let path = private.join(CACHE);
    let seg_dir = private.join(cache::SEG_DIR);
    let private = flowgo_core::portable::data_boundary(&private);
    let mut scope = None;
    let mut view = FileView::default();
    let mut persisted = PersistedSegments::new();
    let mut purged = vec![];
    let mut paused_ticket: Option<Ticket> = None;
    let mut queued_request: Option<Request> = None;
    loop {
        let request = if let Some(req) = queued_request.take() {
            req
        } else if let Some(ticket) = &paused_ticket {
            match rx.recv_timeout(ROOT_CHECK_INTERVAL) {
                Ok(msg) => match msg.into_worker_msg() {
                    WorkerMsg::Configure(request) => request,
                    WorkerMsg::Wake => continue,
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if ticket.current() && check_paused(&mut view, private) {
                        publish(ticket, &view);
                    }
                    continue;
                }
            }
        } else {
            match rx.recv() {
                Ok(msg) => match msg.into_worker_msg() {
                    WorkerMsg::Configure(request) => request,
                    WorkerMsg::Wake => continue,
                },
                Err(_) => break,
            }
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
            if !view.cache_failed {
                retire_segments(&persisted, &HashSet::new());
            }
            persisted.clear();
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
            if scope.is_some() && !view.cache_failed {
                retire_segments(&persisted, &HashSet::new());
            }
            persisted = persisted_from_view(&view);
            scope = Some(config.clone());
        }
        if purge {
            // The FIFO worker owns the cache. A superseding scan cancels
            // enumeration and publication, never an accepted deletion.
            purged.fill(true);
            view.checkpoints.clear();
            view.cache_failed = maintenance::purge(&path, &config, &view).is_err();
            if !view.cache_failed {
                retire_segments(&persisted, &HashSet::new());
                persisted.clear();
            }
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
        // Avoid retrying the same oversized view on every journal update.
        let mut oversized = false;
        let has_volumes = config.roots.iter().any(|r| r.path.parent().is_none());
        let mut last_check = Instant::now();
        let mut last_scan = vec![Instant::now(); signals.len()];
        let mut recovery_attempts: Vec<Option<u32>> = vec![None; signals.len()];
        while ticket.current() {
            pending.mark(&config, &mut dirty, &mut force);
            let mut changed = false;
            let mut committed = false;
            let mut baseline_changed = false;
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
                        Some(&seg_dir),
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
                        seg_dir: Some(&seg_dir),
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
                    base_checkpoint,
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
                    if (entries.is_disk() || previous.is_disk())
                        && !entries.same_disk_segment(&previous)
                    {
                        baseline_changed = true;
                        if let Some((seg, _)) = entries.disk_parts()
                            && let Some(name) = seg.file_name()
                            && let Some(base_cp) = base_checkpoint
                        {
                            let state = persisted.entry(root.identity.clone()).or_default();
                            state.baseline = name.to_owned();
                            state.checkpoint = Some(base_cp);
                        }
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
                        recovery_attempts[i] = None;
                    } else {
                        // No replay will rebind this cache to the rebuilt baseline.
                        *parents[i].get_mut() = Default::default();
                        view.checkpoints.remove(&root.identity);
                        recovery_attempts[i] = if config.use_journal && root.path.parent().is_none()
                        {
                            Some(recovery_attempts[i].map_or(0, |n| n.saturating_add(1)))
                        } else {
                            None
                        };
                    }
                    let row = &mut view.coverage[i];
                    row.phase = Phase::Ready;
                    row.verified = true;
                    row.updated = stamp;
                    row.visited = entries.len();
                    row.entries = Arc::new(entries);
                } else {
                    *parents[i].get_mut() = Default::default();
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
                // A full rebuild already wrote a new segment and often has
                // zero delta. Commit the batch now so its predecessor can retire.
                if pending_save
                    && (baseline_changed || (!oversized && (!has_volumes || last_save.is_none())))
                {
                    let disk = maintenance::disk_view(
                        &view,
                        &purged,
                        config.history || config.use_journal,
                    );
                    let result = save_cache_selective(
                        &path,
                        &config,
                        &disk,
                        &mut persisted,
                        DELTA_COMPACT_THRESHOLD,
                        &ticket,
                    );
                    oversized = too_large(&result);
                    view.cache_failed = result.is_err();
                    if let Ok(compacted) = result {
                        apply_compacted(&mut view, compacted, &mut parents);
                    }
                    last_save = Some(Instant::now());
                    pending_save = false;
                }
                publish(&ticket, &view);
            }
            while !dirty.iter().any(|v| *v) && ticket.current() {
                // A sealed snapshot from an earlier cursor remains recoverable.
                // Coalesce busy volume writes, including the final quiet interval.
                let need_compact = view
                    .coverage
                    .iter()
                    .any(|c| c.entries.delta_len() >= DELTA_COMPACT_THRESHOLD);
                let any_timed_eligible = view
                    .coverage
                    .iter()
                    .any(|c| c.entries.delta_len() >= TIMED_COMPACT_MIN_DELTA);
                let timed_elapsed =
                    last_save.is_some_and(|t| t.elapsed() >= cache_interval(view.count()));
                let timed_save = timed_elapsed && any_timed_eligible;
                if pending_save && !oversized && (need_compact || timed_save) {
                    let disk = maintenance::disk_view(
                        &view,
                        &purged,
                        config.history || config.use_journal,
                    );
                    let result = save_cache_selective(
                        &path,
                        &config,
                        &disk,
                        &mut persisted,
                        if need_compact {
                            DELTA_COMPACT_THRESHOLD
                        } else {
                            TIMED_COMPACT_MIN_DELTA
                        },
                        &ticket,
                    );
                    oversized = too_large(&result);
                    let failed = result.is_err();
                    let mut updated = false;
                    if let Ok(compacted) = result {
                        updated = apply_compacted(&mut view, compacted, &mut parents);
                    }
                    if view.cache_failed != failed || updated {
                        view.cache_failed = failed;
                        publish(&ticket, &view);
                    }
                    last_save = Some(Instant::now());
                    pending_save = false;
                } else if timed_elapsed && !any_timed_eligible {
                    last_save = Some(Instant::now());
                }
                let has_dir_signals = signals.iter().any(Option::is_some);
                let mut sleep_dur = if has_dir_signals {
                    Duration::from_millis(250)
                } else {
                    let next_poll = JOURNAL_POLL.saturating_sub(last_poll.elapsed());
                    let next_check = ROOT_CHECK_INTERVAL.saturating_sub(last_check.elapsed());
                    next_poll.min(next_check).max(Duration::from_millis(50))
                };
                if pending_save
                    && !oversized
                    && any_timed_eligible
                    && let Some(t) = last_save
                {
                    let next_save = cache_interval(view.count()).saturating_sub(t.elapsed());
                    sleep_dur = sleep_dur.min(next_save.max(Duration::from_millis(50)));
                }
                match rx.recv_timeout(sleep_dur) {
                    Ok(msg) => match msg.into_worker_msg() {
                        WorkerMsg::Configure(req) => {
                            queued_request = Some(req);
                            break;
                        }
                        WorkerMsg::Wake => {}
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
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
                    let mut sweep = checkpoint.is_none()
                        && last_scan[i].elapsed() >= FALLBACK_SWEEP_INTERVAL;
                    if !sweep
                        && checkpoint.is_none()
                        && config.use_journal
                        && row.phase == Phase::Ready
                        && row.root.path.parent().is_none()
                        && let Some(attempts) = recovery_attempts[i]
                        && last_scan[i].elapsed() >= journal_recovery_interval(attempts)
                    {
                        if row
                            .root
                            .drive()
                            .is_some_and(|drive| journal_window(char::from(drive)).is_ok())
                        {
                            sweep = true;
                        } else {
                            // Volume has no accessible USN journal; fall back to the 60-minute sweep.
                            recovery_attempts[i] = None;
                        }
                    }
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
