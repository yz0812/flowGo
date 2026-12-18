//! Entries come from a scoped snapshot. Explicit folder views also recheck
//! the live identities of the authorized root and current directory.
use super::{Entry, FileView, Phase};
use crate::{
    disk::{BLOCK_SIZE, DiskSegment, META_RECORD_SIZE, cmp_paths, decode_meta, visit_raw_block},
    tree::DiskSnapshot,
};
use flowgo_core::{Ticket, index::Root};
use std::{
    borrow::Cow,
    cell::Cell,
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

struct DiskMetaCell<'a> {
    directory: bool,
    segment: &'a DiskSegment,
    row_id: u32,
    preloaded: Option<&'a [u8]>,
    cached: Cell<Option<Entry>>,
}

impl DiskMetaCell<'_> {
    fn entry(&self) -> std::io::Result<Entry> {
        if let Some(e) = self.cached.get() {
            return Ok(e);
        }
        let e = match self.preloaded {
            Some(slice) => decode_meta(slice)?,
            None => self.segment.read_meta(self.row_id)?,
        };
        self.cached.set(Some(e));
        Ok(e)
    }
}

/// Folder listings already have an Entry. Whole-volume scans can test
/// the directory bit and size directly and leave the date column untouched.
#[derive(Clone, Copy)]
enum Properties<'a> {
    Full(&'a Entry),
    Indexed(&'a crate::tree::Candidate<'a, 'a>),
    Disk(&'a DiskMetaCell<'a>),
}

impl Properties<'_> {
    fn directory(self) -> bool {
        match self {
            Self::Full(e) => e.directory,
            Self::Indexed(i) => i.directory(),
            Self::Disk(d) => d.directory,
        }
    }
    fn size(self) -> u64 {
        match self {
            Self::Full(e) => e.size,
            Self::Indexed(i) => i.size(),
            Self::Disk(d) => d.entry().map_or(0, |e| e.size),
        }
    }
    fn date(self, created: bool) -> Option<SystemTime> {
        let entry = match self {
            Self::Full(e) => *e,
            Self::Indexed(i) => i.entry(),
            Self::Disk(d) => d.entry().ok()?,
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
        .unwrap_or("")
        .to_ascii_lowercase();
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
    values.split_whitespace().any(|x| x == ext)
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
    /// Position in `entries`; within one snapshot this is path order. In a
    /// folder view it is the child position, which is also path order.
    ordinal: usize,
    name: Cow<'a, OsStr>,
    entry: Entry,
    /// Kept for exports, folder views, and disk hits, which know their paths anyway.
    path: Option<PathBuf>,
}
impl Match<'_> {
    fn relative(&self) -> PathBuf {
        match &self.path {
            Some(p) => p.clone(),
            None => self
                .entries
                .nth(self.ordinal)
                .map(|(p, _)| p)
                .unwrap_or_default(),
        }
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
            && self.items.len() > 2 * k.max(64)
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
        let need_meta = request.min_bytes != 0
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
                                entry,
                                path: Some(path),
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
                    let mut emit_item = |path: &Path,
                                         name: &OsStr,
                                         text: Option<&str>,
                                         entry: &Entry,
                                         ordinal: usize|
                     -> Result<(), Error> {
                        if ordinal % CHECK == 0 && !ticket.current() {
                            return Err(Error::Cancelled);
                        }
                        match accept(
                            &expr,
                            &range.root,
                            text,
                            path,
                            Properties::Full(entry),
                            &mut full,
                        ) {
                            None => best.partial = true,
                            Some(false) => (),
                            Some(true) => {
                                if allow(&range.root, path, entry)? {
                                    best.push(Match {
                                        root: &range.root,
                                        entries: &range.entries,
                                        ordinal,
                                        name: Cow::Owned(name.to_owned()),
                                        entry: *entry,
                                        path: Some(path.to_path_buf()),
                                    });
                                }
                            }
                        }
                        Ok(())
                    };
                    match filter {
                        syntax::BlockFilter::All => {
                            let flow = range.entries.visit(|item| match emit_item(
                                item.path,
                                item.name,
                                item.text,
                                item.entry,
                                item.ordinal,
                            ) {
                                Ok(()) => ControlFlow::Continue(()),
                                Err(e) => ControlFlow::Break(e),
                            });
                            if let ControlFlow::Break(e) = flow {
                                return Err(e);
                            }
                        }
                        syntax::BlockFilter::Empty => {
                            for (i, (dk, dv)) in disk.delta.changes.iter().enumerate() {
                                if let Some(entry) = dv {
                                    let name = dk.0.file_name().unwrap_or_default();
                                    emit_item(&dk.0, name, name.to_str(), entry, i)?;
                                }
                            }
                        }
                        syntax::BlockFilter::Blocks(blocks) => {
                            visit_disk_blocks_ordered(
                                disk,
                                &blocks,
                                need_meta,
                                ticket,
                                &mut emit_item,
                            )?;
                        }
                    }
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
                                entry: *item.entry,
                                path: keep_path.then(|| item.path.to_owned()),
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
            enum JobKind {
                Mem(std::ops::Range<usize>),
                DiskRange(std::ops::Range<u32>),
                DiskList(Vec<u32>),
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
            struct OwnedMatch {
                range_idx: usize,
                ordinal: usize,
                name: OsString,
                entry: Entry,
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
            let mut jobs = Vec::new();
            for (range_idx, range) in usable.iter().enumerate() {
                if let Some(disk) = range.entries.disk_snapshot() {
                    if !disk.delta.changes.is_empty() {
                        jobs.push(OwnedJob {
                            range_idx,
                            kind: JobKind::DiskDelta,
                        });
                    }
                    let filter = expr
                        .plan_blocks(&disk.segment, &range.root.path)
                        .unwrap_or(syntax::BlockFilter::All);
                    match filter {
                        syntax::BlockFilter::Empty => {}
                        syntax::BlockFilter::All => {
                            let n = disk.segment.block_count() as u32;
                            for lo in (0..n).step_by(16) {
                                jobs.push(OwnedJob {
                                    range_idx,
                                    kind: JobKind::DiskRange(lo..(lo + 16).min(n)),
                                });
                            }
                        }
                        syntax::BlockFilter::Blocks(blocks) => {
                            for chunk in blocks.chunks(16) {
                                jobs.push(OwnedJob {
                                    range_idx,
                                    kind: JobKind::DiskList(chunk.to_vec()),
                                });
                            }
                        }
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

            let run_worker = move |plan: &Plan| -> Option<OwnedBest> {
                let cmp_owned = |a: &OwnedMatch, b: &OwnedMatch| {
                    let ra = &plan.roots[a.range_idx];
                    let rb = &plan.roots[b.range_idx];
                    let ma = Match {
                        root: &ra.root,
                        entries: &ra.entries,
                        ordinal: a.ordinal,
                        name: Cow::Borrowed(a.name.as_os_str()),
                        entry: a.entry,
                        path: a.path.clone(),
                    };
                    let mb = Match {
                        root: &rb.root,
                        entries: &rb.entries,
                        ordinal: b.ordinal,
                        name: Cow::Borrowed(b.name.as_os_str()),
                        entry: b.entry,
                        path: b.path.clone(),
                    };
                    compare_match(&plan.request, &ma, &mb)
                };
                let mut items: Vec<OwnedMatch> = Vec::new();
                let mut total = 0usize;
                let mut local_partial = false;
                let mut full = PathBuf::new();
                let mut block_buf = Vec::new();
                let mut meta_buf = Vec::new();
                let expr = plan.expr.clone();

                let trim_items = |items: &mut Vec<OwnedMatch>| {
                    if let Some(k) = plan.keep
                        && items.len() > 2 * k.max(64)
                    {
                        if k > 0 {
                            items.select_nth_unstable_by(k - 1, &cmp_owned);
                        }
                        items.truncate(k);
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
                                        Some(true) => {
                                            total += 1;
                                            items.push(OwnedMatch {
                                                range_idx: job.range_idx,
                                                ordinal: item.ordinal,
                                                name: item.name().to_owned(),
                                                entry: item.entry(),
                                                path: plan.keep_path.then(|| item.path.to_owned()),
                                            });
                                            trim_items(&mut items);
                                        }
                                    }
                                    ControlFlow::Continue(())
                                },
                            );
                            if flow.is_break() {
                                return None;
                            }
                        }
                        JobKind::DiskRange(block_ids) => {
                            let Some(disk) = owner.entries.disk_snapshot() else {
                                continue;
                            };
                            let start_block = block_ids.start as usize;
                            let count = (block_ids.end - block_ids.start) as usize;
                            if count > 0
                                && disk
                                    .segment
                                    .read_block_run(start_block, count, &mut block_buf)
                                    .is_ok()
                            {
                                for block_id in block_ids.clone() {
                                    let Some(raw) = disk.segment.block_slice_in_run(
                                        start_block,
                                        block_id as usize,
                                        &block_buf,
                                    ) else {
                                        continue;
                                    };
                                    let mut push_hit = |row_id: u32,
                                                        name: &OsStr,
                                                        entry: Entry,
                                                        path: PathBuf| {
                                        total += 1;
                                        items.push(OwnedMatch {
                                            range_idx: job.range_idx,
                                            ordinal: row_id as usize,
                                            name: name.to_owned(),
                                            entry,
                                            path: Some(path),
                                        });
                                        trim_items(&mut items);
                                    };
                                    if !scan_disk_block_slice(
                                        &owner.root,
                                        disk,
                                        block_id as usize,
                                        raw,
                                        plan.need_meta,
                                        &expr,
                                        &plan.request,
                                        plan.today,
                                        plan.absolute,
                                        &plan.ticket,
                                        &mut local_partial,
                                        &mut push_hit,
                                        &mut full,
                                        &mut meta_buf,
                                    ) {
                                        return None;
                                    }
                                }
                            }
                        }
                        JobKind::DiskList(block_ids) => {
                            let Some(disk) = owner.entries.disk_snapshot() else {
                                continue;
                            };
                            let mut idx = 0usize;
                            while idx < block_ids.len() {
                                let start_block = block_ids[idx] as usize;
                                let mut run_len = 1usize;
                                while idx + run_len < block_ids.len()
                                    && block_ids[idx + run_len] == block_ids[idx + run_len - 1] + 1
                                {
                                    run_len += 1;
                                }
                                if disk
                                    .segment
                                    .read_block_run(start_block, run_len, &mut block_buf)
                                    .is_ok()
                                {
                                    for off in 0..run_len {
                                        let block_id = start_block + off;
                                        let Some(raw) = disk.segment.block_slice_in_run(
                                            start_block,
                                            block_id,
                                            &block_buf,
                                        ) else {
                                            continue;
                                        };
                                        let mut push_hit = |row_id: u32,
                                                            name: &OsStr,
                                                            entry: Entry,
                                                            path: PathBuf| {
                                            total += 1;
                                            items.push(OwnedMatch {
                                                range_idx: job.range_idx,
                                                ordinal: row_id as usize,
                                                name: name.to_owned(),
                                                entry,
                                                path: Some(path),
                                            });
                                            trim_items(&mut items);
                                        };
                                        if !scan_disk_block_slice(
                                            &owner.root,
                                            disk,
                                            block_id,
                                            raw,
                                            plan.need_meta,
                                            &expr,
                                            &plan.request,
                                            plan.today,
                                            plan.absolute,
                                            &plan.ticket,
                                            &mut local_partial,
                                            &mut push_hit,
                                            &mut full,
                                            &mut meta_buf,
                                        ) {
                                            return None;
                                        }
                                    }
                                }
                                idx += run_len;
                            }
                        }
                        JobKind::DiskDelta => {
                            let Some(disk) = owner.entries.disk_snapshot() else {
                                continue;
                            };
                            for (i, (dk, dv)) in disk.delta.changes.iter().enumerate() {
                                if i % CHECK == 0 && !plan.ticket.current() {
                                    return None;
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
                                        total += 1;
                                        items.push(OwnedMatch {
                                            range_idx: job.range_idx,
                                            ordinal: i,
                                            name: name.to_owned(),
                                            entry: *entry,
                                            path: Some(dk.0.clone()),
                                        });
                                        trim_items(&mut items);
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
                Some(OwnedBest {
                    items,
                    total,
                    partial: local_partial,
                })
            };

            let collected = Arc::new(Mutex::new(Vec::with_capacity(workers)));
            if workers <= 1 {
                let res = run_worker(&plan);
                collected.lock().unwrap().push(res);
            } else {
                let helper_count = workers - 1;
                let done = Arc::new((Mutex::new(helper_count), Condvar::new()));
                let pool = QueryPool::global();
                for _ in 0..helper_count {
                    let plan = plan.clone();
                    let collected = collected.clone();
                    let done = done.clone();
                    pool.submit(Box::new(move || {
                        let res = run_worker(&plan);
                        collected.lock().unwrap().push(res);
                        let (lock, cvar) = &*done;
                        let mut rem = lock.lock().unwrap();
                        *rem -= 1;
                        if *rem == 0 {
                            cvar.notify_all();
                        }
                    }));
                }
                let local_res = run_worker(&plan);
                collected.lock().unwrap().push(local_res);
                let (lock, cvar) = &*done;
                let mut rem = lock.lock().unwrap();
                while *rem > 0 {
                    rem = cvar.wait(rem).unwrap();
                }
            }

            let parts = std::mem::take(&mut *collected.lock().unwrap());
            for part in parts {
                let part = part.ok_or(Error::Cancelled)?;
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
                        path: m.path,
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
                visit(Hit {
                    root: m.root.identity.clone(),
                    path: m.root.path.join(m.relative()),
                    entry: m.entry,
                })?;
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
        let items = visible
            .iter()
            .map(|m| Hit {
                root: m.root.identity.clone(),
                path: m.root.path.join(m.relative()),
                entry: m.entry,
            })
            .collect();
        Ok(Page {
            items,
            total,
            partial,
            revision: self.revision,
            elapsed_ms: start.elapsed().as_millis(),
        })
    }
}

struct QueryPool {
    queue: Arc<(Mutex<VecDeque<Box<dyn FnOnce() + Send>>>, Condvar)>,
}

impl QueryPool {
    fn global() -> &'static Self {
        static POOL: OnceLock<QueryPool> = OnceLock::new();
        POOL.get_or_init(|| {
            let queue = Arc::new((
                Mutex::new(VecDeque::<Box<dyn FnOnce() + Send>>::new()),
                Condvar::new(),
            ));
            let count = std::thread::available_parallelism()
                .map_or(1, |n| n.get().clamp(1, 16))
                .saturating_sub(1);
            for _ in 0..count {
                let q = queue.clone();
                let _ = std::thread::Builder::new()
                    .name("flowgo-match".into())
                    .spawn(move || loop {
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
                    });
            }
            QueryPool { queue }
        })
    }

    fn submit(&self, task: Box<dyn FnOnce() + Send>) {
        let (lock, cvar) = &*self.queue;
        lock.lock().unwrap().push_back(task);
        cvar.notify_one();
    }
}

fn compare_match(request: &Request, a: &Match<'_>, b: &Match<'_>) -> std::cmp::Ordering {
    let rev = request.reverse;
    let path = || a.cmp_path(b);
    if request.folder.is_some()
        && request.sort == Sort::Name
        && a.entry.directory != b.entry.directory
    {
        return b.entry.directory.cmp(&a.entry.directory);
    }
    let primary = match request.sort {
        Sort::Name => compare::<&OsStr>(Some(a.name.as_ref()), Some(b.name.as_ref()), rev),
        Sort::Size => compare(
            (!a.entry.directory).then_some(a.entry.size),
            (!b.entry.directory).then_some(b.entry.size),
            rev,
        ),
        Sort::Modified => compare(a.entry.modified, b.entry.modified, rev),
        Sort::Created => compare(a.entry.created, b.entry.created, rev),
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

#[allow(clippy::too_many_arguments)]
fn scan_disk_block_slice(
    root: &Root,
    disk: &DiskSnapshot,
    block_id: usize,
    raw: &[u8],
    need_meta: bool,
    expr: &syntax::Expr,
    request: &Request,
    today: chrono::NaiveDate,
    absolute: bool,
    ticket: &Ticket,
    partial: &mut bool,
    push_hit: &mut impl FnMut(u32, &OsStr, Entry, PathBuf),
    full: &mut PathBuf,
    meta_buf: &mut Vec<u8>,
) -> bool {
    if !ticket.current() {
        return false;
    }
    let base_row = (block_id * BLOCK_SIZE) as u32;
    let row_count = if raw.len() >= 2 {
        u16::from_le_bytes([raw[0], raw[1]]) as usize
    } else {
        0
    };
    meta_buf.clear();
    if need_meta && row_count > 0 {
        let _ = disk.segment.read_meta_range(base_row, row_count, meta_buf);
    }
    let delta_empty = disk.delta.is_empty();
    let mut checked = 0usize;
    let flow = visit_raw_block(block_id, raw, &mut |row| {
        checked += 1;
        if checked % CHECK == 0 && !ticket.current() {
            return ControlFlow::Break(());
        }
        if !delta_empty && disk.delta.override_for(row.path).is_some() {
            return ControlFlow::Continue(());
        }
        let preloaded = if need_meta {
            let off = ((row.row_id - base_row) as usize) * META_RECORD_SIZE;
            meta_buf.get(off..off + META_RECORD_SIZE)
        } else {
            None
        };
        let cell = DiskMetaCell {
            directory: row.directory,
            segment: &disk.segment,
            row_id: row.row_id,
            preloaded,
            cached: Cell::new(None),
        };
        match eval_accept(
            request,
            today,
            absolute,
            expr,
            root,
            row.text,
            row.path,
            Properties::Disk(&cell),
            full,
        ) {
            None => *partial = true,
            Some(false) => (),
            Some(true) => {
                if let Ok(entry) = cell.entry() {
                    push_hit(row.row_id, row.name, entry, row.path.to_path_buf());
                }
            }
        }
        ControlFlow::Continue(())
    });
    !matches!(flow, Ok(ControlFlow::Break(())))
}

fn visit_disk_blocks_ordered(
    disk: &DiskSnapshot,
    blocks: &[u32],
    _need_meta: bool,
    ticket: &Ticket,
    emit: &mut impl FnMut(&Path, &OsStr, Option<&str>, &Entry, usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut delta_iter = disk.delta.changes.iter().peekable();
    let mut block_buf = Vec::new();
    let mut meta_buf = Vec::new();
    let mut ordinal = 0usize;

    for &block_id in blocks {
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        let block_id = block_id as usize;
        if disk.segment.read_block(block_id, &mut block_buf).is_err() {
            continue;
        }
        let base_row = (block_id * BLOCK_SIZE) as u32;
        let row_count = if block_buf.len() >= 2 {
            u16::from_le_bytes([block_buf[0], block_buf[1]]) as usize
        } else {
            0
        };
        meta_buf.clear();
        if row_count > 0 {
            let _ = disk
                .segment
                .read_meta_range(base_row, row_count, &mut meta_buf);
        }
        let mut inner_err: Option<Error> = None;
        let _ = visit_raw_block(block_id, &block_buf, &mut |row| {
            while let Some((dk, _)) = delta_iter.peek() {
                match cmp_paths(&dk.0, row.path) {
                    Ordering::Less => {
                        let (dk, dv) = delta_iter.next().unwrap();
                        if let Some(entry) = dv {
                            let name = dk.0.file_name().unwrap_or_default();
                            if let Err(e) = emit(&dk.0, name, name.to_str(), entry, ordinal) {
                                inner_err = Some(e);
                                return ControlFlow::Break(());
                            }
                            ordinal += 1;
                        }
                    }
                    Ordering::Equal | Ordering::Greater => break,
                }
            }
            let mut exact_override = None;
            if let Some((dk, _)) = delta_iter.peek()
                && cmp_paths(&dk.0, row.path) == Ordering::Equal
            {
                let (_, dv) = delta_iter.next().unwrap();
                exact_override = Some(dv);
            }
            if let Some(ov) = exact_override {
                if let Some(entry) = ov {
                    if let Err(e) = emit(row.path, row.name, row.text, entry, ordinal) {
                        inner_err = Some(e);
                        return ControlFlow::Break(());
                    }
                    ordinal += 1;
                }
                return ControlFlow::Continue(());
            }
            if disk.delta.is_masked_by_removed_subtrees(row.path) {
                return ControlFlow::Continue(());
            }
            let off = ((row.row_id - base_row) as usize) * META_RECORD_SIZE;
            if let Some(slice) = meta_buf.get(off..off + META_RECORD_SIZE)
                && let Ok(entry) = decode_meta(slice)
            {
                if let Err(e) = emit(row.path, row.name, row.text, &entry, ordinal) {
                    inner_err = Some(e);
                    return ControlFlow::Break(());
                }
                ordinal += 1;
            }
            ControlFlow::Continue(())
        });
        if let Some(e) = inner_err {
            return Err(e);
        }
    }
    for (dk, dv) in delta_iter {
        if let Some(entry) = dv {
            let name = dk.0.file_name().unwrap_or_default();
            emit(&dk.0, name, name.to_str(), entry, ordinal)?;
            ordinal += 1;
        }
    }
    Ok(())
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
