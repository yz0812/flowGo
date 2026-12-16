//! Bounded, name-only lookup for ordinary launcher input. Explicit requests
//! continue to use the full file query grammar and unmodified pagination.
use super::*;
use crate::disk::{collect_trigrams, visit_raw_block};
use flowgo_core::search::normalize;
use std::{collections::HashSet, ops::ControlFlow, time::Duration};

const LIMIT: usize = 48;
type Ranked<'a> = ((u8, String, PathBuf), &'a str, Entry);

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
        let longest = words.iter().map(|word| word.len()).max().unwrap();
        let covered_names: HashSet<_> = covered
            .iter()
            .filter_map(|path| path.file_name()?.to_str())
            .collect();
        let mut page = Page {
            revision: self.revision,
            ..Default::default()
        };
        let mut best: Vec<Ranked<'_>> = Vec::with_capacity(LIMIT + 1);
        let mut ready = false;
        'roots: for scope in &self.coverage {
            page.partial |= scope.phase != Phase::Ready;
            if !scope.visible() {
                continue;
            }
            ready = true;
            let mut ascii = String::new();
            if let Some(disk) = scope.entries.disk_snapshot() {
                let mut tgs = Vec::new();
                for w in &words {
                    collect_trigrams(w, &mut tgs);
                }
                tgs.sort_unstable();
                tgs.dedup();
                let mut candidate_blocks: Option<Vec<u32>> = None;
                let mut empty_blocks = false;
                for &tg in &tgs {
                    let list = disk
                        .segment
                        .query_trigram_blocks_cached(tg)
                        .unwrap_or_default();
                    if list.is_empty() {
                        empty_blocks = true;
                        break;
                    }
                    candidate_blocks = Some(match candidate_blocks.take() {
                        None => list.to_vec(),
                        Some(prev) => {
                            let merged = syntax::intersect_sorted(&prev, &list);
                            if merged.is_empty() {
                                empty_blocks = true;
                                break;
                            }
                            merged
                        }
                    });
                }
                let mut check_name = |name: &str,
                                      rel_path: Option<&Path>,
                                      row_id: Option<u32>,
                                      delta_entry: Option<Entry>| {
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
                    if best.len() == LIMIT {
                        let (last_rank, last_name, _) = &best[LIMIT - 1].0;
                        if (rank, lower) > (*last_rank, last_name.as_str())
                            && !covered_names.contains(name)
                        {
                            page.total += 1;
                            return;
                        }
                    }
                    let Some(rel) = rel_path else {
                        return;
                    };
                    let full = scope.root.path.join(rel);
                    if covered.contains(&full) {
                        return;
                    }
                    let Some(entry) = delta_entry.or_else(|| {
                        row_id.and_then(|id| disk.segment.read_meta(id).ok())
                    }) else {
                        return;
                    };
                    page.total += 1;
                    let key = (rank, lower.to_owned(), full);
                    let at = best.partition_point(|(other, _, _)| other < &key);
                    if at < LIMIT {
                        best.insert(at, (key, &scope.root.identity, entry));
                        best.truncate(LIMIT);
                    }
                };
                for (i, (dk, dv)) in disk.delta.changes.iter().enumerate() {
                    if i % 128 == 0 {
                        if !ticket.current() {
                            return Err(Error::Cancelled);
                        }
                        if start.elapsed() >= budget {
                            page.partial = true;
                            break 'roots;
                        }
                    }
                    if let Some(entry) = dv
                        && let Some(name) = dk.0.file_name().and_then(|n| n.to_str())
                    {
                        check_name(name, Some(&dk.0), None, Some(*entry));
                    }
                }
                if !empty_blocks {
                    let mut run_buf = Vec::new();
                    let mut seen = 0usize;
                    let delta_empty = disk.delta.is_empty();
                    let blocks: Vec<u32> = match candidate_blocks {
                        Some(list) => list,
                        None => (0..disk.segment.block_count() as u32).collect(),
                    };
                    let mut idx = 0usize;
                    while idx < blocks.len() {
                        let start_block = blocks[idx] as usize;
                        let mut run_len = 1usize;
                        while run_len < 16
                            && idx + run_len < blocks.len()
                            && blocks[idx + run_len] == blocks[idx + run_len - 1] + 1
                        {
                            run_len += 1;
                        }
                        let run_ok = disk
                            .segment
                            .read_block_run(start_block, run_len, &mut run_buf)
                            .is_ok();
                        if run_ok {
                            for offset in 0..run_len {
                                let block_id = start_block + offset;
                                let Some(raw) =
                                    disk.segment.block_slice_in_run(start_block, block_id, &run_buf)
                                else {
                                    continue;
                                };
                                let mut timed_out = false;
                                let mut cancelled = false;
                                let _ = visit_raw_block(block_id, raw, &mut |row| {
                                    if seen % 128 == 0 {
                                        if !ticket.current() {
                                            cancelled = true;
                                            return ControlFlow::Break(());
                                        }
                                        if start.elapsed() >= budget {
                                            timed_out = true;
                                            return ControlFlow::Break(());
                                        }
                                    }
                                    seen += 1;
                                    if !delta_empty && disk.delta.override_for(row.path).is_some() {
                                        return ControlFlow::Continue(());
                                    }
                                    if let Some(name) = row.text {
                                        check_name(name, Some(row.path), Some(row.row_id), None);
                                    }
                                    ControlFlow::Continue(())
                                });
                                if cancelled {
                                    return Err(Error::Cancelled);
                                }
                                if timed_out {
                                    page.partial = true;
                                    break 'roots;
                                }
                            }
                        }
                        idx += run_len;
                    }
                }
                continue;
            }
            for (i, name, entry) in scope.entries.names() {
                if i % 128 == 0 {
                    if !ticket.current() {
                        return Err(Error::Cancelled);
                    }
                    if start.elapsed() >= budget {
                        page.partial = true;
                        break 'roots;
                    }
                }
                let Some(name) = name.to_str() else {
                    continue;
                };
                let unicode;
                let lower = if name.is_ascii() {
                    if name.len() < longest {
                        continue;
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
                    continue;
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
                // Resolving an indexed name walks the path map. Only ties need
                // the path for ordering. A potential duplicate still needs an
                // exact path check so it does not inflate the total.
                if best.len() == LIMIT {
                    let (last_rank, last_name, _) = &best[LIMIT - 1].0;
                    if (rank, lower) > (*last_rank, last_name.as_str())
                        && !covered_names.contains(name)
                    {
                        page.total += 1;
                        continue;
                    }
                }
                let Some((path, _)) = scope.entries.nth(i) else {
                    continue;
                };
                let full = scope.root.path.join(path);
                if covered.contains(&full) {
                    continue;
                }
                page.total += 1;
                let key = (rank, lower.to_owned(), full);
                let at = best.partition_point(|(other, _, _)| other < &key);
                if at < LIMIT {
                    best.insert(at, (key, &scope.root.identity, entry));
                    best.truncate(LIMIT);
                }
            }
        }
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        if !ready {
            return Err(Error::Unavailable);
        }
        page.items = best
            .into_iter()
            .map(|((_, _, path), root, entry)| Hit {
                path,
                root: root.to_owned(),
                entry,
            })
            .collect();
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
