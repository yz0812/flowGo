//! Bounded, name-only lookup for ordinary launcher input. Explicit requests
//! continue to use the full file query grammar and unmodified pagination.
use super::*;
use crate::disk::{
    collect_trigrams,
    reader::{RowPath, visit_block_names},
};
use flowgo_core::search::normalize;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicUsize, Ordering as AtomicOrdering},
    time::Duration,
};

const LIMIT: usize = 48;

enum Source<'a> {
    Memory(usize, Entry),
    Delta(&'a Path, Entry),
    Segment(u32, RowPath<'a>),
}

enum Metadata {
    Ready(Entry),
    Row(u32),
}

struct Ranked {
    key: (u8, String, PathBuf, usize),
    metadata: Metadata,
}

#[derive(Default)]
struct Matches {
    total: usize,
    best: Vec<Ranked>,
    partial: bool,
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
        let longest = words.iter().map(|word| word.len()).max().unwrap();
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
        let covered = covered.clone();
        let covered_names: HashSet<_> = covered
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        let next = AtomicUsize::new(0);
        let worker_ticket = ticket.clone();
        // Share the file query pool; a short input should not monopolize it.
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get().min(8))
            .min(jobs.len().div_ceil(4).max(1));
        let parts = QueryPool::run(workers, move || -> Result<Matches, Error> {
            let mut matches = Matches::default();
            let mut buf = Vec::new();
            let mut ascii = String::new();
            let words: Vec<_> = normalized.split_whitespace().collect();
            let stopped = || !worker_ticket.current() || start.elapsed() >= budget;
            while let Some(job) = jobs.get(next.fetch_add(1, AtomicOrdering::Relaxed)) {
                if stopped() {
                    matches.partial = true;
                    break;
                }
                let scope = &scopes[job.range_idx];
                let mut consider = |name: &str, source: Source<'_>| {
                    let unicode;
                    let lower = if name.is_ascii() {
                        if name.len() < longest {
                            return;
                        }
                        ascii.clear();
                        ascii.push_str(name);
                        ascii.make_ascii_lowercase();
                        ascii.as_str()
                    } else {
                        unicode = normalize(name);
                        unicode.as_str()
                    };
                    if !words.iter().all(|word| lower.contains(word)) {
                        return;
                    }
                    let rank = if lower == normalized {
                        0
                    } else if lower.starts_with(&normalized) {
                        1
                    } else if lower.contains(&normalized) {
                        2
                    } else {
                        3
                    };
                    let skip = matches.best.len() == LIMIT && {
                        let last = &matches.best[LIMIT - 1].key;
                        (rank, lower) > (last.0, last.1.as_str()) && !covered_names.contains(name)
                    };
                    // An overridden row must not count even when it ranks below
                    // the cutoff. Resolve other paths only for ties or duplicates.
                    let (path, metadata) = match source {
                        Source::Segment(id, mut path) => {
                            let disk = scope.entries.disk_snapshot().unwrap();
                            if !disk.delta.is_empty()
                                && disk.delta.override_for(path.get()).is_some()
                            {
                                return;
                            }
                            if skip {
                                matches.total += 1;
                                return;
                            }
                            (scope.root.path.join(path.get()), Metadata::Row(id))
                        }
                        _ if skip => {
                            matches.total += 1;
                            return;
                        }
                        Source::Memory(i, entry) => {
                            let Some((rel, _)) = scope.entries.nth(i) else {
                                return;
                            };
                            (scope.root.path.join(rel), Metadata::Ready(entry))
                        }
                        Source::Delta(rel, entry) => {
                            (scope.root.path.join(rel), Metadata::Ready(entry))
                        }
                    };
                    if covered.contains(&path) {
                        return;
                    }
                    matches.total += 1;
                    let key = (rank, lower.to_owned(), path, job.range_idx);
                    let at = matches.best.partition_point(|other| other.key < key);
                    if at < LIMIT {
                        matches.best.insert(at, Ranked { key, metadata });
                        matches.best.truncate(LIMIT);
                    }
                };
                match &job.kind {
                    JobKind::Mem(rows) => {
                        let flow = scope.entries.visit_candidates(rows.clone(), false, |item| {
                            if item.ordinal % 128 == 0 && stopped() {
                                return ControlFlow::Break(());
                            }
                            if let Some(name) = item.text() {
                                consider(name, Source::Memory(item.ordinal, item.entry()));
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
                        for (i, (path, entry)) in disk.delta.changes.iter().enumerate() {
                            if i % 128 == 0 && stopped() {
                                matches.partial = true;
                                break;
                            }
                            if let Some(entry) = entry
                                && let Some(name) = path.0.file_name().and_then(OsStr::to_str)
                            {
                                consider(name, Source::Delta(&path.0, *entry));
                            }
                        }
                    }
                    JobKind::DiskRange(run) => {
                        let disk = scope.entries.disk_snapshot().ok_or(Error::Unavailable)?;
                        disk.segment
                            .read_block_run(run.start, run.len(), &mut buf)
                            .map_err(|_| Error::Unavailable)?;
                        for id in run.clone() {
                            let raw = disk
                                .segment
                                .block_slice_in_run(run.start, id, &buf)
                                .ok_or(Error::Unavailable)?;
                            let flow = visit_block_names(id, raw, &mut |row| {
                                if row.row_id % 128 == 0 && stopped() {
                                    return ControlFlow::Break(());
                                }
                                if let Some(name) = row.text {
                                    consider(name, Source::Segment(row.row_id, row.path));
                                }
                                ControlFlow::Continue(())
                            })
                            .map_err(|_| Error::Unavailable)?;
                            if flow.is_break() {
                                matches.partial = true;
                                break;
                            }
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
