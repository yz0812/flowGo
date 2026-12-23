//! Entries come from a scoped snapshot. Explicit folder views also recheck
//! the live identities of the authorized root and current directory.
use super::{Entry, FileView, Phase};
use crate::{
    disk::{
        BLOCK_SIZE, DiskSegment, META_RECORD_SIZE, cmp_paths, decode_meta,
        names::{DIRECTORY, size_codes},
        scan::{Needles, Row, RowScan},
        zones::Zone,
    },
    tree::DiskSnapshot,
};
use flowgo_core::{Ticket, index::Root};
use std::{
    borrow::Cow,
    cell::OnceCell,
    cmp::Ordering,
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fmt, io,
    ops::{ControlFlow, Range},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        mpsc::{TryRecvError, channel},
    },
    time::{Duration, Instant, SystemTime},
};

pub(crate) mod columns;
mod literals;
mod patterns;
mod suggest;
mod syntax;

use columns::{Known, Lookup};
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

fn includes(category: Category, name: &[u8], e: Properties<'_>) -> bool {
    if category == All {
        return true;
    }
    if e.directory() {
        return category == Folders;
    }
    if category == Files {
        return true;
    }
    let Some(ext) = syntax::extension(name) else {
        return false;
    };
    let values: &[&str] = match category {
        Code => &[
            "rs", "toml", "json", "yaml", "yml", "md", "ini", "js", "ts", "jsx", "tsx", "vue",
            "go", "c", "cpp", "h", "cs", "java", "py", "html", "css", "sql",
        ],
        Document => &[
            "txt", "doc", "docx", "pdf", "md", "xls", "xlsx", "ppt", "pptx", "odt", "csv", "rtf",
        ],
        Archive => &["zip", "rar", "gz", "tar", "7z", "bz2", "xz"],
        Image => &[
            "jpg", "jpeg", "gif", "bmp", "webp", "png", "svg", "avif", "ico",
        ],
        Video => &["mp4", "mov", "mkv", "avi", "webm", "m4v"],
        Audio => &["mp3", "wav", "flac", "m4a", "aac", "ogg"],
        Program => &["exe", "com", "lnk", "msi"],
        _ => return false,
    };
    values
        .iter()
        .any(|x| x.as_bytes().eq_ignore_ascii_case(ext))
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
    entries: &'a Arc<crate::Snapshot>,
    /// Memory ordinal or row of the segment. Both are in path order.
    ordinal: usize,
    name: Cow<'a, OsStr>,
    /// Rows that only their names and paths put in order do without until
    /// they are on the page.
    entry: Option<Entry>,
    /// Kept for exports, folder views and edits. Anything else finds it by
    /// its ordinal.
    path: Option<Cow<'a, Path>>,
    /// See `place`.
    place: Cow<'a, OnceCell<usize>>,
}
impl Match<'_> {
    fn relative(&self) -> Cow<'_, Path> {
        if let Some(path) = &self.path {
            return Cow::Borrowed(path);
        }
        let found = match self.entries.disk_snapshot() {
            Some(disk) => disk.segment.nth(self.ordinal).ok().flatten(),
            None => self.entries.nth(self.ordinal),
        };
        Cow::Owned(found.map(|(path, _)| path).unwrap_or_default())
    }

    /// Where an edit goes between the rows of the segment, as the first row
    /// after it. Finding out takes a read, but only once.
    fn place(&self) -> Option<usize> {
        let path = self.path.as_deref()?;
        let segment = &self.entries.disk_snapshot()?.segment;
        let find = || segment.lower_bound(path).unwrap_or(usize::MAX);
        Some(*self.place.get_or_init(find))
    }

    fn hit(&self) -> Result<Hit, Error> {
        Ok(Hit {
            root: self.root.identity.clone(),
            path: self.root.path.join(self.relative()),
            entry: self.entry.ok_or(Error::Unavailable)?,
        })
    }

    fn cmp_path(&self, other: &Self) -> Ordering {
        self.root.path.cmp(&other.root.path).then_with(|| {
            if Arc::ptr_eq(self.entries, other.entries) {
                match (&self.path, &other.path) {
                    (None, None) => return self.ordinal.cmp(&other.ordinal),
                    // An edit hides the row with its path, so there are no ties.
                    (Some(_), None) => {
                        if let Some(place) = self.place() {
                            return place.cmp(&other.ordinal).then(Ordering::Less);
                        }
                    }
                    (None, Some(_)) => {
                        if let Some(place) = other.place() {
                            return self.ordinal.cmp(&place).then(Ordering::Greater);
                        }
                    }
                    (Some(_), Some(_)) => (),
                }
            }
            cmp_paths(&self.relative(), &other.relative())
        })
    }
}

/// Read the paths and the records of the rows that do without them so far.
fn read_rows(page: &mut [Match<'_>]) -> Result<(), Error> {
    for m in &mut *page {
        let entries = m.entries;
        if m.path.is_none()
            && let Some(disk) = entries.disk_snapshot()
            && let Some((path, entry)) = disk.segment.shown(m.ordinal)
        {
            m.path = Some(Cow::Borrowed(path));
            m.entry = Some(*entry);
        }
    }
    let mut rows: Vec<_> = page
        .iter()
        .enumerate()
        .filter(|(_, m)| m.path.is_none() && m.entries.is_disk())
        .map(|(at, m)| (m.entries.clone(), m.ordinal, at))
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    rows.sort_by_key(|(entries, row, _)| (Arc::as_ptr(entries).addr(), *row));
    let blocks: Vec<_> = rows
        .chunk_by(|a, b| Arc::ptr_eq(&a.0, &b.0) && a.1 / BLOCK_SIZE == b.1 / BLOCK_SIZE)
        .map(<[_]>::to_vec)
        .collect();
    // A few reads take less time than it takes to wake up a thread.
    let workers = workers(blocks.len() / 4);
    let next = AtomicUsize::new(0);
    let read = move || {
        let mut buffers = ScanBuffers::default();
        let mut found = Vec::new();
        while let Some(rows) = blocks.get(next.fetch_add(1, AtomicOrdering::Relaxed)) {
            let disk = rows[0].0.disk_snapshot();
            let disk = disk.ok_or(io::ErrorKind::InvalidInput)?;
            read_block_rows(&disk.segment, rows, &mut buffers, &mut found)?;
        }
        Ok(found)
    };
    for part in QueryPool::run(workers, read)? {
        let part: io::Result<Vec<_>> = part;
        for (at, path, entry) in part.map_err(unavailable)? {
            page[at].path = Some(Cow::Owned(path));
            page[at].entry = Some(entry);
        }
    }
    Ok(())
}

/// `rows` holds the numbers of rows of one block, in order, and what to
/// return along with their paths and records.
fn read_block_rows(
    segment: &DiskSegment,
    rows: &[(Arc<crate::Snapshot>, usize, usize)],
    buffers: &mut ScanBuffers,
    found: &mut Vec<(usize, PathBuf, Entry)>,
) -> io::Result<()> {
    let (first, last) = (rows[0].1, rows[rows.len() - 1].1);
    let block = first / BLOCK_SIZE;
    segment.read_meta_range(first as u32, last - first + 1, &mut buffers.metadata)?;
    let records = buffers.metadata.as_chunks::<META_RECORD_SIZE>().0;
    if let Some(names) = segment.names() {
        let known = found.len();
        for &(_, id, at) in rows {
            let Some(path) = names.path(segment, id as u32) else {
                break;
            };
            found.push((at, path, decode_meta(&records[id - first])?));
        }
        if found.len() == known + rows.len() {
            return Ok(());
        }
        found.truncate(known);
    }
    segment.read_block_run(block, 1, &mut buffers.blocks)?;
    let mut rest = rows.iter().peekable();
    let flow = buffers.rows.all(block, &buffers.blocks, &mut |mut row| {
        if let Some((_, id, at)) = rest.next_if(|(_, id, _)| *id == row.row_id as usize) {
            let entry = decode_meta(&records[id - first])?;
            found.push((*at, row.path()?.to_path_buf(), entry));
        }
        Ok(match rest.peek() {
            Some(_) => ControlFlow::Continue(()),
            None => ControlFlow::Break(()),
        })
    })?;
    if flow.is_continue() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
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
/// Edits per job.
const EDITS: usize = if cfg!(test) { 2 } else { 512 };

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

    /// The first search would have to wait for its code and data to get into
    /// memory.
    pub(crate) fn warm_up(&self) {
        let ticket = flowgo_core::Generation::default().begin();
        let _ = self.search(&Request::default(), SystemTime::now(), &ticket);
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
        let filters_meta =
            request.min_bytes != 0 || request.modified_days != 0 || expr.needs_meta();
        let need_meta = export.is_some()
            || filters_meta
            || matches!(request.sort, Sort::Size | Sort::Modified | Sort::Created);
        let criteria = Criteria::new(request, clock, expr);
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
        let with_paths = criteria.absolute || export.is_some();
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
                    match criteria.accepts(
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
                                place: Cow::default(),
                            });
                        }
                    }
                }
            }
        } else if let Some(allow) = allow {
            // Caller policy is FnMut: evaluate it on one thread, in order.
            for range in &usable {
                if let Some(disk) = range.entries.disk_snapshot() {
                    let filter = criteria.blocks(&disk.segment, &range.root);
                    let scan = DiskScan {
                        disk,
                        root: &range.root,
                        criteria: &criteria,
                        lookup: None,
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
                                place: Cow::default(),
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
                    match criteria.accepts(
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
                                place: Cow::default(),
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
            // Unrestricted: share the work between the threads of the pool.
            let roots: Arc<[OwnedRoot]> = usable
                .iter()
                .map(|r| OwnedRoot {
                    root: r.root.clone(),
                    entries: r.entries.clone(),
                })
                .collect();
            // An export has to read all of its rows anyway.
            let filter = keep.and_then(|_| columns::Filter::new(&criteria));
            let (lookup, blocks) = match filter {
                Some(filter) => {
                    let (lookup, blocks) = Lookup::new(&roots, filter, &criteria)?;
                    (Some(lookup), blocks)
                }
                None => {
                    let blocks = roots.iter().map(|root| {
                        let segment = &root.entries.disk_snapshot()?.segment;
                        Some(criteria.blocks(segment, &root.root))
                    });
                    (None, blocks.collect())
                }
            };
            let jobs = plan_jobs(&roots, &blocks, lookup.as_deref());
            let plan = Arc::new(Plan {
                lookup: lookup.clone(),
                roots,
                request: request.clone(),
                criteria,
                with_paths,
                need_meta,
                filters_meta,
                keep_path,
                keep,
                ticket: ticket.clone(),
            });
            let exact = lookup.filter(|lookup| lookup.exact());
            let mut round = Some((jobs, false));
            while let Some((jobs, records)) = round.take() {
                for part in plan.run(jobs, records)? {
                    let part = part?;
                    if !records {
                        best.total += part.total;
                    }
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
                            place: Cow::Owned(m.place),
                        });
                    }
                    if let Some(k) = keep {
                        best.trim(k);
                    }
                }
                let (Some(lookup), Some(keep), false) = (&exact, keep, records) else {
                    break;
                };
                // The roots where the page depends on the records of matches.
                let mut blocks: Vec<_> = usable.iter().map(|_| None).collect();
                for (at, owner) in usable.iter().enumerate() {
                    let Some(disk) = owner.entries.disk_snapshot() else {
                        continue;
                    };
                    let page = lookup.page(at, disk, request, keep);
                    let page = page.ok_or(Error::Unavailable)?;
                    best.total += page.count;
                    if page.records {
                        blocks[at] = Some(lookup.matched(at));
                    }
                    for (row, entry) in page.rows {
                        let name = match request.sort {
                            Sort::Name => disk.segment.names().and_then(|n| n.of_row(row)),
                            _ => Some(""),
                        };
                        best.items.push(Match {
                            root: &owner.root,
                            entries: &owner.entries,
                            ordinal: row as usize,
                            name: Cow::Owned(name.ok_or(Error::Unavailable)?.into()),
                            entry,
                            path: None,
                            place: Cow::default(),
                        });
                    }
                    best.trim(keep);
                }
                if blocks.iter().any(Option::is_some) {
                    round = Some((record_jobs(&blocks), true));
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
        read_rows(visible)?;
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
    Mem(Range<usize>),
    Blocks(Range<usize>),
    /// Places in the changes of a delta.
    DiskDelta(Range<usize>),
}
struct OwnedJob {
    range_idx: usize,
    kind: JobKind,
}
struct OwnedRoot {
    root: Root,
    entries: Arc<crate::Snapshot>,
}

/// One unrestricted search, shared by the workers of the pool.
struct Plan {
    roots: Arc<[OwnedRoot]>,
    lookup: Option<Arc<Lookup>>,
    request: Request,
    criteria: Criteria,
    with_paths: bool,
    need_meta: bool,
    /// Columns decide what matches, not only the order of the matches.
    filters_meta: bool,
    keep_path: bool,
    keep: Option<usize>,
    ticket: Ticket,
}

struct OwnedMatch {
    range_idx: usize,
    ordinal: usize,
    name: OsString,
    entry: Option<Entry>,
    path: Option<PathBuf>,
    place: OnceCell<usize>,
}

#[derive(Default)]
struct OwnedBest {
    items: Vec<OwnedMatch>,
    total: usize,
    partial: bool,
}

/// What one worker found. Counts every match, but copies the names and paths
/// of those only that can enter the requested window.
struct Collector<'p> {
    plan: &'p Plan,
    found: OwnedBest,
    /// After a trim this item bounds the retained window.
    cutoff: Option<usize>,
}

impl Collector<'_> {
    /// Count a match and return true if its sort key alone rules it out.
    fn beyond(&mut self, name: &[u8], entry: Option<&Entry>) -> bool {
        let Some(last) = self.cutoff.map(|i| &self.found.items[i]) else {
            return false;
        };
        let last = (last.name.as_encoded_bytes(), last.entry.as_ref());
        let beyond = compare_key(&self.plan.request, (name, entry), last) == Ordering::Greater;
        self.found.total += usize::from(beyond);
        beyond
    }

    /// Whether the column that sorts the page rules out every row of a block,
    /// so that its matches only have to be counted.
    fn beyond_block(&self, zone: &Zone) -> bool {
        let Some(last) = self.cutoff.and_then(|i| self.found.items[i].entry) else {
            return false;
        };
        let rev = self.plan.request.reverse;
        let dated = |created, last: Option<SystemTime>| {
            last.is_some()
                && !zone.dated(created, |first, latest| {
                    let best = if rev { latest } else { first };
                    compare(Some(best), last, rev) != Ordering::Greater
                })
        };
        match self.plan.request.sort {
            // Zones do not know the smallest size.
            Sort::Size => rev && !last.directory && zone.largest < last.size,
            Sort::Modified => dated(false, last.modified),
            Sort::Created => dated(true, last.created),
            Sort::Name | Sort::Path => false,
        }
    }

    /// Count and drop the rows of a block whose size alone rules them out.
    fn drop_sizes(&mut self, rows: &mut columns::Rows, sizes: &[u16]) {
        let Some(last) = self.cutoff.and_then(|i| self.found.items[i].entry) else {
            return;
        };
        if last.directory {
            return;
        }
        let codes = size_codes(last.size, last.size).0;
        let before = columns::count(rows);
        for (word, sizes) in rows.iter_mut().zip(sizes.chunks(64)) {
            let mut keep = 0;
            for (i, &size) in sizes.iter().enumerate() {
                // Directories have the largest code and always come last.
                let close = if self.plan.request.reverse {
                    size >= codes.start && size != DIRECTORY
                } else {
                    size < codes.end
                };
                keep |= u64::from(close) << i;
            }
            *word &= keep;
        }
        self.found.total += before - columns::count(rows);
    }

    fn add(
        &mut self,
        range_idx: usize,
        ordinal: usize,
        name: &OsStr,
        entry: Option<Entry>,
        path: Option<&Path>,
    ) {
        self.found.total += 1;
        let place = OnceCell::new();
        if let Some(i) = self.cutoff {
            let owner = &self.plan.roots[range_idx];
            let candidate = Match {
                root: &owner.root,
                entries: &owner.entries,
                ordinal,
                name: Cow::Borrowed(name),
                entry,
                path: path.map(Cow::Borrowed),
                place: Cow::Borrowed(&place),
            };
            let last = self.plan.borrow(&self.found.items[i]);
            if compare_match(&self.plan.request, &candidate, &last) != Ordering::Less {
                return;
            }
        }
        self.found.items.push(OwnedMatch {
            range_idx,
            ordinal,
            name: name.to_owned(),
            entry,
            path: path.map(Path::to_owned),
            place,
        });
        if let Some(k) = self.plan.keep
            && self.found.items.len() > k.max(64).saturating_mul(2)
        {
            self.trim(k);
            self.cutoff = Some(k - 1);
        }
    }

    fn trim(&mut self, k: usize) {
        if self.found.items.len() > k {
            let plan = self.plan;
            self.found.items.select_nth_unstable_by(k - 1, |a, b| {
                compare_match(&plan.request, &plan.borrow(a), &plan.borrow(b))
            });
            self.found.items.truncate(k);
        }
    }
}

impl Plan {
    fn borrow<'a>(&'a self, m: &'a OwnedMatch) -> Match<'a> {
        let owner = &self.roots[m.range_idx];
        Match {
            root: &owner.root,
            entries: &owner.entries,
            ordinal: m.ordinal,
            name: Cow::Borrowed(m.name.as_os_str()),
            entry: m.entry,
            path: m.path.as_deref().map(Cow::Borrowed),
            place: Cow::Borrowed(&m.place),
        }
    }

    /// `records`: collect the best matches of the blocks that the lookup
    /// knows. Otherwise find out which rows match, and collect the others.
    fn run(
        self: &Arc<Self>,
        jobs: Vec<OwnedJob>,
        records: bool,
    ) -> Result<Vec<Result<OwnedBest, Error>>, Error> {
        let (plan, next) = (self.clone(), AtomicUsize::new(0));
        QueryPool::run(workers(jobs.len()), move || {
            let jobs = || jobs.get(next.fetch_add(1, AtomicOrdering::Relaxed));
            plan.work(std::iter::from_fn(jobs), records)
        })
    }

    fn work<'j>(
        &self,
        jobs: impl Iterator<Item = &'j OwnedJob>,
        records: bool,
    ) -> Result<OwnedBest, Error> {
        let mut out = Collector {
            plan: self,
            found: OwnedBest::default(),
            cutoff: None,
        };
        let mut buffers = ScanBuffers::default();
        // A regex shares its scratch space between threads. Give each its own.
        let criteria = self.criteria.clone();
        for job in jobs {
            let owner = &self.roots[job.range_idx];
            match &job.kind {
                JobKind::Mem(rows) => {
                    let visit = |item: crate::tree::Candidate<'_, '_>| {
                        if item.ordinal.is_multiple_of(CHECK) && !self.ticket.current() {
                            return ControlFlow::Break(());
                        }
                        match criteria.accepts(
                            &owner.root,
                            item.text(),
                            item.path,
                            Properties::Indexed(&item),
                            &mut buffers.full,
                        ) {
                            None => out.found.partial = true,
                            Some(false) => (),
                            Some(true) => out.add(
                                job.range_idx,
                                item.ordinal,
                                item.name(),
                                Some(item.entry()),
                                self.keep_path.then_some(item.path),
                            ),
                        }
                        ControlFlow::Continue(())
                    };
                    if owner
                        .entries
                        .visit_candidates(rows.clone(), self.with_paths, visit)
                        .is_break()
                    {
                        return Err(Error::Cancelled);
                    }
                }
                JobKind::Blocks(blocks) => {
                    if !self.ticket.current() {
                        return Err(Error::Cancelled);
                    }
                    let at = job.range_idx;
                    let disk = owner.entries.disk_snapshot().ok_or(Error::Unavailable)?;
                    if records {
                        for id in blocks.clone() {
                            self.read(at, disk, id, &mut buffers, &mut out)
                                .map_err(unavailable)?;
                        }
                        continue;
                    }
                    let mut rest = blocks.clone();
                    while let Some(blocks) = self.unread(&mut rest, at, disk, &mut buffers)? {
                        let count_only = self.need_meta
                            && !self.filters_meta
                            && blocks.clone().all(|id| {
                                let zone = disk.segment.zone(id);
                                zone.is_some_and(|zone| out.beyond_block(zone))
                            });
                        let scan = DiskScan {
                            disk,
                            root: &owner.root,
                            criteria: &criteria,
                            lookup: self.lookup.as_deref().map(|lookup| (lookup, at)),
                            need_meta: self.need_meta && !count_only,
                            ticket: &self.ticket,
                        };
                        let mut partial = false;
                        scan.run(blocks, &mut buffers, &mut partial, |row, entry| {
                            if count_only {
                                out.found.total += 1;
                            } else if !out.beyond(row.bytes(), entry.as_ref()) {
                                let id = row.row_id as usize;
                                let name = row.name().map_err(unavailable)?;
                                let path = if self.keep_path {
                                    Some(row.path().map_err(unavailable)?)
                                } else {
                                    None
                                };
                                out.add(at, id, &name, entry, path);
                            }
                            Ok(())
                        })?;
                        out.found.partial |= partial;
                    }
                }
                JobKind::DiskDelta(run) => {
                    let Some(disk) = owner.entries.disk_snapshot() else {
                        continue;
                    };
                    if !self.ticket.current() {
                        return Err(Error::Cancelled);
                    }
                    let edits = disk.delta.changes.iter().enumerate();
                    for (i, (key, entry)) in edits.skip(run.start).take(run.len()) {
                        let Some(entry) = entry else { continue };
                        let name = key.0.file_name().unwrap_or_default();
                        match criteria.accepts(
                            &owner.root,
                            name.to_str(),
                            &key.0,
                            Properties::Full(entry),
                            &mut buffers.full,
                        ) {
                            None => out.found.partial = true,
                            Some(false) => (),
                            Some(true) => {
                                out.add(job.range_idx, i, name, Some(*entry), Some(&key.0));
                            }
                        }
                    }
                }
            }
        }
        if let Some(k) = self.keep {
            out.trim(k);
        }
        Ok(out.found)
    }
}

impl Plan {
    /// The next blocks that a scan has to go through. Deals with the ones
    /// before them.
    fn unread(
        &self,
        rest: &mut Range<usize>,
        at: usize,
        disk: &DiskSnapshot,
        buffers: &mut ScanBuffers,
    ) -> Result<Option<Range<usize>>, Error> {
        let mut settled = |id| self.settle(at, disk, id, buffers).map_err(unavailable);
        while rest.start < rest.end && settled(rest.start)? {
            rest.start += 1;
        }
        if rest.start == rest.end {
            return Ok(None);
        }
        let start = rest.start;
        let mut end = start + 1;
        while end < rest.end && !settled(end)? {
            end += 1;
        }
        // The block at `end`, if any, has just been dealt with.
        rest.start = (end + 1).min(rest.end);
        Ok(Some(start..end))
    }

    /// Whether the lookup knows the matches of a block. `Lookup::page` then
    /// takes it from there. False if that takes a scan.
    fn settle(
        &self,
        at: usize,
        disk: &DiskSnapshot,
        id: usize,
        buffers: &mut ScanBuffers,
    ) -> io::Result<bool> {
        let Some(lookup) = &self.lookup else {
            return Ok(false);
        };
        let known = lookup.find(at, &disk.segment, id, &mut buffers.metadata)?;
        Ok(match known {
            Known::Nothing => false,
            Known::Empty => true,
            Known::Rows(_) => lookup.exact(),
        })
    }

    /// Collect the matches of a block that the lookup knows, in the order of
    /// what their records say. Directories have no size.
    fn read(
        &self,
        at: usize,
        disk: &DiskSnapshot,
        id: usize,
        buffers: &mut ScanBuffers,
        out: &mut Collector<'_>,
    ) -> io::Result<()> {
        let segment = &disk.segment;
        let known = self.lookup.as_ref().map(|lookup| lookup.known(at, id));
        let (Some(Known::Rows(mask)), Some(names)) = (known, segment.names()) else {
            return Ok(());
        };
        if segment.zone(id).is_some_and(|zone| out.beyond_block(zone)) {
            return Ok(());
        }
        let mut rows = mask.without(disk.delta.hidden(id));
        if self.request.sort == Sort::Size {
            for (word, folders) in rows.iter_mut().zip(names.folders(id)) {
                *word &= !folders;
            }
            out.drop_sizes(&mut rows, names.sizes(id));
        }
        if rows.iter().all(|word| *word == 0) {
            return Ok(());
        }
        let first = id * BLOCK_SIZE;
        let count = (segment.row_count() - first).min(BLOCK_SIZE);
        segment.read_meta_range(first as u32, count, &mut buffers.metadata)?;
        let records = buffers.metadata.as_chunks::<META_RECORD_SIZE>().0;
        for i in columns::each(&rows) {
            let entry = decode_meta(&records[i])?;
            if !out.beyond(b"", Some(&entry)) {
                out.add(at, first + i, OsStr::new(""), Some(entry), None);
            }
        }
        Ok(())
    }
}

/// Longer reads wait less for the file cache, which serves one reader of a
/// file at a time. Still bound each worker's buffer.
const RUN: usize = 8;

/// Work through the matches in these blocks.
fn record_jobs(blocks: &[Option<syntax::BlockFilter>]) -> Vec<OwnedJob> {
    let blocks = blocks.iter().enumerate();
    let runs = blocks.flat_map(|(at, blocks)| {
        let runs = blocks.iter().flat_map(|b| b.runs(usize::MAX, RUN));
        runs.map(move |run| OwnedJob {
            range_idx: at,
            kind: JobKind::Blocks(run),
        })
    });
    runs.collect()
}

/// `blocks` are the ones that can hold a match, for roots with a segment.
fn plan_jobs(
    roots: &[OwnedRoot],
    blocks: &[Option<syntax::BlockFilter>],
    lookup: Option<&Lookup>,
) -> Vec<OwnedJob> {
    let mut all = Vec::new();
    for ((range_idx, range), blocks) in roots.iter().enumerate().zip(blocks) {
        let mut jobs = Vec::new();
        if let (Some(disk), Some(blocks)) = (range.entries.disk_snapshot(), blocks) {
            let edits = disk.delta.changes.len();
            jobs.extend((0..edits).step_by(EDITS).map(|lo| OwnedJob {
                range_idx,
                kind: JobKind::DiskDelta(lo..(lo + EDITS).min(edits)),
            }));
            let settled = |id| match lookup.map(|lookup| lookup.known(range_idx, id)) {
                Some(Known::Empty) => true,
                Some(Known::Rows(_)) => lookup.is_some_and(Lookup::exact),
                _ => false,
            };
            for run in blocks.runs(disk.segment.block_count(), RUN) {
                if !run.clone().all(settled) {
                    jobs.push(OwnedJob {
                        range_idx,
                        kind: JobKind::Blocks(run),
                    });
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
        // Readers of the same file wait for each other. Work through all
        // files side by side, at a pace that finishes them together.
        let count = jobs.len();
        all.extend(
            jobs.into_iter()
                .enumerate()
                .map(|(i, job)| (((i as u64) << 32) / count as u64, job)),
        );
    }
    all.sort_by_key(|(place, _)| *place);
    all.into_iter().map(|(_, job)| job).collect()
}

fn workers(jobs: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get().clamp(1, 16))
        .min(jobs.max(1))
}

type QueryTask = Box<dyn FnOnce() + Send>;

/// How long to look out for more work before going to sleep. The steps of a
/// search follow each other faster than Windows wakes up a thread.
const LOOKOUT: Duration = Duration::from_micros(100);

/// Whether there is something to do, before or when the time is up.
fn look_out(mut ready: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if ready() {
            return true;
        }
        if start.elapsed() >= LOOKOUT {
            return false;
        }
        std::hint::spin_loop();
    }
}

#[derive(Default)]
struct Queue {
    tasks: Mutex<VecDeque<QueryTask>>,
    /// The number of tasks, for a look without the lock.
    waiting: AtomicUsize,
    added: Condvar,
}

impl Queue {
    fn take(&self) -> QueryTask {
        let mut tasks = self.tasks.lock().unwrap();
        loop {
            if let Some(task) = tasks.pop_front() {
                self.waiting.store(tasks.len(), AtomicOrdering::Relaxed);
                return task;
            }
            tasks = self.added.wait(tasks).unwrap();
        }
    }
}

struct QueryPool {
    queue: Arc<Queue>,
    helpers: usize,
}

/// Start the threads ahead of the first search.
pub(crate) fn prepare() {
    QueryPool::global();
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
        let (tx, rx) = channel();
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
            let mut part = rx.try_recv();
            look_out(|| {
                if part.is_err() {
                    part = rx.try_recv();
                }
                !matches!(part, Err(TryRecvError::Empty))
            });
            let part = part.or_else(|_| rx.recv());
            parts.push(part.map_err(|_| Error::Unavailable)?);
        }
        Ok(parts)
    }

    fn global() -> &'static Self {
        static POOL: OnceLock<QueryPool> = OnceLock::new();
        POOL.get_or_init(|| {
            let queue = Arc::new(Queue::default());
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
                            q.take()();
                            look_out(|| q.waiting.load(AtomicOrdering::Relaxed) != 0);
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
        let mut tasks = self.queue.tasks.lock().unwrap();
        tasks.push_back(task);
        self.queue
            .waiting
            .store(tasks.len(), AtomicOrdering::Relaxed);
        drop(tasks);
        self.queue.added.notify_one();
    }
}

/// Order by the name or one column. Paths are left to break ties.
fn compare_key(
    request: &Request,
    a: (&[u8], Option<&Entry>),
    b: (&[u8], Option<&Entry>),
) -> Ordering {
    let rev = request.reverse;
    // These fields are always available for a folder view and metadata sorts.
    let left = || a.1.expect("sort requires metadata");
    let right = || b.1.expect("sort requires metadata");
    if request.folder.is_some()
        && request.sort == Sort::Name
        && left().directory != right().directory
    {
        return right().directory.cmp(&left().directory);
    }
    match request.sort {
        Sort::Name => compare(Some(a.0), Some(b.0), rev),
        Sort::Size => compare(
            (!left().directory).then_some(left().size),
            (!right().directory).then_some(right().size),
            rev,
        ),
        Sort::Modified => compare(left().modified, right().modified, rev),
        Sort::Created => compare(left().created, right().created, rev),
        Sort::Path => Ordering::Equal,
    }
}

fn compare_match(request: &Request, a: &Match<'_>, b: &Match<'_>) -> Ordering {
    compare_key(
        request,
        (a.name.as_encoded_bytes(), a.entry.as_ref()),
        (b.name.as_encoded_bytes(), b.entry.as_ref()),
    )
    .then_with(|| match a.cmp_path(b) {
        order if request.sort == Sort::Path && request.reverse => order.reverse(),
        order => order,
    })
    .then_with(|| a.root.identity.cmp(&b.root.identity))
}

/// The filters of one search in the form every row is tested against.
#[derive(Clone)]
struct Criteria {
    category: Category,
    min_bytes: u64,
    recent: Option<syntax::DayRange>,
    expr: syntax::Expr,
    /// The expression looks at full paths.
    absolute: bool,
    needles: Option<Needles>,
    /// A needle in the name is all the expression asks for.
    literal: bool,
}

impl Criteria {
    fn new(request: &Request, clock: SystemTime, expr: syntax::Expr) -> Self {
        Self {
            category: request.category,
            min_bytes: request.min_bytes,
            recent: (request.modified_days != 0)
                .then(|| syntax::DayRange::recent(request.modified_days, clock)),
            absolute: expr.needs_path(),
            needles: expr.needles(),
            literal: expr.is_literal(),
            expr,
        }
    }

    fn in_range(&self, entry: Properties<'_>) -> bool {
        (self.min_bytes == 0 || entry.size() >= self.min_bytes)
            && self
                .recent
                .is_none_or(|days| entry.date(false).is_some_and(|t| days.contains(t)))
    }

    /// The blocks of a segment that can hold a match.
    fn blocks(&self, segment: &DiskSegment, root: &Root) -> syntax::BlockFilter {
        let filter = self
            .expr
            .plan_blocks(segment, &root.path)
            .unwrap_or(syntax::BlockFilter::All);
        if self.min_bytes == 0 && self.recent.is_none() {
            return filter;
        }
        filter.and(syntax::BlockFilter::zoned(segment, |zone| {
            zone.largest >= self.min_bytes
                && self
                    .recent
                    .is_none_or(|days| zone.dated(false, |first, last| days.overlaps(first, last)))
        }))
    }

    /// `None`: a name that cannot be matched, which makes the page partial.
    fn accepts(
        &self,
        root: &Root,
        name: Option<&str>,
        path: &Path,
        entry: Properties<'_>,
        full: &mut PathBuf,
    ) -> Option<bool> {
        if !self.in_range(entry) {
            return Some(false);
        }
        let Some(name) = name else {
            return self.nameless(entry);
        };
        if !includes(self.category, name.as_bytes(), entry) {
            return Some(false);
        }
        Some(self.expr.test(name, self.resolve(root, path, full), entry))
    }

    /// `accepts` for a segment row, decoding as little of it as possible.
    fn accepts_row(
        &self,
        root: &Root,
        row: &mut Row<'_>,
        meta: Option<&[u8]>,
        full: &mut PathBuf,
    ) -> io::Result<Option<bool>> {
        let entry = Properties::Disk {
            directory: row.directory,
            meta,
        };
        if !self.in_range(entry) {
            return Ok(Some(false));
        }
        if row.wide() {
            return Ok(self.nameless(entry));
        }
        if !includes(self.category, row.bytes(), entry) {
            return Ok(Some(false));
        }
        if self.literal && row.hit {
            return Ok(Some(true));
        }
        if let Some(known) = self.expr.quick(
            Some(patterns::Text {
                raw: row.bytes(),
                lower: row.lower(),
            }),
            entry,
        ) {
            return Ok(Some(known));
        }
        let Some(name) = row.text()? else {
            return Ok(self.nameless(entry));
        };
        let path = if self.absolute {
            self.resolve(root, row.path()?, full)
        } else {
            Path::new("")
        };
        Ok(Some(self.expr.test(name, path, entry)))
    }

    /// A name that is not Unicode matches nothing, but its columns can still
    /// show that nothing was missed.
    fn nameless(&self, entry: Properties<'_>) -> Option<bool> {
        self.expr.quick(None, entry).filter(|matches| !matches)
    }

    fn resolve<'a>(&self, root: &Root, path: &'a Path, full: &'a mut PathBuf) -> &'a Path {
        if !self.absolute {
            return path;
        }
        full.as_mut_os_string().clear();
        full.push(&root.path);
        full.push(path);
        full
    }
}

fn unavailable(_: io::Error) -> Error {
    Error::Unavailable
}

#[derive(Default)]
struct ScanBuffers {
    blocks: Vec<u8>,
    metadata: Vec<u8>,
    rows: RowScan,
    full: PathBuf,
}

struct DiskScan<'a> {
    disk: &'a DiskSnapshot,
    root: &'a Root,
    criteria: &'a Criteria,
    /// Knows the rows to test, and which root this is.
    lookup: Option<(&'a Lookup, usize)>,
    need_meta: bool,
    ticket: &'a Ticket,
}

impl DiskScan<'_> {
    fn run(
        &self,
        run: std::ops::Range<usize>,
        buffers: &mut ScanBuffers,
        partial: &mut bool,
        mut emit: impl FnMut(&mut Row<'_>, Option<Entry>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !self.ticket.current() {
            return Err(Error::Cancelled);
        }
        let segment = &self.disk.segment;
        segment
            .read_block_run(run.start, run.len(), &mut buffers.blocks)
            .map_err(unavailable)?;
        let first_row = run.start * BLOCK_SIZE;
        let end = (run.end * BLOCK_SIZE).min(segment.row_count());
        if self.need_meta {
            segment
                .read_meta_range(first_row as u32, end - first_row, &mut buffers.metadata)
                .map_err(unavailable)?;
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
            if self.need_meta {
                let start = (block_id * BLOCK_SIZE - first_row) * META_RECORD_SIZE;
                let rows = start..start + count * META_RECORD_SIZE;
                segment.learn_zone(block_id, &buffers.metadata[rows]);
            }
            let known = match self.lookup.map(|(lookup, at)| lookup.known(at, block_id)) {
                Some(Known::Rows(mask)) => Some(mask.rows()),
                _ => None,
            };
            // Edits are visited separately.
            let hidden = self.disk.delta.hidden(block_id);
            let mut visit = |mut row: Row<'_>| {
                let i = row.row_id as usize % BLOCK_SIZE;
                let has = |rows: &columns::Rows| rows[i / 64] >> (i % 64) & 1 != 0;
                if known.is_some_and(|rows| !has(rows)) || hidden.is_some_and(has) {
                    return Ok(ControlFlow::Continue(()));
                }
                let meta = self.need_meta.then(|| {
                    let off = (row.row_id as usize - first_row) * META_RECORD_SIZE;
                    &buffers.metadata[off..off + META_RECORD_SIZE]
                });
                let accepted =
                    self.criteria
                        .accepts_row(self.root, &mut row, meta, &mut buffers.full)?;
                if accepted == Some(false) {
                    return Ok(ControlFlow::Continue(()));
                }
                if accepted.is_none() {
                    *partial = true;
                } else if let Err(e) = emit(&mut row, meta.map(decode_meta).transpose()?) {
                    return Ok(ControlFlow::Break(e));
                }
                Ok(ControlFlow::Continue(()))
            };
            let needles = self.criteria.needles.as_ref();
            let flow = buffers
                .rows
                .search(block_id, raw, needles, &mut visit)
                .map_err(unavailable)?;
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
                    match self.criteria.accepts(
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
        for run in filter.runs(self.disk.segment.block_count(), RUN) {
            self.run(run, &mut buffers, &mut partial, |row, entry| {
                let name = row.name().map_err(unavailable)?;
                let path = row.path().map_err(unavailable)?;
                merge(Some((path, &name, entry.ok_or(Error::Unavailable)?)))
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
