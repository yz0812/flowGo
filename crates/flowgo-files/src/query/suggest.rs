//! Bounded, name-only lookup for ordinary launcher input. Explicit requests
//! continue to use the full file query grammar and unmodified pagination.
use super::*;
use crate::disk::collect_trigrams;
use flowgo_core::search::normalize;
use memchr::memmem::Finder;
use std::{collections::HashSet, convert::Infallible, time::Duration};

const LIMIT: usize = 48;

/// What the user typed, in the form names are compared with.
struct Wanted {
    text: String,
    whole: Finder<'static>,
    /// The longest word comes first and preselects the rows of a segment.
    words: Vec<Finder<'static>>,
    needles: Needles,
    covered: HashSet<PathBuf>,
    covered_names: HashSet<String>,
    /// One bit per name length modulo 64, to answer most lookups.
    covered_lengths: u64,
}

impl Wanted {
    fn new(text: String, covered: &HashSet<PathBuf>) -> Self {
        let mut words: Vec<_> = text.split_whitespace().collect();
        words.sort_by_key(|word| std::cmp::Reverse(word.len()));
        let covered_names: HashSet<_> = covered
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        Self {
            whole: Finder::new(&text).into_owned(),
            needles: Needles::new(&words[..1], true),
            words: words
                .iter()
                .map(|word| Finder::new(word).into_owned())
                .collect(),
            covered: covered.clone(),
            covered_lengths: covered_names
                .iter()
                .fold(0, |bits, name| bits | 1 << (name.len() % 64)),
            covered_names,
            text,
        }
    }

    /// Rank a normalized name, best first. `None` if it lacks a word. With
    /// `hit` it is known to contain the longest one.
    fn rank(&self, name: &[u8], hit: bool) -> Option<u8> {
        if !self.words[usize::from(hit)..]
            .iter()
            .all(|word| word.find(name).is_some())
        {
            return None;
        }
        let text = self.text.as_bytes();
        let single = self.words[0].needle().len() == text.len();
        Some(if name.starts_with(text) {
            u8::from(name.len() != text.len())
        } else if single || self.whole.find(name).is_some() {
            2
        } else {
            3
        })
    }

    fn covers_name(&self, name: &[u8]) -> bool {
        self.covered_lengths >> (name.len() % 64) & 1 != 0
            && std::str::from_utf8(name).is_ok_and(|name| self.covered_names.contains(name))
    }
}

enum Metadata {
    Ready(Entry),
    Row(u32),
}

struct Ranked {
    key: (u8, Vec<u8>, PathBuf, usize),
    metadata: Metadata,
}

#[derive(Default)]
struct Matches {
    total: usize,
    best: Vec<Ranked>,
    partial: bool,
    ascii: Vec<u8>,
}

impl Matches {
    /// The match cannot be shown, and needs no path to be counted.
    fn beyond(&self, wanted: &Wanted, rank: u8, lower: &[u8], name: &[u8]) -> bool {
        self.best.len() == LIMIT
            && {
                let last = &self.best[LIMIT - 1].key;
                (rank, lower) > (last.0, last.1.as_slice())
            }
            && !wanted.covers_name(name)
    }

    fn add(&mut self, wanted: &Wanted, key: (u8, Vec<u8>, PathBuf, usize), metadata: Metadata) {
        if wanted.covered.contains(&key.2) {
            return;
        }
        self.total += 1;
        let at = self.best.partition_point(|other| other.key < key);
        if at < LIMIT {
            self.best.insert(at, Ranked { key, metadata });
            self.best.truncate(LIMIT);
        }
    }

    /// Consider an entry held in memory. Its full path is asked for only if
    /// it can be shown.
    fn entry(
        &mut self,
        wanted: &Wanted,
        scope: usize,
        name: &str,
        entry: Entry,
        path: impl FnOnce() -> Option<PathBuf>,
    ) {
        let folded;
        let lower = if name.is_ascii() {
            if name.len() < wanted.words[0].needle().len() {
                return;
            }
            self.ascii.clear();
            self.ascii.extend_from_slice(name.as_bytes());
            self.ascii.make_ascii_lowercase();
            self.ascii.as_slice()
        } else {
            folded = normalize(name);
            folded.as_bytes()
        };
        let Some(rank) = wanted.rank(lower, false) else {
            return;
        };
        if self.beyond(wanted, rank, lower, name.as_bytes()) {
            self.total += 1;
        } else if let Some(path) = path() {
            let key = (rank, lower.to_vec(), path, scope);
            self.add(wanted, key, Metadata::Ready(entry));
        }
    }

    /// Consider every row of a run of blocks. False if stopped early.
    fn blocks(
        &mut self,
        wanted: &Wanted,
        scope: usize,
        owner: &OwnedRoot,
        run: std::ops::Range<usize>,
        (raw, rows): &mut (Vec<u8>, RowScan),
        stopped: &impl Fn() -> bool,
    ) -> io::Result<bool> {
        let damaged = || io::Error::from(io::ErrorKind::InvalidData);
        let disk = owner.entries.disk_snapshot().ok_or_else(damaged)?;
        disk.segment.read_block_run(run.start, run.len(), raw)?;
        for id in run.clone() {
            if stopped() {
                return Ok(false);
            }
            let block = disk
                .segment
                .block_slice_in_run(run.start, id, raw)
                .ok_or_else(damaged)?;
            let mut overrides = None;
            let mut visit = |mut row: Row<'_>| {
                let next = Ok(ControlFlow::<Infallible>::Continue(()));
                if row.wide() {
                    return next;
                }
                let folded;
                let (lower, hit) = if row.bytes().is_ascii() {
                    (row.lower(), row.hit)
                } else {
                    folded = normalize(row.text()?.unwrap_or_default());
                    (folded.as_bytes(), false)
                };
                let Some(rank) = wanted.rank(lower, hit) else {
                    return next;
                };
                // An overridden row must not count even when it ranks below
                // the cutoff.
                if overrides.is_none() {
                    overrides = Some(disk.delta.overrides_in(&disk.segment, id)?);
                }
                if overrides.as_ref().is_some_and(|o| o.may_apply(&row))
                    && disk.delta.override_for(row.path()?).is_some()
                {
                    return next;
                }
                if self.beyond(wanted, rank, lower, row.bytes()) {
                    self.total += 1;
                } else {
                    let path = owner.root.path.join(row.path()?);
                    let key = (rank, lower.to_vec(), path, scope);
                    self.add(wanted, key, Metadata::Row(row.row_id));
                }
                next
            };
            let ControlFlow::Continue(()) =
                rows.search(id, block, Some(&wanted.needles), &mut visit)?;
        }
        Ok(true)
    }
}

impl FileView {
    pub fn suggest(
        &self,
        term: &str,
        covered: &HashSet<PathBuf>,
        ticket: &Ticket,
        budget: Duration,
    ) -> Result<Page, Error> {
        let start = Instant::now();
        let normalized = normalize(term);
        let words: Vec<_> = normalized.split_whitespace().collect();
        if words.is_empty() || words.len() > 16 || normalized.len() > 512 {
            return Err(Error::Limit);
        }
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        let mut page = Page {
            revision: self.revision,
            partial: self.coverage.iter().any(|c| c.phase != Phase::Ready),
            ..Default::default()
        };
        let roots: Vec<_> = self
            .coverage
            .iter()
            .filter(|c| c.visible())
            .map(|c| OwnedRoot {
                root: c.root.clone(),
                entries: c.entries.clone(),
            })
            .collect();
        if roots.is_empty() {
            return Err(Error::Unavailable);
        }
        let mut tgs = Vec::new();
        for word in &words {
            collect_trigrams(word, &mut tgs);
        }
        tgs.sort_unstable();
        tgs.dedup();
        let jobs = plan_jobs(&roots, |disk, _| {
            syntax::blocks_for_trigrams(&disk.segment, &tgs).unwrap_or(syntax::BlockFilter::All)
        });
        let roots = Arc::new(roots);
        let scopes = roots.clone();
        let wanted = Wanted::new(normalized, covered);
        let next = AtomicUsize::new(0);
        let worker_ticket = ticket.clone();
        // Share the file query pool; a short input should not monopolize it.
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get().min(8))
            .min(jobs.len().div_ceil(4).max(1));
        let parts = QueryPool::run(workers, move || -> Result<Matches, Error> {
            let mut matches = Matches::default();
            let mut buffers = Default::default();
            let stopped = || !worker_ticket.current() || start.elapsed() >= budget;
            while let Some(job) = jobs.get(next.fetch_add(1, AtomicOrdering::Relaxed)) {
                if stopped() {
                    matches.partial = true;
                    break;
                }
                let idx = job.range_idx;
                let scope = &scopes[idx];
                match &job.kind {
                    JobKind::Mem(rows) => {
                        let flow = scope.entries.visit_candidates(rows.clone(), false, |item| {
                            if item.ordinal % 128 == 0 && stopped() {
                                return ControlFlow::Break(());
                            }
                            if let Some(name) = item.text() {
                                matches.entry(&wanted, idx, name, item.entry(), || {
                                    let (path, _) = scope.entries.nth(item.ordinal)?;
                                    Some(scope.root.path.join(path))
                                });
                            }
                            ControlFlow::Continue(())
                        });
                        if flow.is_break() {
                            matches.partial = true;
                            break;
                        }
                    }
                    JobKind::DiskDelta => {
                        let disk = scope.entries.disk_snapshot().ok_or(Error::Unavailable)?;
                        for (i, (key, entry)) in disk.delta.changes.iter().enumerate() {
                            if i % 128 == 0 && stopped() {
                                matches.partial = true;
                                break;
                            }
                            if let Some(entry) = entry
                                && let Some(name) = key.0.file_name().and_then(OsStr::to_str)
                            {
                                matches.entry(&wanted, idx, name, *entry, || {
                                    Some(scope.root.path.join(&key.0))
                                });
                            }
                        }
                    }
                    JobKind::DiskRange(run) => {
                        let done = matches
                            .blocks(&wanted, idx, scope, run.clone(), &mut buffers, &stopped)
                            .map_err(unavailable)?;
                        if !done {
                            matches.partial = true;
                            break;
                        }
                    }
                }
            }
            Ok(matches)
        })?;
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        let mut best = Vec::new();
        for part in parts {
            let part = part?;
            page.partial |= part.partial;
            page.total += part.total;
            best.extend(part.best);
        }
        best.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        for item in best.into_iter().take(LIMIT) {
            if !ticket.current() {
                return Err(Error::Cancelled);
            }
            let (_, _, path, idx) = item.key;
            let root = &roots[idx];
            let entry = match item.metadata {
                Metadata::Ready(entry) => entry,
                Metadata::Row(id) => root
                    .entries
                    .disk_snapshot()
                    .ok_or(Error::Unavailable)?
                    .segment
                    .read_meta(id)
                    .map_err(|_| Error::Unavailable)?,
            };
            page.items.push(Hit {
                path,
                root: root.root.identity.clone(),
                entry,
            });
        }
        page.elapsed_ms = start.elapsed().as_millis();
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coverage, Phase, Snapshot};
    use flowgo_core::Generation;
    use std::sync::Arc;

    #[test]
    fn bounded_suggestions_check_coverage_and_refill_after_deduplication() {
        let root = Root {
            alias: "work".into(),
            path: r"C:\work".into(),
            identity: "dir:work".into(),
        };
        let entry = Entry {
            number: None,
            directory: false,
            size: 0,
            created: None,
            modified: None,
            attributes: 0,
        };
        let mut entries = Snapshot::new();
        for i in 0..160 {
            entries.insert(format!("a-{i:03}-term.txt"), entry);
        }
        entries.insert("Term", entry);
        entries.insert("term.exe", entry);
        // One covered entry ranks near the top and one falls below the cutoff.
        let excluded = [root.path.join("term.exe"), root.path.join("a-159-term.txt")]
            .into_iter()
            .collect();
        let mut view = FileView::default();
        view.coverage.push(Coverage {
            root,
            phase: Phase::Ready,
            watching: true,
            verified: true,
            visited: 162,
            updated: 1,
            entries: Arc::new(entries),
        });
        let g = Generation::default();
        let ticket = g.begin();
        let query =
            |v: &FileView| v.suggest("Ｔｅｒｍ", &excluded, &ticket, Duration::from_secs(1));
        let page = query(&view).unwrap();
        assert_eq!(page.total, 160);
        assert_eq!(page.items.len(), LIMIT);
        assert_eq!(page.items[0].name(), "Term");
        assert_eq!(page.items[1].name(), "a-000-term.txt");
        assert!(!page.items.iter().any(|h| excluded.contains(&h.path)));
        assert!(
            view.suggest("term", &excluded, &ticket, Duration::ZERO)
                .unwrap()
                .partial
        );
        view.coverage[0].verified = false;
        assert_eq!(query(&view).unwrap_err(), Error::Unavailable);
        g.cancel();
        assert_eq!(query(&view).unwrap_err(), Error::Cancelled);
    }
}
