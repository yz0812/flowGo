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
    ffi::OsStr,
    fmt,
    ops::ControlFlow,
    path::{Path, PathBuf},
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
        let cmp = |a: &Match<'_>, b: &Match<'_>| {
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
        };
        // Everything the filter needs except the caller policy.
        let accept = |expr: &syntax::Expr,
                      root: &Root,
                      name: Option<&str>,
                      path: &Path,
                      entry: Properties<'_>,
                      full: &mut PathBuf| {
            if request.min_bytes != 0 && entry.size() < request.min_bytes {
                return Some(false);
            }
            if request.modified_days != 0
                && !entry.date(false).is_some_and(|t| {
                    let days = (today - chrono::DateTime::<chrono::Local>::from(t).date_naive())
                        .num_days();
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
                        .plan_blocks(&disk.segment)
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
            // Unrestricted: scan fixed ordinal chunks or disk block batches in parallel.
            enum Job<'r> {
                Mem(&'r super::Coverage, std::ops::Range<usize>),
                DiskRange(&'r super::Coverage, &'r DiskSnapshot, std::ops::Range<u32>),
                DiskList(&'r super::Coverage, &'r DiskSnapshot, Vec<u32>),
                DiskDelta(&'r super::Coverage, &'r DiskSnapshot),
            }
            let mut jobs = Vec::new();
            for range in &usable {
                if let Some(disk) = range.entries.disk_snapshot() {
                    if !disk.delta.changes.is_empty() {
                        jobs.push(Job::DiskDelta(range, disk));
                    }
                    let filter = expr
                        .plan_blocks(&disk.segment)
                        .unwrap_or(syntax::BlockFilter::All);
                    match filter {
                        syntax::BlockFilter::Empty => {}
                        syntax::BlockFilter::All => {
                            let n = disk.segment.block_count() as u32;
                            for lo in (0..n).step_by(16) {
                                jobs.push(Job::DiskRange(range, disk, lo..(lo + 16).min(n)));
                            }
                        }
                        syntax::BlockFilter::Blocks(blocks) => {
                            for chunk in blocks.chunks(8) {
                                jobs.push(Job::DiskList(range, disk, chunk.to_vec()));
                            }
                        }
                    }
                } else {
                    for lo in (0..range.entries.len()).step_by(CHUNK) {
                        jobs.push(Job::Mem(range, lo..(lo + CHUNK).min(range.entries.len())));
                    }
                }
            }
            let next = std::sync::atomic::AtomicUsize::new(0);
            let workers = std::thread::available_parallelism()
                .map_or(1, |n| n.get().clamp(1, 16))
                .min(jobs.len().max(1));
            let work = || {
                let mut best = new_best();
                let mut full = PathBuf::new();
                let mut block_buf = Vec::new();
                let mut meta_buf = Vec::new();
                // A private regex cache per worker; a shared one is contended.
                let expr = expr.clone();
                loop {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(n) else {
                        break;
                    };
                    match job {
                        Job::Mem(range, rows) => {
                            let flow = range.entries.visit_candidates(
                                rows.clone(),
                                with_paths,
                                |item| {
                                    if item.ordinal % CHECK == 0 && !ticket.current() {
                                        return std::ops::ControlFlow::Break(());
                                    }
                                    match accept(
                                        &expr,
                                        &range.root,
                                        item.text(),
                                        item.path,
                                        Properties::Indexed(&item),
                                        &mut full,
                                    ) {
                                        None => best.partial = true,
                                        Some(false) => (),
                                        Some(true) => best.push(Match {
                                            root: &range.root,
                                            entries: &range.entries,
                                            ordinal: item.ordinal,
                                            name: Cow::Borrowed(item.name()),
                                            entry: item.entry(),
                                            path: keep_path.then(|| item.path.to_owned()),
                                        }),
                                    }
                                    std::ops::ControlFlow::Continue(())
                                },
                            );
                            if flow.is_break() {
                                return None;
                            }
                        }
                        Job::DiskRange(range, disk, block_ids) => {
                            for block_id in block_ids.clone() {
                                if !scan_disk_block(
                                    range,
                                    disk,
                                    block_id as usize,
                                    need_meta,
                                    &expr,
                                    &accept,
                                    ticket,
                                    &mut best,
                                    &mut full,
                                    &mut block_buf,
                                    &mut meta_buf,
                                ) {
                                    return None;
                                }
                            }
                        }
                        Job::DiskList(range, disk, block_ids) => {
                            for &block_id in block_ids {
                                if !scan_disk_block(
                                    range,
                                    disk,
                                    block_id as usize,
                                    need_meta,
                                    &expr,
                                    &accept,
                                    ticket,
                                    &mut best,
                                    &mut full,
                                    &mut block_buf,
                                    &mut meta_buf,
                                ) {
                                    return None;
                                }
                            }
                        }
                        Job::DiskDelta(range, disk) => {
                            for (i, (dk, dv)) in disk.delta.changes.iter().enumerate() {
                                if i % CHECK == 0 && !ticket.current() {
                                    return None;
                                }
                                let Some(entry) = dv else { continue };
                                let name = dk.0.file_name().unwrap_or_default();
                                match accept(
                                    &expr,
                                    &range.root,
                                    name.to_str(),
                                    &dk.0,
                                    Properties::Full(entry),
                                    &mut full,
                                ) {
                                    None => best.partial = true,
                                    Some(false) => (),
                                    Some(true) => best.push(Match {
                                        root: &range.root,
                                        entries: &range.entries,
                                        ordinal: i,
                                        name: Cow::Owned(name.to_owned()),
                                        entry: *entry,
                                        path: Some(dk.0.clone()),
                                    }),
                                }
                            }
                        }
                    }
                }
                Some(best)
            };
            let parts = std::thread::scope(|scope| {
                let handles: Vec<_> = (1..workers)
                    .filter_map(|_| {
                        std::thread::Builder::new()
                            .name("flowgo-match".into())
                            .spawn_scoped(scope, work)
                            .ok()
                    })
                    .collect();
                let mut parts = vec![work()];
                parts.extend(handles.into_iter().map(|h| h.join().ok().flatten()));
                parts
            });
            for part in parts {
                let part = part.ok_or(Error::Cancelled)?;
                best.total += part.total;
                best.partial |= part.partial;
                best.items.extend(part.items);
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

#[allow(clippy::too_many_arguments)]
fn scan_disk_block<'r, F>(
    range: &'r super::Coverage,
    disk: &DiskSnapshot,
    block_id: usize,
    need_meta: bool,
    expr: &syntax::Expr,
    accept: &dyn Fn(&syntax::Expr, &Root, Option<&str>, &Path, Properties<'_>, &mut PathBuf) -> Option<bool>,
    ticket: &Ticket,
    best: &mut Best<'r, F>,
    full: &mut PathBuf,
    block_buf: &mut Vec<u8>,
    meta_buf: &mut Vec<u8>,
) -> bool
where
    F: Fn(&Match<'r>, &Match<'r>) -> std::cmp::Ordering,
{
    if !ticket.current() {
        return false;
    }
    if disk.segment.read_block(block_id, block_buf).is_err() {
        return true;
    }
    let base_row = (block_id * BLOCK_SIZE) as u32;
    let row_count = if block_buf.len() >= 2 {
        u16::from_le_bytes([block_buf[0], block_buf[1]]) as usize
    } else {
        0
    };
    meta_buf.clear();
    if need_meta && row_count > 0 {
        let _ = disk.segment.read_meta_range(base_row, row_count, meta_buf);
    }
    let mut checked = 0usize;
    let flow = visit_raw_block(block_id, block_buf, &mut |row| {
        checked += 1;
        if checked % CHECK == 0 && !ticket.current() {
            return ControlFlow::Break(());
        }
        if disk.delta.override_for(row.path).is_some() {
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
        match accept(
            expr,
            &range.root,
            row.text,
            row.path,
            Properties::Disk(&cell),
            full,
        ) {
            None => best.partial = true,
            Some(false) => (),
            Some(true) => {
                if let Ok(entry) = cell.entry() {
                    best.push(Match {
                        root: &range.root,
                        entries: &range.entries,
                        ordinal: row.row_id as usize,
                        name: Cow::Owned(row.name.to_owned()),
                        entry,
                        path: Some(row.path.to_path_buf()),
                    });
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
