//! Bounded, name-only lookup for ordinary launcher input. Explicit requests
//! continue to use the full file query grammar and unmodified pagination.
use super::*;
use flowgo_core::search::normalize;
use std::{collections::HashSet, time::Duration};

const LIMIT: usize = 48;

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
        let mut page = Page {
            revision: self.revision,
            ..Default::default()
        };
        let mut best = Vec::with_capacity(LIMIT + 1);
        let mut ready = false;
        'roots: for scope in &self.coverage {
            page.partial |= scope.phase != Phase::Ready;
            if !scope.visible() {
                continue;
            }
            ready = true;
            for (i, (path, entry)) in scope.entries.iter().enumerate() {
                if i % 128 == 0 {
                    if !ticket.current() {
                        return Err(Error::Cancelled);
                    }
                    if start.elapsed() >= budget {
                        page.partial = true;
                        break 'roots;
                    }
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let lower = normalize(name);
                if !words.iter().all(|word| lower.contains(word)) {
                    continue;
                }
                let full = scope.root.path.join(path);
                if covered.contains(&full) {
                    continue;
                }
                page.total += 1;
                let rank = if lower == normalized {
                    0
                } else if lower.starts_with(&normalized) {
                    1
                } else if lower.contains(&normalized) {
                    2
                } else {
                    3
                };
                let key = (rank, lower, full);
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
                root: root.clone(),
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
        let excluded = [root.path.join("term.exe")].into_iter().collect();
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
        assert_eq!(page.total, 161);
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
