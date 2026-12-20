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
