//! Bounded, name-only lookup for ordinary launcher input. Explicit requests
//! continue to use the full file query grammar and unmodified pagination.
use super::*;
use flowgo_core::search::normalize;
use std::{collections::HashSet, time::Duration};

const LIMIT: usize = 48;
type Ranked<'a> = ((u8, String, PathBuf), &'a str, &'a Entry);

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
            for (i, candidate) in self.suggestion_names(scope).enumerate() {
                if i % 128 == 0 {
                    if !ticket.current() {
                        return Err(Error::Cancelled);
                    }
                    if start.elapsed() >= budget {
                        page.partial = true;
                        break 'roots;
                    }
                }
                let name = candidate.name;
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
                let Some((path, entry)) = candidate.resolve(scope) else {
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
                entry: entry.clone(),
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
            entries.insert(format!("a-{i:03}-term.txt").into(), entry.clone());
        }
        entries.insert("Term".into(), entry.clone());
        entries.insert("term.exe".into(), entry);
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
