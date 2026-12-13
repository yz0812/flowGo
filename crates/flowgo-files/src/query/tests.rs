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
                path.into(),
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
