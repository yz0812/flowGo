use super::*;
use crate::Coverage;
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
fn boolean_exclusions_patterns_sizes_and_local_time() {
    let expected = [
        (r"@demo ext:rs;toml !\target\", 2),
        (r"D:\项目甲\ main.rs", 2),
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
