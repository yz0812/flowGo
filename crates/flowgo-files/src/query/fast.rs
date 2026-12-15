//! Volatile, read-only acceleration for large, verified name searches.
//! Only the unrestricted desktop search enters here. Per-caller policies
//! (including every MCP search) still run before aggregation in search_filtered.
use super::{
    syntax::{self, Expr},
    *,
};
use crate::{Coverage, Snapshot};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

mod block;
#[cfg(test)]
mod tests;
use block::Block;

pub(crate) const MIN_ROWS: usize = 65536;
const MAX_BYTES: usize = 1024 * 1024 * 1024;

struct Budget(AtomicUsize);
impl Budget {
    fn remaining(&self) -> usize {
        MAX_BYTES.saturating_sub(self.0.load(Ordering::Relaxed))
    }
    fn charge(&self, bytes: usize) -> Option<()> {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|n| *n <= MAX_BYTES)
            })
            .ok()
            .map(|_| ())
    }
}

// Only a cold column takes this lock. Acquisition is scoped to one block.
// Failed or cancelled builders do not install a value and can be retried.
struct Lazy<T> {
    cell: OnceLock<T>,
    writer: Mutex<()>,
}
impl<T> Default for Lazy<T> {
    fn default() -> Self {
        Self {
            cell: OnceLock::new(),
            writer: Mutex::new(()),
        }
    }
}
impl<T> Lazy<T> {
    fn get_or_build(&self, build: impl FnOnce() -> Option<T>) -> Option<&T> {
        if let Some(data) = self.cell.get() {
            return Some(data);
        }
        let _lock = self.writer.lock().ok()?;
        if self.cell.get().is_none() {
            self.cell.set(build()?).ok()?;
        }
        self.cell.get()
    }
}

struct Part {
    root: Root,
    source: Weak<Snapshot>,
    blocks: Vec<Block>,
}

impl Part {
    fn build(row: &Coverage, budget: &Budget, current: &impl Fn() -> bool) -> Option<Self> {
        if !row.visible() || row.entries.len() < MIN_ROWS {
            return None;
        }
        let mut blocks = Vec::with_capacity(row.entries.len().div_ceil(block::COUNT));
        let mut bytes = blocks.capacity() * size_of::<Block>();
        let mut values = row.entries.iter();
        loop {
            if !current() {
                return None;
            }
            let chunk: Vec<_> = values.by_ref().take(block::COUNT).collect();
            if chunk.is_empty() {
                break;
            }
            let block = Block::build(&chunk, budget.remaining().checked_sub(bytes)?)?;
            bytes = bytes.checked_add(block.bytes())?;
            blocks.push(block);
        }
        // Commit the whole root together. An unsupported name, cancellation or
        // insufficient space must leave the budget available to other roots.
        budget.charge(bytes)?;
        Some(Self {
            root: row.root.clone(),
            source: Arc::downgrade(&row.entries),
            blocks,
        })
    }
    fn current(&self, row: &Coverage) -> bool {
        self.root == row.root
            && self.root.path.as_os_str() == row.root.path.as_os_str()
            && self.source.ptr_eq(&Arc::downgrade(&row.entries))
    }
}

struct Ready {
    parts: Vec<Part>,
    budget: Budget,
}

#[derive(Clone, Default)]
pub(crate) struct Names(Arc<Lazy<Ready>>);
impl std::fmt::Debug for Names {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Names")
            .field("ready", &self.0.cell.get().is_some())
            .finish()
    }
}

pub(super) struct Candidate<'a> {
    pub name: &'a str,
    source: NameSource<'a>,
}

enum NameSource<'a> {
    Indexed(&'a Block, usize),
    Direct(&'a PathBuf, &'a Entry),
}

impl<'a> Candidate<'a> {
    pub fn resolve(self, row: &'a Coverage) -> Option<(&'a PathBuf, &'a Entry)> {
        match self.source {
            NameSource::Indexed(block, i) => block.entry(&row.entries, i),
            NameSource::Direct(path, entry) => Some((path, entry)),
        }
    }
}

impl FileView {
    // Resolve the path only after a name matches. Never wait for a cold builder.
    pub(super) fn suggestion_names<'a>(
        &'a self,
        row: &'a Coverage,
    ) -> Box<dyn Iterator<Item = Candidate<'a>> + 'a> {
        let part = self
            .names
            .0
            .cell
            .get()
            .and_then(|ready| ready.parts.iter().find(|p| p.current(row)));
        if let Some(part) = part {
            Box::new(part.blocks.iter().flat_map(|block| {
                (0..block.len()).map(move |i| Candidate {
                    name: block.name(i),
                    source: NameSource::Indexed(block, i),
                })
            }))
        } else {
            Box::new(row.entries.iter().filter_map(|(path, entry)| {
                Some(Candidate {
                    name: path.file_name()?.to_str()?,
                    source: NameSource::Direct(path, entry),
                })
            }))
        }
    }

    /// Fill the volatile name columns of this snapshot. Readers can continue
    /// using the ordinary search while the index is being prepared.
    pub fn prepare_names(&self, ticket: &Ticket) {
        self.prepare_while(|| ticket.current())
    }

    pub(crate) fn prepare_while(&self, current: impl Fn() -> bool) {
        self.names.0.get_or_build(|| {
            let budget = Budget(AtomicUsize::new(0));
            let mut parts = Vec::new();
            for range in &self.coverage {
                if !current() {
                    return None;
                }
                if let Some(part) = Part::build(range, &budget, &current) {
                    parts.push(part);
                }
            }
            (!parts.is_empty() && current()).then_some(Ready { parts, budget })
        });
    }

    /// A caller that scopes or filters results must not keep desktop-only
    /// columns (even ones populated later on another thread).
    pub fn for_policy(&self) -> Self {
        let mut detached = self.clone();
        detached.names = Names::default();
        detached
    }

    /// Reserved heap bytes of the name blocks and their optional columns.
    pub fn name_bytes(&self) -> usize {
        self.names
            .0
            .cell
            .get()
            .map_or(0, |cache| MAX_BYTES - cache.budget.remaining())
    }
}

fn leaf(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::All(v) if v.is_empty() => Some(expr),
        Expr::All(v) | Expr::Any(v) if v.len() == 1 => leaf(&v[0]),
        Expr::Name(_) | Expr::Path(..) | Expr::Roman(..) | Expr::Extension(_) => Some(expr),
        _ => None,
    }
}

type Candidates = Vec<(usize, usize)>;

#[derive(Clone, Copy)]
struct Selection {
    take: usize,
    category: Category,
}

impl Part {
    fn collect(
        &self,
        expr: &Expr,
        row: &Coverage,
        budget: &Budget,
        ticket: &Ticket,
        selection: Selection,
    ) -> Option<(usize, Candidates)> {
        let workers = thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 12));
        let step = self.blocks.len().div_ceil(workers);
        let scan = |start: usize| {
            let expr = expr.clone();
            let mut matches = 0;
            let mut candidates = Vec::new();
            for i in start..(start + step).min(self.blocks.len()) {
                if !ticket.current() {
                    return None;
                }
                let (count, first) =
                    self.blocks[i].search(&expr, row, budget, ticket, selection)?;
                candidates.extend(first.into_iter().map(|j| (i, j)));
                matches += count;
            }
            Some((matches, candidates))
        };
        thread::scope(|scope| {
            let mut jobs = vec![];
            for start in (step..self.blocks.len()).step_by(step) {
                let run = &scan;
                jobs.push(
                    thread::Builder::new()
                        .name("flowgo-match".into())
                        .spawn_scoped(scope, move || run(start))
                        .ok()?,
                );
            }
            let (mut total, mut rows) = scan(0)?;
            for job in jobs {
                let (n, found) = job.join().ok()??;
                total += n;
                rows.extend(found);
            }
            Some((total, rows))
        })
    }
}

pub(super) fn search(
    view: &FileView,
    request: &Request,
    clock: SystemTime,
    ticket: &Ticket,
) -> Option<Page> {
    let start = Instant::now();
    let ready = view.names.0.cell.get()?;
    if !ticket.current()
        || request.folder.is_some()
        || !matches!(
            request.category,
            Category::All | Category::Files | Category::Folders
        )
        || request.min_bytes != 0
        || request.modified_days != 0
        || request.sort != Sort::Name
        || request.reverse
        || request.limit == 0
        || request.offset.checked_add(request.limit)? > 512
    {
        return None;
    }
    let (alias, expr) = syntax::parse(&request.input, clock).ok()?;
    let expr = leaf(&expr)?;
    let mut matching = view.coverage.iter().filter(|range| {
        alias
            .as_ref()
            .is_none_or(|a| *a == range.root.alias.to_lowercase())
            && request
                .root
                .as_ref()
                .is_none_or(|id| *id == range.root.identity)
    });
    let range = matching.next()?;
    if matching.next().is_some() || !range.visible() {
        return None;
    }
    let part = ready.parts.iter().find(|v| v.current(range))?;
    let take = request.offset + request.limit;
    let (total, mut candidates) = part.collect(
        expr,
        range,
        &ready.budget,
        ticket,
        Selection {
            take,
            category: request.category,
        },
    )?;
    // The source map already orders equal file names by relative path. A
    // block number and within-block position preserve that order across blocks.
    let key = |&(i, j): &(usize, usize)| (part.blocks[i].name(j), i, j);
    if candidates.len() > take {
        candidates.select_nth_unstable_by_key(take, key);
        candidates.truncate(take);
    }
    candidates.sort_unstable_by_key(key);
    let mut items = vec![];
    for (i, j) in candidates.into_iter().skip(request.offset) {
        let (path, entry) = part.blocks[i].entry(&range.entries, j)?;
        items.push(Hit {
            path: range.root.path.join(path),
            root: range.root.identity.clone(),
            entry: entry.clone(),
        });
    }
    ticket.current().then_some(Page {
        items,
        total,
        partial: range.phase != Phase::Ready,
        revision: view.revision,
        elapsed_ms: start.elapsed().as_millis(),
    })
}
