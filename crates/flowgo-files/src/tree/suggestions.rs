use super::{DIRECTORY, Dir, DiskSnapshot, disk::is_strict_descendant};
use crate::{
    FileView,
    disk::{collect_trigrams, split_normal_components, visit_raw_block},
};
use flowgo_core::index::Root;
use flowgo_core::index::IndexSettings;
use std::{
    collections::BTreeSet,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct ExclusionSuggestion {
    pub path: PathBuf,
    pub entries: usize,
}

const LIMIT: usize = 10;

const SUGGESTED_DIRS: &[&str] = &[
    "node_modules",
    ".pnpm-store",
    ".venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".next",
    "npm-cache",
    "cache",
    "registry",
    "caches",
    "target",
];

fn match_name_only(parent: &Path, name: &str) -> Option<bool> {
    let under = |base: &str| {
        parent
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(base))
    };
    if [
        "node_modules",
        ".pnpm-store",
        ".venv",
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".next",
        "npm-cache",
    ]
    .iter()
    .any(|n| name.eq_ignore_ascii_case(n))
        || (name.eq_ignore_ascii_case("cache") && parent.parent().is_none())
        || (name.eq_ignore_ascii_case("registry") && under(".cargo"))
        || (name.eq_ignore_ascii_case("caches") && under(".gradle"))
    {
        Some(true)
    } else if name.eq_ignore_ascii_case("target") {
        None
    } else {
        Some(false)
    }
}

fn candidate(parent: &Path, dir: &Dir, name: &str) -> bool {
    match match_name_only(parent, name) {
        Some(b) => b,
        None => dir
            .find("Cargo.toml".as_ref())
            .is_ok_and(|i| dir.present(i)),
    }
}

fn disk_suggestions(
    root: &Root,
    disk: &DiskSnapshot,
    settings: &IndexSettings,
    best: &mut Vec<ExclusionSuggestion>,
) {
    let mut blocks = BTreeSet::new();
    for dir_name in SUGGESTED_DIRS {
        let mut tgs = Vec::new();
        collect_trigrams(dir_name, &mut tgs);
        tgs.sort_unstable();
        tgs.dedup();
        let mut cur: Option<Vec<u32>> = None;
        let mut empty = false;
        for tg in tgs {
            let Ok(list) = disk.segment.query_trigram_blocks(tg) else {
                empty = true;
                break;
            };
            if list.is_empty() {
                empty = true;
                break;
            }
            cur = Some(match cur {
                None => list,
                Some(prev) => {
                    let mut next = Vec::new();
                    let (mut i, mut j) = (0, 0);
                    while i < prev.len() && j < list.len() {
                        match prev[i].cmp(&list[j]) {
                            std::cmp::Ordering::Less => i += 1,
                            std::cmp::Ordering::Greater => j += 1,
                            std::cmp::Ordering::Equal => {
                                next.push(prev[i]);
                                i += 1;
                                j += 1;
                            }
                        }
                    }
                    next
                }
            });
        }
        if !empty && let Some(list) = cur {
            blocks.extend(list);
        }
    }

    let mut block_buf = Vec::new();
    let mut candidates = BTreeSet::<PathBuf>::new();
    for block_id in blocks {
        if disk.segment.read_block(block_id as usize, &mut block_buf).is_err() {
            continue;
        }
        let _ = visit_raw_block(block_id as usize, &block_buf, &mut |row| {
            if !row.directory || disk.delta.override_for(row.path).is_some() {
                return ControlFlow::<()>::Continue(());
            }
            let Some(name) = row.text else {
                return ControlFlow::Continue(());
            };
            let full = root.path.join(row.path);
            let parent = full.parent().unwrap_or(&root.path);
            let matched = match match_name_only(parent, name) {
                Some(b) => b,
                None => {
                    let cargo = row
                        .path
                        .parent()
                        .unwrap_or(Path::new(""))
                        .join("Cargo.toml");
                    disk.contains_key(&cargo)
                }
            };
            if matched && full.to_str().is_some() && !settings.excludes(&full) {
                candidates.insert(row.path.to_path_buf());
            }
            ControlFlow::Continue(())
        });
    }

    // Keep only top-level non-overlapping candidates.
    let mut top = Vec::<PathBuf>::new();
    for rel in candidates {
        if top.iter().any(|p| is_strict_descendant(p, &rel)) {
            continue;
        }
        top.push(rel);
    }

    for rel in top {
        let Some(comps) = split_normal_components(&rel) else {
            continue;
        };
        let Ok(range) = disk.segment.block_range_for_prefix(&comps) else {
            continue;
        };
        let mut entries = 1usize;
        for block_id in range {
            if disk.segment.read_block(block_id, &mut block_buf).is_err() {
                continue;
            }
            let _ = visit_raw_block(block_id, &block_buf, &mut |row| {
                if is_strict_descendant(&rel, row.path)
                    && disk.delta.override_for(row.path).is_none()
                {
                    entries += 1;
                }
                ControlFlow::<()>::Continue(())
            });
        }
        if best.len() == LIMIT && entries <= best[LIMIT - 1].entries {
            continue;
        }
        let full = root.path.join(&rel);
        let at = best.partition_point(|item| item.entries >= entries);
        best.insert(
            at,
            ExclusionSuggestion {
                path: full,
                entries,
            },
        );
        best.truncate(LIMIT);
    }
}

impl FileView {
    /// Rank non-overlapping subtrees without materializing a list of every path.
    pub fn suggested_exclusions(&self, settings: &IndexSettings) -> Vec<ExclusionSuggestion> {
        fn walk(
            dir: &Dir,
            path: &mut PathBuf,
            settings: &IndexSettings,
            best: &mut Vec<ExclusionSuggestion>,
        ) {
            for link in &dir.extra {
                let Some(sub) = &link.sub else { continue };
                let entries = sub.count + 1;
                // Descendants cannot outweigh their parent. Ties keep traversal order.
                if sub.count == 0 || (best.len() == LIMIT && entries <= best[LIMIT - 1].entries) {
                    continue;
                }
                let i = link.slot as usize;
                let name = dir.name(i);
                let suggest = dir.columns.flags(i) & DIRECTORY != 0
                    && dir.present(i)
                    && name.to_str().is_some_and(|n| candidate(path, dir, n));
                path.push(name);
                if !suggest {
                    walk(sub, path, settings, best);
                } else if path.to_str().is_some() && !settings.excludes(path) {
                    let at = best.partition_point(|item| item.entries >= entries);
                    best.insert(
                        at,
                        ExclusionSuggestion {
                            path: path.clone(),
                            entries,
                        },
                    );
                    best.truncate(LIMIT);
                }
                path.pop();
            }
        }
        let mut best = Vec::new();
        if settings.enabled {
            for row in &self.coverage {
                if row.visible() && settings.roots.contains(&row.root) {
                    if let Some(root) = row.entries.memory_root() {
                        walk(root, &mut row.root.path.clone(), settings, &mut best);
                    } else if let Some(disk) = row.entries.disk_snapshot() {
                        disk_suggestions(&row.root, disk, settings, &mut best);
                    }
                }
            }
        }
        best
    }
}
