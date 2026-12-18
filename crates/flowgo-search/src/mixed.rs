//! Rank local targets and bounded, session-only hits. Explicit scopes bypass this merge.
use super::*;
use flowgo_core::search::Group;
use std::path::PathBuf;

fn category(t: &Target) -> usize {
    match t.destination {
        D::Program(_) | D::Link(_) | D::Packaged(_) => 0,
        D::Window => 1,
        D::Folder(_) | D::ThisPc | D::RecycleBin => 2,
        D::Document(_) => 3,
        D::Settings | D::WindowsSettings => 4,
        D::Bookmark => 5,
        D::SystemAction(_) => 6,
        _ => 7,
    }
}
const LABELS: [&str; 8] = [
    "应用",
    "窗口",
    "文件夹",
    "文件",
    "设置",
    "书签",
    "系统操作",
    "其他",
];

/// A profile, a PATH command or a launch with arguments is not equivalent to
/// shell-opening the same file. Never deduplicate by display name or link stem.
pub fn equivalents(local: &[Target], prefs: &Preferences) -> HashSet<PathBuf> {
    local
        .iter()
        .filter(|t| {
            !t.path_command
                && !prefs.launch_profiles.contains_key(&t.id)
                && !prefs
                    .arguments
                    .get(&t.id)
                    .is_some_and(|args| !args.is_empty())
                && matches!(
                    t.destination,
                    D::Program(_) | D::Link(_) | D::Document(_) | D::Folder(_)
                )
        })
        .flat_map(|t| {
            let shortcut = match t.destination {
                D::Link(_) => t.search_program(),
                _ => None,
            };
            t.destination
                .path()
                .into_iter()
                .chain(shortcut)
                .map(PathBuf::from)
        })
        .collect()
}

pub struct Ordered {
    pub items: Vec<Target>,
    pub groups: Vec<Group>,
}

pub fn matching_windows(
    input: &str,
    candidates: impl IntoIterator<Item = Target>,
    mode: MatchMode,
) -> Vec<Target> {
    let input = normalize(input);
    let words = input
        .split_whitespace()
        .map(|w| (w, romanize(w).0))
        .collect::<Vec<_>>();
    let mut matches: Vec<_> = candidates
        .into_iter()
        .filter(|t| matches!(t.destination, D::Window))
        .map(Record::new)
        .filter_map(|r| Some((r.score(&words, mode)?, r.target)))
        .collect();
    prefer_direct(mode, &mut matches, |(rank, _)| *rank <= LAST_DIRECT);
    matches.sort_by_key(|v| v.0);
    matches.into_iter().map(|v| v.1).collect()
}

impl Catalog {
    /// Bookmarks use the same pinyin and title matching as apps, without aliases,
    /// history, parameter routing, tool suggestions or web-search fallbacks.
    pub fn matching_bookmarks<'a>(
        catalogs: impl IntoIterator<Item = &'a Self>,
        term: &str,
        mode: MatchMode,
        limit: usize,
        current: impl Fn() -> bool,
    ) -> Vec<Target> {
        let input = normalize(term);
        let words = input
            .split_whitespace()
            .take(17)
            .map(|s| (s, romanize(s).0))
            .collect::<Vec<_>>();
        if input.len() > 4096 || words.len() > 16 {
            return vec![];
        }
        let mut matches = Vec::new();
        for entry in catalogs.into_iter().flat_map(|c| &c.entries) {
            if !current() {
                return vec![];
            }
            if entry.target.destination == D::Bookmark
                && let Some(rank) = entry.score(&words, mode)
            {
                matches.push((rank, &entry.target));
            }
        }
        prefer_direct(mode, &mut matches, |(rank, _)| *rank <= LAST_DIRECT);
        matches.sort_by_key(|pair| pair.0);
        matches
            .into_iter()
            .take(limit)
            .map(|(_, row)| row.clone())
            .collect()
    }
}

/// Local ordering is already stable within a match tier. Only exact, fixed or
/// strong matches go into the best group. Headers have no selectable index.
pub fn merge(
    term: &str,
    prefs: &Preferences,
    local: &[Target],
    files: &[Target],
    windows: &[Target],
    bookmarks: &[Target],
) -> Ordered {
    let input = normalize(term);
    let words = input
        .split_whitespace()
        .map(|w| (w, romanize(w).0))
        .collect::<Vec<_>>();
    let aliases = prefs.aliases.get(&term.to_lowercase());
    let mut seen = HashSet::new();
    let mut ranked = vec![];
    let covered = equivalents(local, prefs);
    for (source, items) in [local, windows, files, bookmarks].into_iter().enumerate() {
        for (index, item) in items.iter().enumerate() {
            if (source == 2
                && item
                    .destination
                    .path()
                    .is_some_and(|path| covered.contains(path)))
                || !seen.insert(&item.id)
            {
                continue;
            }
            let mut direct = true;
            let band = if aliases.is_some_and(|ids| ids.contains(&item.id)) {
                0
            } else if item.id.starts_with("temporary:suggest:")
                || (prefs.app_names.contains_key(&item.id) && normalize(&item.title) == input)
            {
                1
            } else {
                let record = Record::new(item.clone());
                let score = record.score(&words, prefs.search.match_mode);
                // Tool rows can be supplied independently of title matching.
                direct = score.is_none_or(|rank| rank <= LAST_DIRECT);
                let rank = score.unwrap_or(8);
                if prefs.favorite(&item.id) && rank <= LAST_FAVORITE_PROMOTED {
                    2
                } else if source == 0 && rank <= 2 {
                    // Exact local keywords (e.g. 时间) beat file-name prefixes.
                    // Preserve the catalog's learned order inside each tier.
                    3 + rank
                } else {
                    6 + rank
                }
            };
            ranked.push(((band, source, index), item, direct));
        }
    }
    prefer_direct(prefs.search.match_mode, &mut ranked, |row| row.2);
    ranked.sort_unstable_by_key(|e| e.0);
    let mut groups = vec![];
    if prefs.search.grouped
        && ranked
            .first()
            .is_some_and(|a| ranked.iter().any(|b| category(a.1) != category(b.1)))
    {
        let best = ranked
            .iter()
            .take(3)
            .take_while(|e| e.0.0 <= 5)
            .count()
            .max(1);
        groups.push(Group {
            start: 0,
            count: best,
            label: "最佳匹配",
        });
        ranked[best..].sort_by_key(|e| category(e.1));
        for (pos, (_, item, _)) in ranked.iter().enumerate().skip(best) {
            let label = LABELS[category(item)];
            if let Some(last) = groups.last_mut()
                && last.label == label
            {
                last.count += 1;
            } else {
                groups.push(Group {
                    start: pos,
                    count: 1,
                    label,
                });
            }
        }
    }
    Ordered {
        items: ranked.into_iter().map(|(_, t, _)| t.clone()).collect(),
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: &str, name: &str, dest: D) -> Target {
        Target::new(id, name, Glyph::Application, dest, "")
    }

    #[test]
    fn local_keywords_beat_many_file_prefixes_and_keep_personal_order() {
        let mut prefs = Preferences::default();
        prefs.record_success("b", 100);
        let catalog = Catalog::new(["a", "b"].map(|id| {
            Target::new(
                id,
                format!("日期 {id}"),
                Glyph::Settings,
                D::WindowsSettings,
                "时间",
            )
        }));
        let local = catalog.query("时间", &prefs, 100);
        let files: Vec<_> = (0..100)
            .map(|i| {
                target(
                    &format!("f{i}"),
                    "时间表",
                    D::Document(format!("{i}.txt").into()),
                )
            })
            .collect();
        for grouped in [true, false] {
            prefs.search.grouped = grouped;
            let results = merge("时间", &prefs, &local.items, &files, &[], &[]);
            assert_eq!(results.items[0].id, "b");
            assert_eq!(results.items[1].id, "a");
        }
    }

    #[test]
    fn only_equivalent_launch_targets_absorb_the_indexed_file() {
        let mut p = Preferences::default();
        let exe = PathBuf::from(r"C:\Apps\term.exe");
        let link = PathBuf::from(r"C:\Apps\term.lnk");
        let local = vec![
            target("a", "term", D::Program(exe.clone())),
            target("l", "term", D::Link(link.clone())),
        ];
        let files = vec![
            target("f", "term.exe", D::Document(exe)),
            target("g", "term.lnk", D::Document(link)),
            target("diff", "term.exe", D::Document(r"D:\Apps\term.exe".into())),
        ];
        assert_eq!(merge("term", &p, &local, &files, &[], &[]).items.len(), 3);
        p.arguments.insert("a".into(), vec!["--other".into()]);
        assert_eq!(merge("term", &p, &local, &files, &[], &[]).items.len(), 4);
        let mut different = local.clone();
        different[1].path_command = true;
        assert_eq!(
            merge("term", &p, &different, &files, &[], &[]).items.len(),
            5
        );
        assert_eq!(files.len(), 3);
    }

    #[test]
    fn exact_alias_wins_and_mixed_groups_are_bounded_without_duplicate_ids() {
        let mut p = Preferences::default();
        p.aliases.insert("term".into(), vec!["z".into()]);
        p.favorites = vec!["f".into()];
        let local = vec![
            target("z", "程序", D::Program("z.exe".into())),
            target("a", "term", D::Program("t.exe".into())),
        ];
        let files = vec![
            target("f", "term.bat", D::Document("term.bat".into())),
            target("g", "term.rs", D::Document("term.rs".into())),
            target("d", "term", D::Folder("term".into())),
        ];
        let windows = vec![
            target("w", "term", D::Window),
            target("w", "term", D::Window),
        ];
        let result = merge("term", &p, &local, &files, &windows, &[]);
        assert_eq!(result.items[0].id, "z");
        assert_eq!(result.items[1].id, "f");
        assert_eq!(result.items.len(), 6);
        assert_eq!(result.groups[0].count, 3);
        assert_eq!(result.groups.iter().map(|g| g.count).sum::<usize>(), 6);
        p.search.grouped = false;
        assert!(
            merge("term", &p, &local, &files, &windows, &[])
                .groups
                .is_empty()
        );
    }

    #[test]
    fn mixed_and_scoped_sources_follow_the_same_mode() {
        let window = target("w", "SearchIndexer", D::Window);
        let bookmarks = Catalog::new([target("b", "Application Verifier (X64)", D::Bookmark)]);
        let local = [target("app", "NexBrowser", D::Program("nex.exe".into()))];
        let fuzzy = [target("win", "Nex-Browser", D::Window)];
        let mut prefs = Preferences::default();
        for mode in [MatchMode::Strict, MatchMode::Relaxed] {
            prefs.search.match_mode = mode;
            let relaxed = mode == MatchMode::Relaxed;
            assert_eq!(
                matching_windows("nex", [window.clone()], mode).len(),
                usize::from(relaxed)
            );
            assert_eq!(
                Catalog::matching_bookmarks([&bookmarks], "nex", mode, 8, || true).len(),
                usize::from(relaxed)
            );
            let merged = merge("nexb", &prefs, &local, &[], &fuzzy, &[]);
            assert_eq!(merged.items.len(), if relaxed { 2 } else { 1 });
            assert_eq!(merged.items[0].id, "app");
            assert_eq!(merged.groups.is_empty(), !relaxed);
        }
    }

    #[test]
    fn bookmark_scope_uses_only_redacted_records_and_keeps_distinct_sources() {
        let mut a = target("temporary:bookmark:a", "设计文档", D::Bookmark);
        a.keywords = "sample.invalid · Edge · 资料".into();
        let mut b = target("temporary:bookmark:b", "设计文档", D::Bookmark);
        b.keywords = "sample.invalid · Chrome · 工作".into();
        let other = target("app", "设计文档", D::Settings);
        let catalog = Catalog::new([a.clone(), b.clone(), other.clone()]);
        let mode = MatchMode::Strict;
        let items = Catalog::matching_bookmarks([&catalog], "sjwd", mode, 8, || true);
        assert_eq!(items, [a, b.clone()]);
        assert_eq!(
            Catalog::matching_bookmarks([&catalog], "sample 工作", mode, 8, || true),
            [b]
        );
        assert!(Catalog::matching_bookmarks([&catalog], "sjwd", mode, 8, || false).is_empty());
        assert_eq!(
            Catalog::matching_bookmarks([&catalog], "", mode, 1, || true).len(),
            1
        );
        assert!(
            Catalog::matching_bookmarks([&catalog], "https://sample.invalid", mode, 8, || true)
                .is_empty()
        );
        let merged = merge("设计", &Preferences::default(), &[other], &[], &[], &items);
        assert_eq!(merged.items.len(), 3);
    }

    #[test]
    fn window_matches_title_program_project_and_pinyin_without_history_ids() {
        let mut w = target("temporary:window:a", "合成终端 — 会话", D::Window);
        w.keywords = "sample.exe 项目甲".into();
        for term in ["", "ｓａｍｐｌｅ", "会话", "sample 项目", "hczd", "hecheng"] {
            assert_eq!(
                matching_windows(term, [w.clone()], MatchMode::Strict),
                [w.clone()],
                "{term}"
            );
        }
        assert!(!w.persistent());
        assert!(matching_windows("无关", [w], MatchMode::Strict).is_empty());
    }

    #[test]
    fn favorite_keyword_match_stays_behind_exact_local_title_in_best_group() {
        let catalog = Catalog::new([
            Target::new(
                "settings",
                "设置",
                Glyph::Settings,
                D::Settings,
                "flowgo settings",
            ),
            Target::new(
                "flowgo_link",
                "flowGo",
                Glyph::Application,
                D::Link(r"C:\Start\flowGo.lnk".into()),
                "",
            ),
            Target::new(
                "flowgo_exe",
                "flowgo",
                Glyph::Application,
                D::Program(r"C:\Apps\flowgo.exe".into()),
                "",
            ),
        ]);
        let p = Preferences::default();
        let local = catalog.query("flowgo", &p, 0);
        let files = [
            target("d1", "flowgo", D::Folder(r"D:\work\flowgo".into())),
            target("d2", "flowgo", D::Folder(r"E:\src\flowgo".into())),
        ];
        let result = merge("flowgo", &p, &local.items, &files, &[], &[]);
        assert_ne!(result.items[0].id, "settings");
        assert_ne!(result.items[1].id, "settings");
        assert_eq!(result.items[2].id, "settings");
        assert_eq!(result.groups[0].label, "最佳匹配");
        assert_eq!(result.groups[0].count, 3);
        assert_eq!(result.groups[1].label, "文件夹");
    }
}
