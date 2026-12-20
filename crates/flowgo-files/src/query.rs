//! Entries come from a scoped snapshot. Explicit folder views also recheck
//! the live identities of the authorized root and current directory.
use super::{Entry, FileView, Phase};
use crate::{
    disk::{BLOCK_SIZE, META_RECORD_SIZE, cmp_paths, decode_meta},
    tree::DiskSnapshot,
};
use flowgo_core::{Ticket, index::Root};
use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fmt,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Instant, SystemTime},
};

mod suggest;
mod syntax;

use flowgo_core::index::Category::*;
pub use flowgo_core::index::{Category, Request, Sort};

/// Folder listings already have an Entry. Whole-volume scans can test
/// the directory bit and size directly and leave the date column untouched.
#[derive(Clone, Copy)]
enum Properties<'a> {
    Full(&'a Entry),
    Indexed(&'a crate::tree::Candidate<'a, 'a>),
    Disk {
        directory: bool,
        meta: Option<&'a [u8]>,
    },
}

impl Properties<'_> {
    fn directory(self) -> bool {
        match self {
            Self::Full(e) => e.directory,
            Self::Indexed(i) => i.directory(),
            Self::Disk { directory, .. } => directory,
        }
    }
    fn size(self) -> u64 {
        match self {
            Self::Full(e) => e.size,
            Self::Indexed(i) => i.size(),
            Self::Disk { meta, .. } => {
                crate::disk::reader::meta_size(meta.expect("size filter requires metadata"))
            }
        }
    }
    fn date(self, created: bool) -> Option<SystemTime> {
        let entry = match self {
            Self::Full(e) => *e,
            Self::Indexed(i) => i.entry(),
            Self::Disk { meta, .. } => return crate::disk::reader::meta_date(meta?, created),
        };
        if created {
            entry.created
        } else {
            entry.modified
        }
    }
}

fn includes(category: Category, name: &str, e: Properties<'_>) -> bool {
    if category == All {
        return true;
    }
    if e.directory() {
        return category == Folders;
    }
    if category == Files {
        return true;
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let values = match category {
        Code => "rs toml json yaml yml md ini js ts jsx tsx vue go c cpp h cs java py html css sql",
        Document => "txt doc docx pdf md xls xlsx ppt pptx odt csv rtf",
        Archive => "zip rar gz tar 7z bz2 xz",
        Image => "jpg jpeg gif bmp webp png svg avif ico",
        Video => "mp4 mov mkv avi webm m4v",
        Audio => "mp3 wav flac m4a aac ogg",
        Program => "exe com lnk msi",
        _ => return false,
    };
    values
        .split_ascii_whitespace()
        .any(|x| x.eq_ignore_ascii_case(ext))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub root: String,
    pub entry: Entry,
}
impl Hit {
    pub fn as_target(&self) -> flowgo_core::Target {
        use flowgo_core::{Destination, Glyph, Target};
        let (glyph, dest) = if self.entry.directory {
            (Glyph::Folder, Destination::Folder(self.path.clone()))
        } else {
            (Glyph::File, Destination::Document(self.path.clone()))
        };
        Target::new(
            format!("temporary:file:{}", self.path.display()),
            self.name(),
            glyph,
            dest,
            "",
        )
    }
    pub fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("（名称不可显示）")
    }
}
#[derive(Clone, Default, Debug)]
pub struct Page {
    pub items: Vec<Hit>,
    pub total: usize,
    pub partial: bool,
    pub elapsed_ms: u128,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Syntax(usize, &'static str),
    UnknownRoot,
    Unavailable,
    Cancelled,
    Limit,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(n, m) => write!(f, "第 {n} 个条件有误 · {m}"),
            Self::UnknownRoot => f.write_str("当前索引中没有这个目录或别名"),
            Self::Unavailable => f.write_str("指定目录尚未就绪或已离线"),
            Self::Cancelled => f.write_str("查询已取消"),
            Self::Limit => f.write_str("超出表达式长度、层数或分页限制"),
        }
    }
}
impl std::error::Error for Error {}

struct Match<'a> {
    root: &'a Root,
    entries: &'a crate::Snapshot,
    /// Memory ordinal or immutable disk row ID. Filtered and folder views
    /// always carry both the relative path and the full entry.
    ordinal: usize,
    name: Cow<'a, OsStr>,
    /// Only disk rows sorted by name or path can defer the metadata read.
    entry: Option<Entry>,
    /// Kept for exports, folder views, and disk hits, which know their paths anyway.
    path: Option<Cow<'a, Path>>,
}
impl Match<'_> {
    fn relative(&self) -> Cow<'_, Path> {
        match &self.path {
            Some(p) => Cow::Borrowed(p),
            None => Cow::Owned(
                self.entries
                    .nth(self.ordinal)
                    .map(|(p, _)| p)
                    .unwrap_or_default(),
            ),
        }
    }

    fn hit(&self) -> Result<Hit, Error> {
        let entry = match self.entry {
            Some(entry) => entry,
            None => self
                .entries
                .disk_snapshot()
                .ok_or(Error::Unavailable)?
                .segment
                .read_meta(self.ordinal as u32)
                .map_err(|_| Error::Unavailable)?,
        };
        Ok(Hit {
            root: self.root.identity.clone(),
            path: self.root.path.join(self.relative()),
            entry,
        })
    }

    fn cmp_path(&self, other: &Self) -> std::cmp::Ordering {
        self.root.path.cmp(&other.root.path).then_with(|| {
            if std::ptr::eq(self.entries, other.entries)
                && !self.entries.is_disk()
                && self.path.is_none()
                && other.path.is_none()
            {
                self.ordinal.cmp(&other.ordinal)
            } else {
                cmp_paths(&self.relative(), &other.relative())
            }
        })
    }
}
fn compare<T: Ord>(a: Option<T>, b: Option<T>, rev: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) if rev => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Equal,
    }
}

/// Rows per parallel work item. Small enough to balance uneven roots,
/// large enough that skipping to the start stays negligible.
const CHUNK: usize = if cfg!(test) { 1 << 6 } else { 1 << 17 };
const CHECK: usize = 4096;

/// The best `keep` matches seen so far, plus a count of all of them.
/// Memory stays bounded by about twice the requested window.
struct Best<'a, F> {
    keep: Option<usize>,
    cmp: F,
    items: Vec<Match<'a>>,
    total: usize,
    partial: bool,
}
impl<'a, F: Fn(&Match<'a>, &Match<'a>) -> std::cmp::Ordering> Best<'a, F> {
    fn push(&mut self, m: Match<'a>) {
        self.total += 1;
        self.items.push(m);
        if let Some(k) = self.keep
            && self.items.len() > k.max(64).saturating_mul(2)
        {
            self.trim(k);
        }
    }
    fn trim(&mut self, k: usize) {
        if self.items.len() > k {
            if k > 0 {
                self.items.select_nth_unstable_by(k - 1, &self.cmp);
            }
            self.items.truncate(k);
        }
    }
}

type Allow<'f> = &'f mut dyn FnMut(&Root, &Path, &Entry) -> Result<bool, Error>;

impl FileView {
    pub fn search(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
    ) -> Result<Page, Error> {
        self.ordered(request, clock, ticket, None, None)
    }

    /// Additional caller policy is evaluated before aggregation, ordering and pagination.
    pub fn search_filtered(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
        mut allow: impl FnMut(&Root, &Path, &Entry) -> Result<bool, Error>,
    ) -> Result<Page, Error> {
        self.ordered(request, clock, ticket, Some(&mut allow), None)
    }

    /// Stream a single ordered snapshot. No page-by-page rescans or change to
    /// the public search limit. The caller refuses partial or changed scopes.
    pub fn visit_export(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
        mut visit: impl FnMut(Hit) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.ordered(request, clock, ticket, None, Some(&mut visit))
            .map(|_| ())
    }

    fn ordered(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
        mut allow: Option<Allow<'_>>,
        mut export: Option<&mut dyn FnMut(Hit) -> Result<(), Error>>,
    ) -> Result<Page, Error> {
        let start = Instant::now();
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        if !(1..=2000).contains(&request.limit) {
            return Err(Error::Limit);
        }
        self.verify_folder(request)?;
        let (alias, expr) = syntax::parse(&request.input, clock)?;
        let today = chrono::DateTime::<chrono::Local>::from(clock).date_naive();
        let absolute = expr.needs_path();
        let mut roots = 0;
        let mut usable = Vec::new();
        let mut partial = false;
        for range in &self.coverage {
            if alias
                .as_ref()
                .is_some_and(|a| *a != range.root.alias.to_lowercase())
                || request
                    .root
                    .as_ref()
                    .is_some_and(|id| *id != range.root.identity)
            {
                continue;
            }
            roots += 1;
            partial |= range.phase != Phase::Ready;
            if range.visible() {
                usable.push(range);
            }
        }
        if roots == 0 {
            return Err(Error::UnknownRoot);
        }
        if usable.is_empty() {
            return Err(Error::Unavailable);
        }
        let cmp = |a: &Match<'_>, b: &Match<'_>| compare_match(request, a, b);
        let accept = |expr: &syntax::Expr,
                      root: &Root,
                      name: Option<&str>,
                      path: &Path,
                      entry: Properties<'_>,
                      full: &mut PathBuf| {
            eval_accept(
                request, today, absolute, expr, root, name, path, entry, full,
            )
        };
        let with_paths = absolute || export.is_some();
        let keep = if export.is_some() {
            None
        } else {
            Some(request.offset.saturating_add(request.limit))
        };
        let new_best = || Best {
            keep,
            cmp,
            items: Vec::new(),
            total: 0,
            partial: false,
        };
        let need_meta = export.is_some()
            || request.min_bytes != 0
            || request.modified_days != 0
            || expr.needs_meta()
            || matches!(request.sort, Sort::Size | Sort::Modified | Sort::Created);
        let keep_path = export.is_some();
        let mut best = new_best();
        let mut full = PathBuf::new();

        if let Some(folder) = &request.folder {
            // One level only: enumerate the folder's children directly.
            for range in &usable {
                let parent = folder.relative.as_path();
                for (i, (name, entry)) in range.entries.children(parent).enumerate() {
                    if i % CHECK == 0 && !ticket.current() {
                        return Err(Error::Cancelled);
                    }
                    let path = parent.join(&*name);
                    match accept(
                        &expr,
                        &range.root,
                        name.to_str(),
                        &path,
                        Properties::Full(&entry),
                        &mut full,
                    ) {
                        None => best.partial = true,
                        Some(false) => (),
                        Some(true) => {
                            if let Some(allow) = allow.as_deref_mut()
                                && !allow(&range.root, &path, &entry)?
                            {
                                continue;
                            }
                            best.push(Match {
                                root: &range.root,
                                entries: &range.entries,
                                ordinal: i,
                                name,
                                entry: Some(entry),
                                path: Some(Cow::Owned(path)),
                            });
                        }
                    }
                }
            }
        } else if let Some(allow) = allow {
            // Caller policy is FnMut: evaluate it on one thread, in order.
            for range in &usable {
                if let Some(disk) = range.entries.disk_snapshot() {
                    let filter = expr
                        .plan_blocks(&disk.segment, &range.root.path)
                        .unwrap_or(syntax::BlockFilter::All);
                    let scan = DiskScan {
                        disk,
                        root: &range.root,
                        request,
                        expr: &expr,
                        today,
                        absolute,
                        need_meta: true,
                        ticket,
                    };
                    let incomplete = scan.ordered(&filter, |path, name, entry| {
                        if allow(&range.root, path, &entry)? {
                            best.push(Match {
                                root: &range.root,
                                entries: &range.entries,
                                ordinal: best.total,
                                name: Cow::Owned(name.to_owned()),
                                entry: Some(entry),
                                path: Some(Cow::Owned(path.to_path_buf())),
                            });
                        }
                        Ok(())
                    })?;
                    best.partial |= incomplete;
                    continue;
                }
                let flow = range.entries.visit(|item| {
                    if item.ordinal % CHECK == 0 && !ticket.current() {
                        return std::ops::ControlFlow::Break(Err::<(), _>(Error::Cancelled));
                    }
                    match accept(
                        &expr,
                        &range.root,
                        item.text,
                        item.path,
                        Properties::Full(item.entry),
                        &mut full,
                    ) {
                        None => best.partial = true,
                        Some(false) => (),
                        Some(true) => match allow(&range.root, item.path, item.entry) {
                            Ok(true) => best.push(Match {
                                root: &range.root,
                                entries: &range.entries,
                                ordinal: item.ordinal,
                                name: Cow::Owned(item.name.to_owned()),
                                entry: Some(*item.entry),
                                path: keep_path.then(|| Cow::Owned(item.path.to_owned())),
                            }),
                            Ok(false) => (),
                            Err(e) => return std::ops::ControlFlow::Break(Err(e)),
                        },
                    }
                    std::ops::ControlFlow::Continue(())
                });
                if let std::ops::ControlFlow::Break(Err(e)) = flow {
                    return Err(e);
                }
            }
        } else {
            // Unrestricted: scan fixed ordinal chunks or disk block batches using the persistent pool.
            struct OwnedMatch {
                range_idx: usize,
                ordinal: usize,
                name: OsString,
                entry: Option<Entry>,
                path: Option<PathBuf>,
            }
            struct OwnedBest {
                items: Vec<OwnedMatch>,
                total: usize,
                partial: bool,
            }
            struct Plan {
                roots: Vec<OwnedRoot>,
                jobs: Vec<OwnedJob>,
                next: std::sync::atomic::AtomicUsize,
                request: Request,
                expr: syntax::Expr,
                today: chrono::NaiveDate,
                absolute: bool,
                with_paths: bool,
                need_meta: bool,
                keep_path: bool,
                keep: Option<usize>,
                ticket: Ticket,
            }

            let owned_roots: Vec<OwnedRoot> = usable
                .iter()
                .map(|r| OwnedRoot {
                    root: r.root.clone(),
                    entries: r.entries.clone(),
                })
                .collect();
            let jobs = plan_jobs(&owned_roots, |disk, root| {
                expr.plan_blocks(&disk.segment, &root.path)
                    .unwrap_or(syntax::BlockFilter::All)
            });
            let workers = std::thread::available_parallelism()
                .map_or(1, |n| n.get().clamp(1, 16))
                .min(jobs.len().max(1));
            let plan = Arc::new(Plan {
                roots: owned_roots,
                jobs,
                next: std::sync::atomic::AtomicUsize::new(0),
                request: request.clone(),
                expr,
                today,
                absolute,
                with_paths,
                need_meta,
                keep_path,
                keep,
                ticket: ticket.clone(),
            });

            let run_worker = move |plan: &Plan| -> Result<OwnedBest, Error> {
                let cmp_owned = |a: &OwnedMatch, b: &OwnedMatch| {
                    let ra = &plan.roots[a.range_idx];
                    let rb = &plan.roots[b.range_idx];
                    let ma = Match {
                        root: &ra.root,
                        entries: &ra.entries,
                        ordinal: a.ordinal,
                        name: Cow::Borrowed(a.name.as_os_str()),
                        entry: a.entry,
                        path: a.path.as_deref().map(Cow::Borrowed),
                    };
                    let mb = Match {
                        root: &rb.root,
                        entries: &rb.entries,
                        ordinal: b.ordinal,
                        name: Cow::Borrowed(b.name.as_os_str()),
                        entry: b.entry,
                        path: b.path.as_deref().map(Cow::Borrowed),
                    };
                    compare_match(&plan.request, &ma, &mb)
                };
                let mut items: Vec<OwnedMatch> = Vec::new();
                let mut total = 0usize;
                let mut local_partial = false;
                let mut full = PathBuf::new();
                let mut buffers = ScanBuffers::default();
                let expr = plan.expr.clone();

                // After a trim the k-th item bounds the retained window. Count
                // every match but skip copying names and paths that cannot enter it.
                let mut cutoff: Option<usize> = None;
                let mut record = |range_idx: usize,
                                  ordinal: usize,
                                  name: &OsStr,
                                  entry: Option<Entry>,
                                  path: Option<&Path>| {
                    total += 1;
                    if plan.request.sort == Sort::Name
                        && let Some(i) = cutoff
                        && compare(
                            Some(name),
                            Some(items[i].name.as_os_str()),
                            plan.request.reverse,
                        ) == Ordering::Greater
                    {
                        return;
                    }
                    items.push(OwnedMatch {
                        range_idx,
                        ordinal,
                        name: name.to_owned(),
                        entry,
                        path: path.map(Path::to_owned),
                    });
                    if let Some(k) = plan.keep
                        && items.len() > k.max(64).saturating_mul(2)
                    {
                        items.select_nth_unstable_by(k - 1, &cmp_owned);
                        items.truncate(k);
                        cutoff = Some(k - 1);
                    }
                };

                loop {
                    let n = plan.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = plan.jobs.get(n) else {
                        break;
                    };
                    let owner = &plan.roots[job.range_idx];
                    match &job.kind {
                        JobKind::Mem(rows) => {
                            let flow = owner.entries.visit_candidates(
                                rows.clone(),
                                plan.with_paths,
                                |item| {
                                    if item.ordinal % CHECK == 0 && !plan.ticket.current() {
                                        return ControlFlow::Break(());
                                    }
                                    match eval_accept(
                                        &plan.request,
                                        plan.today,
                                        plan.absolute,
                                        &expr,
                                        &owner.root,
                                        item.text(),
                                        item.path,
                                        Properties::Indexed(&item),
                                        &mut full,
                                    ) {
                                        None => local_partial = true,
                                        Some(false) => (),
                                        Some(true) => record(
                                            job.range_idx,
                                            item.ordinal,
                                            item.name(),
                                            Some(item.entry()),
                                            plan.keep_path.then_some(item.path),
                                        ),
                                    }
                                    ControlFlow::Continue(())
                                },
                            );
                            if flow.is_break() {
                                return Err(Error::Cancelled);
                            }
                        }
                        JobKind::DiskRange(block_ids) => {
                            let scan = DiskScan {
                                disk: owner.entries.disk_snapshot().ok_or(Error::Unavailable)?,
                                root: &owner.root,
                                request: &plan.request,
                                expr: &expr,
                                today: plan.today,
                                absolute: plan.absolute,
                                need_meta: plan.need_meta,
                                ticket: &plan.ticket,
                            };
                            scan.run(
                                block_ids.clone(),
                                &mut buffers,
                                &mut local_partial,
                                |id, name, entry, path| {
                                    record(job.range_idx, id as usize, name, entry, Some(path));
                                    Ok(())
                                },
                            )?;
                        }
                        JobKind::DiskDelta => {
                            let Some(disk) = owner.entries.disk_snapshot() else {
                                continue;
                            };
                            for (i, (dk, dv)) in disk.delta.changes.iter().enumerate() {
                                if i % CHECK == 0 && !plan.ticket.current() {
                                    return Err(Error::Cancelled);
                                }
                                let Some(entry) = dv else { continue };
                                let name = dk.0.file_name().unwrap_or_default();
                                match eval_accept(
                                    &plan.request,
                                    plan.today,
                                    plan.absolute,
                                    &expr,
                                    &owner.root,
                                    name.to_str(),
                                    &dk.0,
                                    Properties::Full(entry),
                                    &mut full,
                                ) {
                                    None => local_partial = true,
                                    Some(false) => (),
                                    Some(true) => {
                                        record(job.range_idx, i, name, Some(*entry), Some(&dk.0))
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(k) = plan.keep
                    && items.len() > k
                {
                    if k > 0 {
                        items.select_nth_unstable_by(k - 1, &cmp_owned);
                    }
                    items.truncate(k);
                }
                Ok(OwnedBest {
                    items,
                    total,
                    partial: local_partial,
                })
            };

            let parts = QueryPool::run(workers, move || run_worker(&plan))?;
            for part in parts {
                let part = part?;
                best.total += part.total;
                best.partial |= part.partial;
                for m in part.items {
                    let owner = usable[m.range_idx];
                    best.items.push(Match {
                        root: &owner.root,
                        entries: &owner.entries,
                        ordinal: m.ordinal,
                        name: Cow::Owned(m.name),
                        entry: m.entry,
                        path: m.path.map(Cow::Owned),
                    });
                }
                if let Some(k) = keep {
                    best.trim(k);
                }
            }
        }
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        partial |= best.partial;
        let total = best.total;
        let mut hits = best.items;
        if let Some(visit) = export.as_mut() {
            if partial {
                return Err(Error::Unavailable);
            }
            hits.sort_unstable_by(cmp);
            self.verify_folder(request)?;
            for m in hits {
                if !ticket.current() {
                    return Err(Error::Cancelled);
                }
                visit(m.hit()?)?;
            }
            return Ok(Page {
                total,
                revision: self.revision,
                ..Default::default()
            });
        }
        let first = request.offset.min(hits.len());
        let end = first.saturating_add(request.limit).min(hits.len());
        if end < hits.len() {
            hits.select_nth_unstable_by(end, cmp);
        }
        if first != 0 && first < end {
            hits[..end].select_nth_unstable_by(first, cmp);
        }
        let visible = &mut hits[first..end];
        visible.sort_unstable_by(cmp);
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        self.verify_folder(request)?;
        let mut items = Vec::with_capacity(visible.len());
        for m in visible {
            if !ticket.current() {
                return Err(Error::Cancelled);
            }
            items.push(m.hit()?);
        }
        Ok(Page {
            items,
            total,
            partial,
            revision: self.revision,
            elapsed_ms: start.elapsed().as_millis(),
        })
    }
}

enum JobKind {
    Mem(std::ops::Range<usize>),
    DiskRange(std::ops::Range<usize>),
    DiskDelta,
}
struct OwnedJob {
    range_idx: usize,
    kind: JobKind,
}
struct OwnedRoot {
    root: Root,
    entries: Arc<crate::Snapshot>,
}

fn plan_jobs(
    roots: &[OwnedRoot],
    blocks: impl Fn(&DiskSnapshot, &Root) -> syntax::BlockFilter,
) -> Vec<OwnedJob> {
    let mut jobs = Vec::new();
    for (range_idx, range) in roots.iter().enumerate() {
        if let Some(disk) = range.entries.disk_snapshot() {
            if !disk.delta.changes.is_empty() {
                jobs.push(OwnedJob {
                    range_idx,
                    kind: JobKind::DiskDelta,
                });
            }
            let filter = blocks(disk, &range.root);
            for run in filter.runs(disk.segment.block_count()) {
                jobs.push(OwnedJob {
                    range_idx,
                    kind: JobKind::DiskRange(run),
                });
            }
        } else {
            for lo in (0..range.entries.len()).step_by(CHUNK) {
                jobs.push(OwnedJob {
                    range_idx,
                    kind: JobKind::Mem(lo..(lo + CHUNK).min(range.entries.len())),
                });
            }
        }
    }

    jobs
}

type QueryTask = Box<dyn FnOnce() + Send>;

struct QueryPool {
    queue: Arc<(Mutex<VecDeque<QueryTask>>, Condvar)>,
    helpers: usize,
}

impl QueryPool {
    // The caller always participates. A closed channel reports an unavailable
    // worker instead of leaving the caller waiting on a completion counter.
    fn run<T: Send + 'static>(
        workers: usize,
        work: impl Fn() -> T + Send + Sync + 'static,
    ) -> Result<Vec<T>, Error> {
        if workers <= 1 {
            return Ok(vec![work()]);
        }
        let pool = Self::global();
        let workers = workers.min(pool.helpers + 1);
        let work = Arc::new(work);
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 1..workers {
            let work = work.clone();
            let tx = tx.clone();
            pool.submit(Box::new(move || {
                let _ = tx.send(work());
            }));
        }
        drop(tx);
        let mut parts = Vec::with_capacity(workers);
        parts.push(work());
        for _ in 1..workers {
            parts.push(rx.recv().map_err(|_| Error::Unavailable)?);
        }
        Ok(parts)
    }

    fn global() -> &'static Self {
        static POOL: OnceLock<QueryPool> = OnceLock::new();
        POOL.get_or_init(|| {
            let queue = Arc::new((Mutex::new(VecDeque::<QueryTask>::new()), Condvar::new()));
            let count = std::thread::available_parallelism()
                .map_or(1, |n| n.get().clamp(1, 16))
                .saturating_sub(1);
            let mut helpers = 0;
            for _ in 0..count {
                let q = queue.clone();
                let worker = std::thread::Builder::new()
                    .name("flowgo-match".into())
                    .spawn(move || {
                        loop {
                            let task = {
                                let (lock, cvar) = &*q;
                                let mut guard = lock.lock().unwrap();
                                while guard.is_empty() {
                                    guard = cvar.wait(guard).unwrap();
                                }
                                guard.pop_front()
                            };
                            if let Some(run) = task {
                                run();
                            }
                        }
                    });
                if worker.is_ok() {
                    helpers += 1;
                }
            }
            QueryPool { queue, helpers }
        })
    }

    fn submit(&self, task: QueryTask) {
        let (lock, cvar) = &*self.queue;
        lock.lock().unwrap().push_back(task);
        cvar.notify_one();
    }
}

fn compare_match(request: &Request, a: &Match<'_>, b: &Match<'_>) -> std::cmp::Ordering {
    let rev = request.reverse;
    let path = || a.cmp_path(b);
    // These fields are always available for a folder view and metadata sorts.
    let left = || a.entry.as_ref().expect("sort requires metadata");
    let right = || b.entry.as_ref().expect("sort requires metadata");
    if request.folder.is_some()
        && request.sort == Sort::Name
        && left().directory != right().directory
    {
        return right().directory.cmp(&left().directory);
    }
    let primary = match request.sort {
        Sort::Name => compare::<&OsStr>(Some(a.name.as_ref()), Some(b.name.as_ref()), rev),
        Sort::Size => compare(
            (!left().directory).then_some(left().size),
            (!right().directory).then_some(right().size),
            rev,
        ),
        Sort::Modified => compare(left().modified, right().modified, rev),
        Sort::Created => compare(left().created, right().created, rev),
        Sort::Path if rev => path().reverse(),
        Sort::Path => path(),
    };
    primary
        .then_with(path)
        .then_with(|| a.root.identity.cmp(&b.root.identity))
}

#[allow(clippy::too_many_arguments)]
fn eval_accept(
    request: &Request,
    today: chrono::NaiveDate,
    absolute: bool,
    expr: &syntax::Expr,
    root: &Root,
    name: Option<&str>,
    path: &Path,
    entry: Properties<'_>,
    full: &mut PathBuf,
) -> Option<bool> {
    if request.min_bytes != 0 && entry.size() < request.min_bytes {
        return Some(false);
    }
    if request.modified_days != 0
        && !entry.date(false).is_some_and(|t| {
            let days = (today - chrono::DateTime::<chrono::Local>::from(t).date_naive()).num_days();
            (0..i64::from(request.modified_days)).contains(&days)
        })
    {
        return Some(false);
    }
    // None: a name that cannot be matched, which makes the page partial.
    let name = name?;
    if !includes(request.category, name, entry) {
        return Some(false);
    }
    let path = if absolute {
        full.as_mut_os_string().clear();
        full.push(&root.path);
        full.push(path);
        full.as_path()
    } else {
        path
    };
    Some(expr.test(name, path, entry))
}

#[derive(Default)]
struct ScanBuffers {
    blocks: Vec<u8>,
    metadata: Vec<u8>,
    full: PathBuf,
}

struct DiskScan<'a> {
    disk: &'a DiskSnapshot,
    root: &'a Root,
    request: &'a Request,
    expr: &'a syntax::Expr,
    today: chrono::NaiveDate,
    absolute: bool,
    need_meta: bool,
    ticket: &'a Ticket,
}

impl DiskScan<'_> {
    fn run(
        &self,
        run: std::ops::Range<usize>,
        buffers: &mut ScanBuffers,
        partial: &mut bool,
        mut emit: impl FnMut(u32, &OsStr, Option<Entry>, &Path) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !self.ticket.current() {
            return Err(Error::Cancelled);
        }
        let segment = &self.disk.segment;
        segment
            .read_block_run(run.start, run.len(), &mut buffers.blocks)
            .map_err(|_| Error::Unavailable)?;
        let first_row = run.start * BLOCK_SIZE;
        let end = (run.end * BLOCK_SIZE).min(segment.row_count());
        if self.need_meta {
            segment
                .read_meta_range(first_row as u32, end - first_row, &mut buffers.metadata)
                .map_err(|_| Error::Unavailable)?;
        }
        for block_id in run.clone() {
            if !self.ticket.current() {
                return Err(Error::Cancelled);
            }
            let raw = segment
                .block_slice_in_run(run.start, block_id, &buffers.blocks)
                .ok_or(Error::Unavailable)?;
            let count = (end - block_id * BLOCK_SIZE).min(BLOCK_SIZE);
            if raw.get(..2) != Some(&(count as u16).to_le_bytes()[..]) {
                return Err(Error::Unavailable);
            }
            let flow = crate::disk::reader::visit_block_names(block_id, raw, &mut |mut row| {
                let meta = self.need_meta.then(|| {
                    let off = (row.row_id as usize - first_row) * META_RECORD_SIZE;
                    &buffers.metadata[off..off + META_RECORD_SIZE]
                });
                let path = if self.absolute {
                    row.path.get()
                } else {
                    Path::new("")
                };
                let accepted = eval_accept(
                    self.request,
                    self.today,
                    self.absolute,
                    self.expr,
                    self.root,
                    row.text,
                    path,
                    Properties::Disk {
                        directory: row.directory,
                        meta,
                    },
                    &mut buffers.full,
                );
                if accepted == Some(false) {
                    return ControlFlow::Continue(());
                }
                // Overrides are visited separately. Only resolve the path and
                // consult the delta after the inexpensive name/column tests.
                let path = row.path.get();
                if self.disk.delta.override_for(path).is_some() {
                    return ControlFlow::Continue(());
                }
                if accepted.is_none() {
                    *partial = true;
                } else {
                    let Ok(entry) = meta.map(decode_meta).transpose() else {
                        return ControlFlow::Break(Error::Unavailable);
                    };
                    if let Err(e) = emit(row.row_id, row.name, entry, path) {
                        return ControlFlow::Break(e);
                    }
                }
                ControlFlow::Continue(())
            })
            .map_err(|_| Error::Unavailable)?;
            if let ControlFlow::Break(e) = flow {
                return Err(e);
            }
        }
        Ok(())
    }

    // Policy callbacks may be stateful. Merge delta records with matching
    // segment rows in component order, including keys in skipped blocks.
    fn ordered(
        &self,
        filter: &syntax::BlockFilter,
        mut emit: impl FnMut(&Path, &OsStr, Entry) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut delta = self.disk.delta.changes.iter().peekable();
        let mut delta_partial = false;
        let mut full = PathBuf::new();
        let mut merge = |hit: Option<(&Path, &OsStr, Entry)>| -> Result<(), Error> {
            while let Some((key, _)) = delta.peek() {
                if let Some((path, ..)) = hit
                    && cmp_paths(&key.0, path) != Ordering::Less
                {
                    break;
                }
                if !self.ticket.current() {
                    return Err(Error::Cancelled);
                }
                let (key, entry) = delta.next().unwrap();
                if let Some(entry) = entry {
                    let name = key.0.file_name().unwrap_or_default();
                    match eval_accept(
                        self.request,
                        self.today,
                        self.absolute,
                        self.expr,
                        self.root,
                        name.to_str(),
                        &key.0,
                        Properties::Full(entry),
                        &mut full,
                    ) {
                        None => delta_partial = true,
                        Some(false) => (),
                        Some(true) => emit(&key.0, name, *entry)?,
                    }
                }
            }
            if let Some((path, name, entry)) = hit {
                emit(path, name, entry)?;
            }
            Ok(())
        };
        let mut partial = false;
        let mut buffers = ScanBuffers::default();
        for run in filter.runs(self.disk.segment.block_count()) {
            self.run(run, &mut buffers, &mut partial, |_, name, entry, path| {
                merge(Some((path, name, entry.ok_or(Error::Unavailable)?)))
            })?;
        }
        merge(None)?;
        Ok(partial || delta_partial)
    }
}

pub struct NameFilter(syntax::Expr);
impl NameFilter {
    pub fn parse(text: &str, clock: SystemTime) -> Result<Self, Error> {
        let (alias, expression) = syntax::parse(text, clock)?;
        if alias.is_some() {
            return Err(Error::UnknownRoot);
        }
        Ok(Self(expression))
    }
    pub fn matches(&self, path: &Path, entry: &Entry) -> bool {
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| self.0.test(name, path, Properties::Full(entry)))
    }
}

#[cfg(test)]
mod tests;
