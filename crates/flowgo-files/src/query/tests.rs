use super::*;
use crate::{Coverage, disk::DiskSegment};
use flowgo_core::Generation;
use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

fn fixture() -> FileView {
    let mut view = FileView::default();
    for (id, alias, dir, paths) in [
        (
            "1",
            "demo",
            r"D:\项目甲",
            vec![
                r"src\main.rs",
                r"src\main.toml",
                r"target\main.rs",
                "说明.txt",
                "Big File.zip",
            ],
        ),
        ("2", "other", r"D:\项目甲副本", vec!["main.rs"]),
    ] {
        let mut entries = crate::Snapshot::new();
        for (i, path) in paths.into_iter().enumerate() {
            entries.insert(
                path,
                Entry {
                    number: None,
                    directory: false,
                    size: 1024 << i,
                    modified: Some(UNIX_EPOCH + Duration::from_secs(1_750_000_000)),
                    created: None,
                    attributes: 0,
                },
            );
        }
        view.coverage.push(Coverage {
            root: Root {
                identity: id.into(),
                alias: alias.into(),
                path: dir.into(),
            },
            entries: Arc::new(entries),
            phase: Phase::Ready,
            verified: true,
            updated: 1,
            watching: true,
            visited: 0,
        });
    }
    view
}

fn query(term: &str) -> Result<Page, Error> {
    fixture().search(
        &Request {
            input: term.into(),
            ..Default::default()
        },
        UNIX_EPOCH + Duration::from_secs(1_750_000_000),
        &Generation::default().begin(),
    )
}
#[test]
fn launcher_path_fragments_match_nested_paths_without_a_drive_or_file_extension() {
    use flowgo_core::{
        Preferences,
        search::{Route, route},
    };

    let mut view = fixture();
    let entries = Arc::make_mut(&mut view.coverage[0].entries);
    for path in [
        r"work\proxy\secrets\socks5-access.json",
        r"work\proxy\other\socks5-access.json",
        r"work\myproxy\secrets\socks5-access.log",
    ] {
        entries.insert(
            path,
            Entry {
                number: None,
                directory: false,
                size: 1,
                modified: None,
                created: None,
                attributes: 0,
            },
        );
    }
    let prefs = Preferences::default();
    let ticket = Generation::default().begin();
    for (input, expected) in [
        (r"proxy\secrets\socks5-access", 2),
        (r"\proxy\secrets\socks5-access", 1),
        ("PROXY/secrets/socks5-access", 2),
        (r"proxy\secrets\socks5-access ext:json", 1),
        (r"f \proxy\secrets\socks5-access", 1),
    ] {
        let Route::File(request) = route(input, &prefs) else {
            panic!("expected an indexed file search for {input}");
        };
        let page = view.search(&request, UNIX_EPOCH, &ticket).unwrap();
        assert_eq!(page.total, expected, "{input}");
        assert!(
            page.items
                .iter()
                .any(|hit| hit.path.ends_with(r"work\proxy\secrets\socks5-access.json"))
        );
    }
}

#[test]
fn boolean_exclusions_patterns_sizes_and_local_time() {
    let expected = [
        (r"@demo ext:rs;toml !\target\", 2),
        (r"D:\项目甲\ main.rs", 2),
        (r"d:\项目甲\SRC\Main.RS", 1),
        (r"D:/项目甲/src", 2),
        (r"D:\项目甲\src\main.rs\", 0),
        (r#"path:"D:\项目甲\Big File.zip""#, 1),
        ("@demo <*.rs | *.toml> !target", 3),
        ("pic:", 0),
        (r#"zip: "Big File""#, 1),
        (r"regex:^main\.rs$", 3),
        ("size:>2kb", 3),
        ("size:1kb..2kb", 3),
        ("dm:today", 6),
        ("dc:today", 0),
        ("py:shuoming", 1),
        ("pysx:sm", 1),
        ("case:MAIN", 0),
        ("wfn:main.rs", 3),
        ("main.rs !path:target", 2),
    ];
    for (term, n) in expected {
        assert_eq!(query(term).unwrap().total, n, "{term}");
    }
}
#[test]
fn pinned_directory_and_typed_alias_must_agree() {
    let view = fixture();
    let clock = UNIX_EPOCH + Duration::from_secs(1_750_000_000);
    let ticket = Generation::default().begin();
    let mut request = Request::shortcut("@DEMO ext:rs dm:today").unwrap();
    request.root = Some("1".into());
    let page = view.search(&request, clock, &ticket).unwrap();
    assert_eq!(page.total, 2);
    assert!(page.items.iter().all(|hit| hit.root == "1"));
    request.input = "@other main.rs".into();
    assert_eq!(
        view.search(&request, clock, &ticket).unwrap_err(),
        Error::UnknownRoot
    );
    request.input = "main.rs".into();
    assert_eq!(view.search(&request, clock, &ticket).unwrap().total, 2);
}

#[test]
fn syntax_or_scope_errors_never_widen_the_query() {
    for term in [
        "@absent",
        "ext:",
        "file: |",
        "<>",
        "!",
        "@demo ext:rs;",
        "main | @demo",
        "unknown:abc",
        "regex:[",
        "dm:2001-13-01",
        "\"broken",
        "<main | *.rs",
        "size:1kb..2",
        "content:secret",
    ] {
        assert!(query(term).is_err(), "{term}");
    }
    let mut v = fixture();
    v.coverage[0].phase = Phase::Offline;
    let ticket = Generation::default().begin();
    assert_eq!(
        v.search(
            &Request {
                input: "@demo".into(),
                ..Default::default()
            },
            SystemTime::now(),
            &ticket
        )
        .unwrap_err(),
        Error::Unavailable
    );
    let rest = v
        .search(&Request::default(), SystemTime::now(), &ticket)
        .unwrap();
    assert_eq!(rest.total, 1);
    assert!(rest.partial);
}
#[test]
fn denied_entries_never_change_counts_or_page_boundaries() {
    let view = fixture();
    let req = Request {
        offset: 1,
        limit: 1,
        ..Default::default()
    };
    let page = view
        .search_filtered(
            &req,
            SystemTime::now(),
            &Generation::default().begin(),
            |root, path, _| Ok(root.alias == "demo" && path.starts_with("src")),
        )
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name(), "main.toml");
}
#[test]
fn paging_is_a_stable_slice_and_cancelled_requests_stop() {
    let v = fixture();
    let generation = Generation::default();
    let ticket = generation.begin();
    for sort in [
        Sort::Name,
        Sort::Path,
        Sort::Size,
        Sort::Modified,
        Sort::Created,
    ] {
        for reverse in [false, true] {
            let request = Request {
                sort,
                reverse,
                ..Default::default()
            };
            let all = v.search(&request, SystemTime::now(), &ticket).unwrap();
            for offset in 0..=all.total + 1 {
                let page = v
                    .search(
                        &Request {
                            offset,
                            limit: 2,
                            ..request.clone()
                        },
                        SystemTime::now(),
                        &ticket,
                    )
                    .unwrap();
                assert_eq!(
                    page.items,
                    all.items[offset.min(all.total)..(offset + 2).min(all.total)]
                );
            }
        }
    }
    generation.cancel();
    assert_eq!(
        v.search(&Request::default(), SystemTime::now(), &ticket)
            .unwrap_err(),
        Error::Cancelled
    );
}

/// Several roots large enough to span many parallel chunks, with repeated
/// names, sizes and times so that every sort needs its tie-breaks.
fn wide() -> FileView {
    let mut view = FileView::default();
    let names = [
        "main.rs",
        "Main.rs",
        "说明.txt",
        "a b.zip",
        "z",
        "数据.CSV",
        "x.rs",
    ];
    for (r, dir) in [r"D:\甲", r"D:\乙", r"E:\丙"].into_iter().enumerate() {
        let mut entries = crate::Snapshot::new();
        for i in 0..900u64 {
            let name = names[(i as usize * 7 + r) % names.len()];
            let path = format!(r"d{}\s{}\{name}", i % 13, i / 13);
            entries.insert(
                path,
                Entry {
                    number: None,
                    directory: i % 11 == 0,
                    size: (i % 9) * 100,
                    modified: Some(
                        UNIX_EPOCH + Duration::from_secs(1_750_000_000 + (i % 4) * 86400),
                    ),
                    created: (i % 3 != 0).then(|| UNIX_EPOCH + Duration::from_secs(i % 6)),
                    attributes: 0,
                },
            );
        }
        view.coverage.push(Coverage {
            root: Root {
                identity: format!("id{r}"),
                alias: format!("r{r}"),
                path: dir.into(),
            },
            entries: Arc::new(entries),
            phase: Phase::Ready,
            verified: true,
            updated: 1,
            watching: true,
            visited: 0,
        });
    }
    view
}

#[test]
fn packed_filters_and_sorts_match_editable_snapshots() {
    let editable = wide();
    let mut packed = editable.clone();
    for coverage in &mut packed.coverage {
        coverage.entries = Arc::new(coverage.entries.iter().collect());
    }
    let ticket = Generation::default().begin();
    let clock = UNIX_EPOCH + Duration::from_secs(1_750_200_000);
    for term in [
        "main",
        "ext:rs",
        "size:>100",
        "dm:today",
        "dc:today",
        "py:sm",
        "!path:s1",
        "file: | folder:",
    ] {
        for sort in [
            Sort::Name,
            Sort::Created,
            Sort::Modified,
            Sort::Size,
            Sort::Path,
        ] {
            let req = Request {
                input: term.into(),
                sort,
                reverse: true,
                limit: 16,
                offset: 1,
                ..Default::default()
            };
            let old = editable
                .search_filtered(&req, clock, &ticket, |_, _, _| Ok(true))
                .unwrap();
            let new = packed.search(&req, clock, &ticket).unwrap();
            assert_eq!(
                (new.total, new.partial, new.items),
                (old.total, old.partial, old.items),
                "{term} {sort:?}"
            );
        }
    }
}

#[test]
fn parallel_scan_matches_the_serial_reference() {
    let view = wide();
    assert!(view.count() > 20 * CHUNK);
    let ticket = Generation::default().begin();
    let clock = UNIX_EPOCH + Duration::from_secs(1_750_200_000);
    for input in [
        "main",
        "*.rs",
        "path:s3",
        r"d1\s3\main",
        r"\d1\s3\main",
        "ext:csv;zip",
        "z | 说明",
        "",
        "!main",
        "@r1 x",
    ] {
        for sort in [
            Sort::Name,
            Sort::Path,
            Sort::Size,
            Sort::Modified,
            Sort::Created,
        ] {
            for (offset, limit, reverse) in [(0, 50, false), (37, 200, true), (0, 2000, false)] {
                for category in [Category::All, Category::Files, Category::Folders] {
                    let request = Request {
                        input: input.into(),
                        sort,
                        offset,
                        limit,
                        reverse,
                        category,
                        ..Default::default()
                    };
                    let fast = view.search(&request, clock, &ticket).unwrap();
                    let serial = view
                        .search_filtered(&request, clock, &ticket, |_, _, _| Ok(true))
                        .unwrap();
                    assert_eq!(fast.total, serial.total, "{input} {sort:?}");
                    assert_eq!(fast.items, serial.items, "{input} {sort:?} {offset}");
                    assert_eq!(fast.partial, serial.partial);
                }
            }
        }
    }
    let mut exported = Vec::new();
    view.visit_export(
        &Request {
            input: "*.rs".into(),
            sort: Sort::Size,
            ..Default::default()
        },
        clock,
        &ticket,
        |h| {
            exported.push(h);
            Ok(())
        },
    )
    .unwrap();
    let all = view
        .search_filtered(
            &Request {
                input: "*.rs".into(),
                sort: Sort::Size,
                limit: 2000,
                ..Default::default()
            },
            clock,
            &ticket,
            |_, _, _| Ok(true),
        )
        .unwrap();
    assert_eq!(exported.len(), all.total);
    assert_eq!(
        exported[..all.items.len().min(exported.len())],
        all.items[..]
    );
}

#[test]
fn disk_trigrams_and_deltas_match_memory_across_queries_and_suggest() {
    let dir = std::env::temp_dir().join(format!(
        "flowgo-disk-query-{}-{}",
        std::process::id(),
        flowgo_core::diagnostics::Operation::begin().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut mem_view = wide();
    let mut disk_view = mem_view.clone();
    for (idx, cov) in disk_view.coverage.iter_mut().enumerate() {
        let seg_path = dir.join(format!("vol-{idx}.seg"));
        let mut writer = crate::disk::SegmentWriter::create(seg_path, 64 * 1024 * 1024).unwrap();
        for (p, e) in cov.entries.iter() {
            writer.push_path(&p, &e).unwrap();
        }
        let seg = writer.finish(None).unwrap();
        cov.entries = Arc::new(crate::Snapshot::from_disk(seg));
    }

    // Apply delta mutations (insert, update, remove, remove_subtree) identically to both views.
    for view in [&mut mem_view, &mut disk_view] {
        let snap = Arc::make_mut(&mut view.coverage[0].entries);
        snap.insert(
            r"delta_dir\CustomWidget.rs",
            Entry {
                number: None,
                directory: false,
                size: 4096,
                modified: Some(UNIX_EPOCH + Duration::from_secs(1_750_200_000)),
                created: None,
                attributes: 0x20,
            },
        );
        snap.insert(
            r"delta_dir\中文文档.txt",
            Entry {
                number: None,
                directory: false,
                size: 2048,
                modified: Some(UNIX_EPOCH + Duration::from_secs(1_750_200_000)),
                created: None,
                attributes: 0x20,
            },
        );
        assert!(snap.remove(Path::new(r"d0\s0\main.rs")).is_some());
        assert!(snap.remove_subtree(Path::new("d2")) > 0);
    }

    let ticket = Generation::default().begin();
    let clock = UNIX_EPOCH + Duration::from_secs(1_750_200_000);
    for input in [
        "main",
        "CustomWidget",
        "*.rs",
        "path:s3",
        r"d1\s3\main",
        r"\d1\s3\main",
        "ext:csv;zip",
        "ext:rs",
        "z | 说明",
        "中文",
        "说明",
        "!main",
        "@r1 x",
        "size:>1kb",
        "dm:today",
        "py:sm",
        r"regex:^main",
        "",
    ] {
        for sort in [
            Sort::Name,
            Sort::Path,
            Sort::Size,
            Sort::Modified,
            Sort::Created,
        ] {
            let request = Request {
                input: input.into(),
                sort,
                limit: 50,
                ..Default::default()
            };
            let mem_page = mem_view.search(&request, clock, &ticket).unwrap();
            let disk_page = disk_view.search(&request, clock, &ticket).unwrap();
            assert_eq!(disk_page.total, mem_page.total, "{input} {sort:?}");
            assert_eq!(disk_page.items, mem_page.items, "{input} {sort:?}");

            let mem_filtered = mem_view
                .search_filtered(&request, clock, &ticket, |_, p, _| Ok(!p.starts_with("s1")))
                .unwrap();
            let disk_filtered = disk_view
                .search_filtered(&request, clock, &ticket, |_, p, _| Ok(!p.starts_with("s1")))
                .unwrap();
            assert_eq!(disk_filtered.total, mem_filtered.total, "filtered {input}");
            assert_eq!(disk_filtered.items, mem_filtered.items, "filtered {input}");
        }
    }

    for term in ["main", "customwidget", "中文", "说明"] {
        let covered = std::collections::HashSet::new();
        let mem_s = mem_view
            .suggest(term, &covered, &ticket, Duration::from_secs(5))
            .unwrap();
        let disk_s = disk_view
            .suggest(term, &covered, &ticket, Duration::from_secs(5))
            .unwrap();
        assert_eq!(disk_s.total, mem_s.total, "suggest {term}");
        assert_eq!(disk_s.items, mem_s.items, "suggest {term}");
    }

    drop(disk_view);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn paged_disk_matches_use_the_right_metadata_after_skips_and_edits() {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let mut view = fixture();
    view.coverage.truncate(1);
    let mut writer =
        crate::disk::SegmentWriter::create(dir.join("rows.seg"), 16 * 1024 * 1024).unwrap();
    let base = Entry {
        number: None,
        directory: false,
        size: 0,
        modified: None,
        created: None,
        attributes: 0x20,
    };
    // More than one parallel run, with repeated names, omitted parents and
    // records that cross both block and directory boundaries.
    for i in 0..(BLOCK_SIZE * 5 + 7) {
        let name = format!(r"g{:04}\nested\item-{:02}.txt", i / 32, i % 32);
        let entry = Entry {
            number: std::num::NonZeroU64::new(i as u64 + 1),
            size: i as u64,
            created: Some(UNIX_EPOCH + Duration::from_secs(i as u64)),
            ..base
        };
        writer.push_path(Path::new(&name), &entry).unwrap();
    }
    let mut snap = crate::Snapshot::from_disk(writer.finish(None).unwrap());
    assert_eq!(snap.remove_subtree(Path::new("g0032")), 32);
    let old = snap.remove(Path::new(r"g0063\nested\item-31.txt")).unwrap();
    snap.insert(r"g0063\nested\item-renamed.txt", old);
    snap.insert(
        r"g0064\nested\item-00.txt",
        Entry {
            size: 99999,
            ..base
        },
    );
    snap.insert(r"g0032\new\item-00.txt", base);
    view.coverage[0].entries = Arc::new(snap);
    let ticket = Generation::default().begin();
    for (input, sort) in [
        ("item", Sort::Name),
        ("ext:txt", Sort::Path),
        ("size:>12", Sort::Size),
        ("item", Sort::Created),
        ("item-00", Sort::Name),
    ] {
        for reverse in [true, false] {
            let req = Request {
                input: input.into(),
                sort,
                reverse,
                limit: 19,
                offset: 77,
                ..Default::default()
            };
            let page = view.search(&req, UNIX_EPOCH, &ticket).unwrap();
            let serial = view
                .search_filtered(&req, UNIX_EPOCH, &ticket, |_, _, _| Ok(true))
                .unwrap();
            assert_eq!(page.total, serial.total);
            assert_eq!(page.items, serial.items);
            assert!(!page.partial);
        }
    }
    let covered = [view.coverage[0].root.path.join(r"g0000\nested\item-00.txt")]
        .into_iter()
        .collect();
    let suggestions = view
        .suggest("item", &covered, &ticket, Duration::MAX)
        .unwrap();
    assert_eq!(suggestions.total, view.count() - 1);
    assert_eq!(suggestions.items.len(), 48);
    assert!(
        suggestions
            .items
            .iter()
            .all(|item| !covered.contains(&item.path))
    );
    assert!(
        view.suggest("item", &covered, &ticket, Duration::ZERO)
            .unwrap()
            .partial
    );
    drop(view);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn warm_columns_preserve_counts_ties_and_edits_across_roots() {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let mut writer =
        crate::disk::SegmentWriter::create(dir.join("bits.seg"), 16 * 1024 * 1024).unwrap();
    // Every block has the same short name. Long names tie on the stored
    // prefix but the best suffix is in the last (incomplete) block.
    let mut entries = crate::Snapshot::new();
    for i in 0..(BLOCK_SIZE * 9 + 13) {
        let name = match i % 8 {
            0 => "src".to_owned(),
            1 => "ſRc".to_owned(),
            2 => "Kit".to_owned(),
            3 => "1234567".to_owned(),
            4 => "项目.rs".to_owned(),
            _ => format!("1234567-{:05}.rs", 99999 - i),
        };
        let path = PathBuf::from(format!(r"p{i:05}\{name}"));
        let entry = Entry {
            number: None,
            directory: i % 16 == 0,
            size: (i % 4096) as u64,
            modified: Some(UNIX_EPOCH + Duration::from_secs(i as u64)),
            created: None,
            attributes: 0,
        };
        writer.push_path(&path, &entry).unwrap();
        entries.insert(path, entry);
    }
    let mut memory = fixture();
    memory.coverage.reverse();
    let mut disk = memory.clone();
    let segment = writer.finish(None).unwrap();
    for range in &mut memory.coverage {
        range.entries = Arc::new(entries.clone());
    }
    for range in &mut disk.coverage {
        range.entries = Arc::new(crate::Snapshot::from_disk(segment.clone()));
    }
    let ticket = Generation::default().begin();
    for edited in [false, true] {
        if edited {
            for view in [&mut disk, &mut memory] {
                let entries = Arc::make_mut(&mut view.coverage[1].entries);
                let mut old = entries.remove(Path::new(r"p00000\src")).unwrap();
                old.size = 8192;
                old.directory = false;
                entries.insert(r"p00000\src", old);
                entries.remove_subtree(Path::new("p00016"));
                let moved = entries.remove(Path::new(r"p00032\src")).unwrap();
                entries.insert(r"p00032\new-src", moved);
            }
        }
        for input in [
            "folder:src",
            "file:src",
            "src",
            "1234567-",
            "1234567",
            "k",
            "s",
            "!k rs",
            "s !src",
            "size:<1kb rs",
            "size:<1kb",
            "rs",
            "项目",
            "file: !s size:>10",
            "rs s !src !kit",
            "s !s",
            "size:>4kb",
        ] {
            for (sort, reverse) in [
                (Sort::Name, false),
                (Sort::Name, true),
                (Sort::Name, false),
                (Sort::Size, true),
                (Sort::Path, true),
                (Sort::Modified, false),
            ] {
                let request = Request {
                    input: input.into(),
                    sort,
                    reverse,
                    offset: 1,
                    limit: 3,
                    ..Default::default()
                };
                let expected = memory.search(&request, UNIX_EPOCH, &ticket).unwrap();
                let page = disk.search(&request, UNIX_EPOCH, &ticket).unwrap();
                assert_eq!(
                    (page.total, page.partial, page.items),
                    (expected.total, expected.partial, expected.items),
                    "{request:?}, edited={edited}"
                );
            }
        }
    }
    // A warmed unrestricted search must never supply counts to a policy.
    let req = Request {
        input: "src".into(),
        ..Default::default()
    };
    // A clean block in the first delta becomes dirty. The old snapshot
    // must retain its own list of suppressed names, even after more edits.
    let previous = disk.clone();
    let count = |view: &FileView| view.search(&req, UNIX_EPOCH, &ticket).unwrap().total;
    let total = count(&previous);
    let removed = Arc::make_mut(&mut disk.coverage[1].entries)
        .remove(Path::new(r"p02048\src"))
        .unwrap();
    assert_eq!(count(&disk), total - 1);
    assert_eq!(count(&previous), total);
    Arc::make_mut(&mut disk.coverage[1].entries).insert(r"p02048\src", removed);
    assert_eq!(count(&disk), total);
    assert_eq!(
        Arc::make_mut(&mut disk.coverage[1].entries).remove_subtree(Path::new("p03072")),
        1
    );
    assert_eq!(count(&disk), total - 1);
    drop(previous);
    assert_eq!(
        disk.search_filtered(&req, UNIX_EPOCH, &ticket, |_, _, _| Ok(false))
            .unwrap()
            .total,
        0
    );
    drop((disk, segment));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn disk_path_candidates_include_parents_roots_and_deltas() {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("paths.seg");
    let mut writer = crate::disk::SegmentWriter::create(path.clone(), 16 * 1024 * 1024).unwrap();
    let entry = Entry {
        number: None,
        directory: false,
        size: 1,
        modified: None,
        created: None,
        attributes: 0,
    };
    let folder = Entry {
        directory: true,
        ..entry
    };
    for i in 0..BLOCK_SIZE {
        writer
            .push_path(Path::new(&format!(r"alpha\file-{i:04}")), &entry)
            .unwrap();
    }
    writer.push_path(Path::new("proxy"), &folder).unwrap();
    writer
        .push_path(Path::new(r"proxy\secrets"), &folder)
        .unwrap();
    // The second block of children shares its entire parent with the first.
    for i in 0..BLOCK_SIZE + 1 {
        writer
            .push_path(Path::new(&format!(r"proxy\secrets\file-{i:04}")), &entry)
            .unwrap();
    }
    writer
        .push_path(Path::new(r"proxy\secrets\socks5-access.json"), &entry)
        .unwrap();
    writer
        .push_path(Path::new(r"proxy\secrets\socks5-accessories\key"), &entry)
        .unwrap();
    writer
        .push_path(Path::new(r"ſrc\中文\demo.txt"), &entry)
        .unwrap();
    writer.finish(None).unwrap().set_persisted(true);
    let segment = DiskSegment::open_file(std::fs::File::open(&path).unwrap(), path).unwrap();
    let mut view = fixture();
    view.coverage.truncate(1);
    view.coverage[0].root.path = r"D:\workspace".into();
    let root = &view.coverage[0].root.path;
    let ticket = Generation::default().begin();
    let (_, expr) = syntax::parse(r"proxy\secrets", UNIX_EPOCH).unwrap();
    assert_eq!(
        expr.plan_blocks(&segment, root).unwrap(),
        syntax::BlockFilter::Blocks(vec![1, 2])
    );
    let mut snapshot = crate::Snapshot::from_disk(segment);
    snapshot.insert(r"delta_only\new_file.txt", entry);
    view.coverage[0].entries = Arc::new(snapshot);
    let mut seen = Vec::new();
    let filtered = view
        .search_filtered(
            &Request {
                input: r"alpha\file-0001 | new_file | socks5-access.json".into(),
                offset: 1,
                limit: 1,
                sort: Sort::Path,
                ..Default::default()
            },
            UNIX_EPOCH,
            &ticket,
            |_, path, _| {
                seen.push(path.to_owned());
                Ok(!path.starts_with("delta_only"))
            },
        )
        .unwrap();
    assert_eq!(
        seen,
        [
            Path::new(r"alpha\file-0001"),
            Path::new(r"delta_only\new_file.txt"),
            Path::new(r"proxy\secrets\socks5-access.json"),
        ]
    );
    assert_eq!(filtered.total, 2);
    assert_eq!(
        filtered.items[0].path,
        view.coverage[0].root.path.join(&seen[2])
    );
    for (input, expected) in [
        (r"proxy\secrets\socks5-access", 2),
        (r"\PROXY\secrets\socks5-access", 2),
        (r"workspace\proxy\secrets", BLOCK_SIZE + 4),
        (r"proxy\secrets\", BLOCK_SIZE + 3),
        (r"proxy\sec*\key", 1),
        (r"src\中文\demo", 1),
        (r"delta_only\new", 1),
        (r"alpha\file | proxy\secrets\socks5", BLOCK_SIZE + 2),
        (r"proxy\secrets\socks5 !path:accessories", 1),
        (r"path:workspace", 2 * BLOCK_SIZE + 7),
        (r"D:\workspace\proxy\secrets\socks5-access.json", 1),
        (r"d:\WORKSPACE\proxy\secrets", BLOCK_SIZE + 3),
        (r"D:\workspace\delta_only\new_file.txt", 1),
        (r"E:\workspace\proxy", 0),
    ] {
        let request = Request {
            input: input.into(),
            ..Default::default()
        };
        let page = view.search(&request, UNIX_EPOCH, &ticket).unwrap();
        assert_eq!(page.total, expected, "{input}");
        let filtered = view
            .search_filtered(&request, UNIX_EPOCH, &ticket, |_, _, _| Ok(true))
            .unwrap();
        assert_eq!(filtered.total, expected, "filtered {input}");
        assert_eq!(filtered.items, page.items, "{input}");
    }
    drop(view);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "release-mode disk path query timings"]
fn bench_path_fragments() {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let mut view = fixture();
    view.coverage.truncate(1);
    let path = dir.join("bench.seg");
    let start = Instant::now();
    let mut writer = crate::disk::SegmentWriter::create(path.clone(), 128 * 1024 * 1024).unwrap();
    let entry = Entry {
        number: None,
        directory: false,
        size: 1,
        modified: None,
        created: None,
        attributes: 0,
    };
    for i in 0..262144 {
        let suffix = if i == 123456 {
            r"proxy\secrets\socks5-access.json"
        } else {
            r"assets\images\thumbnail.png"
        };
        writer
            .push_path(
                Path::new(&format!(
                    r"projects\repo-{:05}\item-{i:06}\{suffix}",
                    i / 128
                )),
                &entry,
            )
            .unwrap();
    }
    let segment = writer.finish(None).unwrap();
    eprintln!(
        "build={:?} bytes={}",
        start.elapsed(),
        std::fs::metadata(path).unwrap().len()
    );
    view.coverage[0].entries = Arc::new(crate::Snapshot::from_disk(segment));
    let ticket = Generation::default().begin();
    for (input, count) in [
        (r"proxy\secrets\socks5-access", 1),
        (r"\proxy\secrets\socks5-access", 1),
        (r"proxy\secrets\", 1),
        (r"\missing\name", 0),
        ("socks5-access", 1),
    ] {
        let request = Request {
            input: input.into(),
            limit: 8,
            ..Default::default()
        };
        let mut times = Vec::new();
        for _ in 0..11 {
            let start = Instant::now();
            let page = view.search(&request, UNIX_EPOCH, &ticket).unwrap();
            times.push(start.elapsed());
            assert_eq!(page.total, count);
        }
        let first = times[0];
        times.sort();
        eprintln!("{input} first={first:?} median={:?}", times[5]);
    }
    drop(view);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Names on which a shortcut of the segment scan could disagree with the
/// full test of the in-memory path.
fn awkward_paths() -> Vec<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let lone = OsString::from_wide(&[0xd800, b'm' as u16, b'a' as u16, b'.' as u16, b'r' as u16]);
    let names = [
        "main.rs",
        "MAIN.RS",
        "domain.Rs",
        "main",
        ".main",
        "main.",
        "main.tar.gz",
        "ma in.rs",
        "ſkin.rs",
        "Kit.TXT",
        "sKin.txt",
        "İma.md",
        "ima.md",
        "É.RS",
        "é.rs",
        "Straße.zip",
        "ＭＡＩＮ.rs",
        "报告.PDF",
        "报告 main.docx",
        "说明书.txt",
        "S",
        "k",
        "0",
        "..rs",
        "a.ſh",
        "picture.JPG",
        "setup.exe",
        "report-2024.pdf",
        "x.Ｒｓ",
        "index.js",
    ];
    // The parents contain needles of their own, and one is not Unicode.
    let parents = [
        "",
        "main",
        "src",
        r"main\src",
        r"报告\main.rs",
        "KIN",
        r"src\skin.txt",
        "z.rs",
    ];
    let mut paths = Vec::new();
    for round in 0..14 {
        for parent in parents {
            for name in names {
                paths.push(Path::new(parent).join(format!("r{round:02}")).join(name));
            }
        }
        let base = PathBuf::from(format!("w{round:02}"));
        paths.push(base.join(&lone));
        paths.push(base.join(&lone).join("main.rs"));
        paths.push(base.join(&lone).join("报告.pdf"));
    }
    paths
}

#[test]
fn every_kind_of_name_matches_the_same_with_and_without_a_name_table() {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    // One kind of name per block, so that a wrong conclusion about letters,
    // case folding, kind or size loses a whole block of matches.
    let names = [
        "ſRc",
        "\u{212a}it",
        "İma",
        "ｍａｉｎ",
        "报告",
        "0",
        "MAIN.RS",
        "a.JS",
        "éa",
        "folder",
        "ß",
    ];
    let mut writer =
        crate::disk::SegmentWriter::create(dir.join("screen.seg"), 16 * 1024 * 1024).unwrap();
    let mut entries = crate::Snapshot::new();
    for i in 0..names.len() * BLOCK_SIZE {
        let block = i / BLOCK_SIZE;
        let directory = names[block] == "folder";
        let path = PathBuf::from(format!(r"{i:06}\{}", names[block]));
        let entry = Entry {
            number: None,
            directory,
            size: if directory { 0 } else { 1 << (block * 3) },
            modified: None,
            created: None,
            attributes: 0,
        };
        writer.push_path(&path, &entry).unwrap();
        entries.insert(path, entry);
    }
    let segment = writer.finish(None).unwrap();
    assert_eq!(segment.block_count(), names.len());
    let path = segment.path().to_owned();
    let unnamed = DiskSegment::open_file(std::fs::File::open(&path).unwrap(), path).unwrap();
    unnamed.set_persisted(false);
    assert!(segment.names().is_some() && unnamed.names().is_none());
    let mut memory = fixture();
    memory.coverage.truncate(1);
    memory.coverage[0].entries = Arc::new(entries);
    let disks = [segment, unnamed].map(|segment| {
        let mut disk = memory.clone();
        disk.coverage[0].entries = Arc::new(crate::Snapshot::from_disk(segment));
        disk
    });
    let ticket = Generation::default().begin();
    for input in [
        "src",
        "s",
        "kit",
        "KIT",
        "İma",
        "ima",
        "i | src",
        "MAIN",
        "main ext:rs",
        "*.js",
        "ext:js;rs",
        "ext:js !main",
        "m*n",
        "case:main",
        "case:MAIN",
        "regex:(?i)src",
        r#"regex:"(SRC|MAIN)""#,
        "报告",
        "ß",
        "é",
        "py:bg | src",
        "folder:folder",
        "file:folder",
        "folder: file:",
        "folder: | src",
        "!src main",
        "ma rs !src",
        "ma rs",
        "sr it",
        "size:1",
        "size:8",
        "size:<9",
        "size:>511 ma",
        "size:>1kb size:<1mb",
        "size:0",
        "size:0 | folder:",
        "!folder:",
    ] {
        for category in [Category::All, Category::Folders, Category::Code] {
            let request = Request {
                input: input.into(),
                category,
                ..Default::default()
            };
            let expected = memory.search(&request, UNIX_EPOCH, &ticket).unwrap();
            // The second search starts from what the first one learned.
            for disk in disks.iter().chain(&disks) {
                let page = disk.search(&request, UNIX_EPOCH, &ticket).unwrap();
                assert_eq!(
                    (page.total, page.partial, page.items),
                    (expected.total, expected.partial, expected.items.clone()),
                    "{request:?}"
                );
            }
        }
    }
    drop(disks);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn segment_shortcuts_agree_with_the_full_test_on_awkward_names() {
    const DAY: u64 = 86_400;
    let clock = UNIX_EPOCH + Duration::from_secs(1_750_200_000);
    let entry = |i: u64| Entry {
        number: None,
        directory: i.is_multiple_of(17),
        // Zero for folders; rare large ones leave whole blocks out of range.
        size: match i {
            i if i.is_multiple_of(17) => 0,
            i if i.is_multiple_of(1999) => 5 << 30,
            i => i % 5000,
        },
        modified: (!i.is_multiple_of(7)).then(|| clock - Duration::from_secs(i % 40 * DAY / 4)),
        created: (i > 2000).then(|| UNIX_EPOCH + Duration::from_secs(i * DAY)),
        attributes: 0,
    };
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let mut memory = fixture();
    memory.coverage.truncate(1);
    let mut entries = crate::Snapshot::new();
    for (i, path) in awkward_paths().into_iter().enumerate() {
        entries.insert(path, entry(i as u64));
    }
    let mut writer =
        crate::disk::SegmentWriter::create(dir.join("names.seg"), 64 * 1024 * 1024).unwrap();
    for (path, entry) in entries.iter() {
        writer.push_path(&path, &entry).unwrap();
    }
    let segment = writer.finish(None).unwrap();
    assert!(segment.block_count() > 3);
    memory.coverage[0].entries = Arc::new(entries);
    let mut disk = memory.clone();
    disk.coverage[0].entries = Arc::new(crate::Snapshot::from_disk(segment));

    let ticket = Generation::default().begin();
    for edited in [false, true] {
        if edited {
            for view in [&mut memory, &mut disk] {
                let entries = Arc::make_mut(&mut view.coverage[0].entries);
                assert!(entries.remove_subtree(Path::new(r"src\r03")) > 0);
                assert!(entries.remove_subtree(Path::new("w05")) > 0);
                assert!(entries.remove(Path::new(r"main\r01\ſkin.rs")).is_some());
                for (i, path) in awkward_paths().into_iter().enumerate().step_by(97) {
                    entries.insert(path, entry(i as u64 + 1));
                }
                entries.insert(r"new\main.rs", entry(3));
            }
        }
        for input in [
            "",
            "main",
            "MAIN",
            "s",
            "k",
            "skin",
            "Kit",
            "ima",
            "İma",
            "É",
            "é.rs",
            "ß",
            "ＭＡＩＮ",
            "报告",
            "报告 main",
            "报 | skin",
            "main | kit | 0 | s | k",
            "!main",
            "!s",
            "!报告",
            "!ext:rs",
            "ma*n",
            "m?in.rs",
            "*.rs",
            "*s",
            "ma*rs",
            "case:main",
            "case:ſkin",
            "ww:main",
            "wfn:s",
            "wfn:MAIN.rs",
            "regex:^main",
            "regex:(?i)SKIN",
            "regex:SKIN",
            "regex:ſ",
            "regex:(?i)k",
            "regex:S",
            r"regex:\.rs$",
            r"regex:(?i)\.RS$",
            r#"regex:"^ma.*\.(rs|gz)$""#,
            r#"regex:"(main|报告)\..""#,
            r"regex:(?i)é\.rs",
            "regex:[İi]ma",
            "regex:ＭＡＩＮ",
            r#"regex:"\d{4}|x""#,
            r#"regex:"a|b|c|d|e""#,
            "regex:^.$",
            "!regex:main",
            r"regex:main size:<100 !regex:\.rs$",
            r"regex:^m | regex:pdf$",
            "ext:rs",
            "ext:RS;txt",
            "ext:sh",
            "ext:ｒｓ",
            "ext:gz;zip;pdf;js;md",
            ".rs",
            "py:baogao",
            "py:main",
            "pysx:bg",
            "py:s",
            "py:k",
            "folder:",
            "file:main",
            "folder:main",
            "pic:",
            "exe: | doc:报告",
            "size:>1gb",
            "size:>1gb | kit",
            "!size:>1gb",
            "size:0",
            "size:<100 s",
            "size:>9gb",
            "dm:today",
            "dm:last7days main",
            "!dm:today",
            "dc:today",
            "dc:1975-01-01..1975-12-31",
            "dc:1960-01-01..1969-12-31",
            "path:main",
            r"main\r01",
            r"main\src\r02\s",
            "r03 | w05",
            r"path:kin",
            "<main | 报告> !rs",
            "*",
            "*.*",
            "?????",
            "??",
            "!*.*",
            "m*n | *报*",
            "case:m*n",
            "case:*S",
            "path:s",
            "path:MAIN",
            "case:path:main",
            "!path:main",
            "path:main folder:",
            r"path:main\ .rs",
            r"path:r0?\main",
            r"path:r01\main\",
            r"path:\main",
            r"!path:src\r",
            r"src\ s",
            "folder: | main",
            "folder: size:0",
            "file:",
            "!folder:",
            "folder:s",
            "folder: dm:last7days",
            r"path:main | r01\ | size:>1gb",
        ] {
            for (sort, reverse) in [
                (Sort::Name, false),
                (Sort::Path, false),
                (Sort::Size, true),
                (Sort::Modified, true),
                (Sort::Created, false),
            ] {
                for (category, min_bytes, modified_days) in [
                    (Category::All, 0, 0),
                    (Category::Files, 4000, 0),
                    (Category::Code, 0, 2),
                    (Category::All, 6 << 30, 1),
                ] {
                    let request = Request {
                        input: input.into(),
                        sort,
                        reverse,
                        category,
                        min_bytes,
                        modified_days,
                        offset: 3,
                        limit: 40,
                        ..Default::default()
                    };
                    let what = format!("{input:?} {sort:?} {category:?} {min_bytes} {edited}");
                    let expected = memory.search(&request, clock, &ticket).unwrap();
                    let page = disk.search(&request, clock, &ticket).unwrap();
                    assert_eq!(page.total, expected.total, "{what}");
                    assert_eq!(page.items, expected.items, "{what}");
                    // Skipping a block can only hide names that cannot match.
                    assert!(expected.partial || !page.partial, "{what}");
                }
            }
        }
        for term in [
            "main", "s", "k", "skin", "报告", "bg", "baogao", "main rs", "É", "ima", "0",
        ] {
            let covered = std::collections::HashSet::new();
            let expected = memory
                .suggest(term, &covered, &ticket, Duration::MAX)
                .unwrap();
            let page = disk
                .suggest(term, &covered, &ticket, Duration::MAX)
                .unwrap();
            assert_eq!(page.total, expected.total, "suggest {term} {edited}");
            assert_eq!(page.items, expected.items, "suggest {term} {edited}");
        }
    }
    drop(disk);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_column_scan_teaches_later_ones_which_blocks_to_skip() {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let day = |n: u64| UNIX_EPOCH + Duration::from_secs(n * 86_400 + 43_200);
    let mut writer =
        crate::disk::SegmentWriter::create(dir.join("zones.seg"), 16 * 1024 * 1024).unwrap();
    for i in 0..BLOCK_SIZE as u64 * 4 {
        let block = i / BLOCK_SIZE as u64;
        let entry = Entry {
            number: None,
            directory: false,
            size: block * 1000 + i % 7,
            // The last block has no dates at all.
            modified: (block < 3).then(|| day(1000 + block * 100 + i % 5)),
            created: None,
            attributes: 0,
        };
        writer
            .push_path(Path::new(&format!("{i:05}-b{block}")), &entry)
            .unwrap();
    }
    let built = writer.finish(None).unwrap();
    assert!((0..4).all(|id| built.zone(id).is_some()));
    // Reopen without verification to exercise lazy column learning.
    let path = built.path().to_owned();
    built.set_persisted(true);
    drop(built);
    let segment = DiskSegment::open_file(std::fs::File::open(&path).unwrap(), path).unwrap();
    let mut view = fixture();
    view.coverage.truncate(1);
    let root = view.coverage[0].root.path.clone();
    view.coverage[0].entries = Arc::new(crate::Snapshot::from_disk(segment.clone()));
    let plan = |input: &str| {
        let (_, expr) = syntax::parse(input, UNIX_EPOCH).unwrap();
        expr.plan_blocks(&segment, &root).unwrap()
    };
    let total = |input: &str| {
        let request = Request {
            input: input.into(),
            ..Default::default()
        };
        view.search(&request, UNIX_EPOCH, &Generation::default().begin())
            .unwrap()
            .total
    };
    use syntax::BlockFilter::{All, Blocks, Empty};
    assert_eq!(plan("size:>2500"), All);
    // The name selects one block, so only that one is learned.
    assert_eq!(total("size:>0 -b1"), BLOCK_SIZE);
    assert_eq!(plan("size:>2500"), Blocks(vec![0, 2, 3]));
    assert_eq!(total("size:>2500"), BLOCK_SIZE);
    for (input, blocks) in [
        ("size:>2500", Blocks(vec![3])),
        ("size:>=3006", Blocks(vec![3])),
        ("size:>3006", Empty),
        ("size:<10", All),
        ("!size:>2500", All),
        ("size:>2500 | size:>3006", Blocks(vec![3])),
        // 1100 days after 1970-01-01.
        ("dm:1973-01-05", Blocks(vec![1])),
        ("dm:1973-01-05..1973-06-30", Blocks(vec![1, 2])),
        ("dm:2020-01-01", Empty),
        ("dc:2020-01-01", Empty),
        ("size:>1500 dm:1973-01-05", Empty),
    ] {
        assert_eq!(plan(input), blocks, "{input}");
    }
    assert_eq!(total("dm:1973-01-05"), BLOCK_SIZE.div_ceil(5));
    assert_eq!(total("dm:2020-01-01"), 0);
    drop((view, segment));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sorted_pages_only_count_blocks_that_cannot_enter_them() {
    const BLOCKS: u64 = 24;
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    std::fs::create_dir(&dir).unwrap();
    let day = |n: u64| UNIX_EPOCH + Duration::from_secs(n * 86_400);
    let path = |i: u64| format!("{i:05}-{}", ["ab", "b", "xa"][i as usize % 3]);
    let entry = |i: u64| {
        let block = i / BLOCK_SIZE as u64;
        // Shuffled blocks, equal values across the bounds, folders in all of
        // them, and some without any time.
        let rank = block * 17 % BLOCKS / 2;
        let directory = i.is_multiple_of(11);
        Entry {
            number: None,
            directory,
            size: if directory { 0 } else { rank * 10 + i % 21 },
            modified: (block % 5 != 4).then(|| day(9000 + rank * 10 + i % 21)),
            created: (!i.is_multiple_of(5)).then(|| day(9000 - rank * 10 - i % 21)),
            attributes: 0,
        }
    };
    let mut entries = crate::Snapshot::new();
    let mut writer =
        crate::disk::SegmentWriter::create(dir.join("sorted.seg"), 64 * 1024 * 1024).unwrap();
    for i in 0..BLOCK_SIZE as u64 * BLOCKS {
        writer.push_path(Path::new(&path(i)), &entry(i)).unwrap();
        entries.insert(path(i), entry(i));
    }
    let segment = writer.finish(None).unwrap();
    let mut memory = fixture();
    memory.coverage.truncate(1);
    memory.coverage[0].entries = Arc::new(entries);
    let mut disk = memory.clone();
    disk.coverage[0].entries = Arc::new(crate::Snapshot::from_disk(segment.clone()));

    let ticket = Generation::default().begin();
    let request = |sort, reverse, input: &str| Request {
        input: input.into(),
        sort,
        reverse,
        limit: 50,
        ..Default::default()
    };
    let learn = request(Sort::Size, false, "");
    disk.search(&learn, UNIX_EPOCH, &ticket).unwrap();
    assert!((0..BLOCKS as usize).all(|id| segment.zone(id).is_some()));
    for edited in [false, true] {
        if edited {
            for view in [&mut memory, &mut disk] {
                let entries = Arc::make_mut(&mut view.coverage[0].entries);
                for i in (0..BLOCK_SIZE as u64 * BLOCKS).step_by(997) {
                    if i.is_multiple_of(2) {
                        assert!(entries.remove(Path::new(&path(i))).is_some());
                    } else {
                        entries.insert(path(i), entry(i * 7 % 20_000));
                        // Ties with a row of the segment next to it.
                        entries.insert(format!("{}-new", path(i)), entry(i));
                    }
                }
            }
        }
        for (sort, reverse, skips) in [
            (Sort::Size, true, true),
            (Sort::Size, false, false),
            (Sort::Modified, true, true),
            (Sort::Modified, false, true),
            (Sort::Created, true, true),
            (Sort::Created, false, true),
            (Sort::Name, true, false),
            (Sort::Path, false, false),
        ] {
            for input in ["", "xa", "size:>=100", "dm:1994-11-01..1995-01-01"] {
                let what = format!("{sort:?} {reverse} {input:?} {edited}");
                let request = request(sort, reverse, input);
                let expected = memory.search(&request, UNIX_EPOCH, &ticket).unwrap();
                assert_eq!(
                    disk.search(&request, UNIX_EPOCH, &ticket).unwrap().items,
                    expected.items,
                    "{what}"
                );
                // A single worker sees most blocks after it has filled a page.
                let roots: Arc<[OwnedRoot]> = Arc::new([OwnedRoot {
                    root: disk.coverage[0].root.clone(),
                    entries: disk.coverage[0].entries.clone(),
                }]);
                let expr = syntax::parse(input, UNIX_EPOCH).unwrap().1;
                let filters_meta = expr.needs_meta();
                let criteria = Criteria::new(&request, UNIX_EPOCH, expr);
                // Once from the columns, unless these pick the page as well.
                let lookup = (!matches!(sort, Sort::Name | Sort::Path)).then(|| {
                    let filter = columns::Filter::new(&criteria).unwrap();
                    Lookup::new(&roots, filter, &criteria).unwrap()
                });
                let blocks = vec![Some(criteria.blocks(&segment, &roots[0].root))];
                for (lookup, blocks) in lookup
                    .map(|(lookup, blocks)| (Some(lookup), blocks))
                    .into_iter()
                    .chain([(None, blocks)])
                {
                    let mut jobs = plan_jobs(&roots, &blocks, lookup.as_deref());
                    let plan = Plan {
                        lookup,
                        roots: roots.clone(),
                        with_paths: false,
                        need_meta: filters_meta || !matches!(sort, Sort::Name | Sort::Path),
                        filters_meta,
                        keep_path: false,
                        keep: Some(request.limit),
                        ticket: ticket.clone(),
                        criteria: criteria.clone(),
                        request: request.clone(),
                    };
                    let mut total = None;
                    if let Some(lookup) = &plan.lookup {
                        let found = plan.work(jobs.iter(), false).unwrap();
                        let disk = roots[0].entries.disk_snapshot().unwrap();
                        let page = lookup.page(0, disk, &request, request.limit);
                        total = Some(found.total + page.unwrap().count);
                        // The edits are in memory.
                        jobs = record_jobs(&[Some(lookup.matched(0))]);
                        let none = [Some(syntax::BlockFilter::Empty)];
                        jobs.extend(plan_jobs(&roots, &none, None));
                    }
                    let mut found = plan.work(jobs.iter(), total.is_some()).unwrap();
                    found.items.sort_by(|a, b| {
                        compare_match(&plan.request, &plan.borrow(a), &plan.borrow(b))
                    });
                    assert_eq!(total.unwrap_or(found.total), expected.total, "{what}");
                    let mut page: Vec<_> = found.items.iter().map(|m| plan.borrow(m)).collect();
                    read_rows(&mut page).unwrap();
                    let items: Vec<_> = page.iter().map(|m| m.hit().unwrap()).collect();
                    drop(page);
                    assert_eq!(items, expected.items, "{what}");
                    let worker = Collector {
                        plan: &plan,
                        cutoff: found.items.len().checked_sub(1),
                        found,
                    };
                    let last = worker.found.items.last().unwrap().entry;
                    let mut skipped = 0;
                    for id in 0..BLOCKS {
                        if worker.beyond_block(segment.zone(id as usize).unwrap()) {
                            skipped += 1;
                            // Equal rows of another root could still come first.
                            let rows = id * BLOCK_SIZE as u64..(id + 1) * BLOCK_SIZE as u64;
                            assert!(
                                rows.map(entry).all(|entry| {
                                    let key = |entry| (&b""[..], entry);
                                    compare_key(
                                        &plan.request,
                                        key(Some(&entry)),
                                        key(last.as_ref()),
                                    ) == Ordering::Greater
                                }),
                                "{what} {id}"
                            );
                        }
                    }
                    assert_eq!(skipped > 0, skips, "{what}");
                }
            }
        }
    }
    drop((disk, segment));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn day_ranges_match_the_local_calendar_and_accept_extreme_dates() {
    use chrono::{DateTime, Local, NaiveDate};
    let parse = |input: &str| match syntax::parse(input, UNIX_EPOCH) {
        Ok((_, syntax::Expr::Any(any))) => match &any[..] {
            [syntax::Expr::All(all)] => match all[..] {
                [syntax::Expr::Date(days, _)] => days,
                _ => panic!("{input}"),
            },
            _ => panic!("{input}"),
        },
        _ => panic!("{input}"),
    };
    // A year of half hours, just before and just after each.
    let (first, last) = ("2023-12-30", "2024-03-31");
    let days = parse(&format!("dm:{first}..{last}"));
    let expected = first.parse::<NaiveDate>().unwrap()..=last.parse::<NaiveDate>().unwrap();
    for i in 0..365 * 48 {
        let time = UNIX_EPOCH + Duration::from_secs(1_690_000_000 / 1800 * 1800 + i * 1800);
        for time in [time - Duration::from_nanos(100), time] {
            let day = DateTime::<Local>::from(time).date_naive();
            assert_eq!(days.contains(time), expected.contains(&day), "{day}");
        }
    }
    let before_epoch = UNIX_EPOCH - Duration::from_millis(1);
    let day = DateTime::<Local>::from(before_epoch).date_naive();
    assert!(parse(&format!("dm:{day}")).contains(before_epoch));
    assert!(parse("dm:0001-01-01..9999-12-31").contains(UNIX_EPOCH));
    let (min, max) = (NaiveDate::MIN, NaiveDate::MAX);
    assert!(parse(&format!("dm:{min}..{max}")).contains(UNIX_EPOCH));
    assert!(!parse(&format!("dm:{max}")).contains(UNIX_EPOCH));
    assert!(!parse(&format!("dm:{min}")).contains(UNIX_EPOCH));
    assert!(syntax::DayRange::recent(u32::MAX, UNIX_EPOCH).contains(UNIX_EPOCH));
}

#[test]
fn extensions_are_split_like_the_standard_library() {
    for name in [
        "a.rs",
        "a.",
        ".a",
        "a",
        "a.b.c",
        "..",
        "..a",
        "a..",
        "...",
        "....a",
        "说明.文档",
        ".",
        "a.b ",
    ] {
        // `Path` gives special names no file name at all.
        let expected = Path::new(name).extension().map(OsStr::as_encoded_bytes);
        assert_eq!(syntax::extension(name.as_bytes()), expected, "{name}");
    }
}
