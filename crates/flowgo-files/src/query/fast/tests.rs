use super::*;
use flowgo_core::Generation;
use std::time::UNIX_EPOCH;

fn sample() -> FileView {
    static FIXTURE: OnceLock<FileView> = OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            let names = [
                "Main.RS",
                "main.rs",
                ".rs",
                "项目.txt",
                "资料.É",
                ".hidden.rs",
                "read.me.",
                "Main.rs",
                "🏠.TXT",
                "straße.Md",
                "中Eng文",
                "说明 1.txt",
                "z",
                "æ",
                "X.rs",
                "subdir.rs",
            ];
            let count = MIN_ROWS + 64;
            let entries = (0..count)
                .map(|i| {
                    let name = names[i % names.len()];
                    let path = format!(r"组{:04}\{name}", i / names.len());
                    let entry = Entry {
                        number: None,
                        directory: name == "subdir.rs",
                        size: i as u64,
                        modified: None,
                        created: None,
                        attributes: 0,
                    };
                    (PathBuf::from(path), entry)
                })
                .collect();
            let mut view = FileView::default();
            view.revision = 7;
            view.coverage.push(Coverage {
                root: Root {
                    path: r"D:\Synthetic".into(),
                    alias: "demo".into(),
                    identity: "dir:1".into(),
                },
                phase: Phase::Ready,
                watching: false,
                verified: true,
                visited: count,
                updated: 1,
                entries: Arc::new(entries),
            });
            view.prepare_names(&Generation::default().begin());
            assert!(view.name_bytes() > 0);
            assert_eq!(view.count(), count);
            view
        })
        .clone()
}

#[test]
fn suggestions_match_uncached_unicode_ranking_and_exclusions() {
    let view = sample();
    let plain = view.for_policy();
    let ticket = Generation::default().begin();
    let excluded = [view.coverage[0].root.path.join(r"组0000\Main.RS")]
        .into_iter()
        .collect();
    for term in ["ＭＡＩＮ", "中eng", "资料 é"] {
        let query = |v: &FileView| {
            v.suggest(term, &excluded, &ticket, std::time::Duration::from_secs(30))
                .unwrap()
        };
        let expected = query(&plain);
        let actual = query(&view);
        assert!(!actual.partial && !expected.partial);
        assert!(actual.total > 0);
        assert_eq!(actual.total, expected.total);
        assert_eq!(actual.items, expected.items);
    }
}

fn request(term: &str) -> Request {
    Request {
        input: term.into(),
        limit: 8,
        ..Default::default()
    }
}
fn compare_pages(view: &FileView, req: &Request) {
    let ticket = Generation::default().begin();
    let actual = search(view, req, UNIX_EPOCH, &ticket).expect("expected accelerated path");
    let expected = view
        .search_filtered(req, UNIX_EPOCH, &ticket, |_, _, _| Ok(true))
        .unwrap();
    assert_eq!(actual.total, expected.total, "{}", req.input);
    assert_eq!(actual.items, expected.items, "{}", req.input);
    assert_eq!(actual.partial, expected.partial);
    assert_eq!(actual.revision, expected.revision);
}

#[test]
fn accelerated_matches_the_reference_order_counts_and_boundaries() {
    let mut view = sample();
    for term in [
        "@DEMO main",
        "wfn:main.rs",
        "case:Main",
        "regex:^M.*[sS]$",
        "项目",
        "missingzz",
        "py:xiangmu",
        "pysx:xm",
        "path:组4099",
        r"path:组4099\main",
        "path:Synthetic",
        "path:组40*in.rs",
        "path:txt",
        "ext:rs;é;md",
        "ext:txt",
        "*.rs",
        "🏠",
    ] {
        compare_pages(&view, &request(term));
    }
    for shortcut in ["f main", "d rs", "es ", "f @demo ext:rs", "d @demo"] {
        compare_pages(&view, &Request::shortcut(shortcut).unwrap());
    }
    let mut req = request("*");
    req.root = Some("dir:1".into());
    req.offset = 262;
    req.limit = 250;
    compare_pages(&view, &req);
    req.input = "path:组4099".into();
    compare_pages(&view, &req);
    view.coverage[0].phase = Phase::Paused;
    compare_pages(&view, &request("main"));
}

#[test]
fn scoped_readers_cannot_reuse_derived_names_or_skip_their_policy() {
    let mut view = sample();
    let ticket = Generation::default().begin();
    let req = request("ext:rs");
    let scoped = view.for_policy();
    assert_eq!(scoped.name_bytes(), 0);
    assert!(search(&scoped, &req, UNIX_EPOCH, &ticket).is_none());
    let mut calls = 0;
    let page = view
        .search_filtered(&req, UNIX_EPOCH, &ticket, |_, _, _| {
            calls += 1;
            Ok(false)
        })
        .unwrap();
    assert!(calls > 0 && page.items.is_empty() && page.total == 0);
    view.coverage.clear();
    assert_eq!(
        view.search(&req, UNIX_EPOCH, &ticket).unwrap_err(),
        Error::UnknownRoot
    );
    let data = serde_json::to_value(&view).unwrap();
    assert!(data.get("names").is_none());
    let restored: FileView = serde_json::from_value(data).unwrap();
    assert_eq!(restored.name_bytes(), 0);
}

#[test]
fn changes_to_phase_scope_identity_or_snapshot_invalidate_cached_matches() {
    let ticket = Generation::default().begin();
    let req = request("main");
    let mut view = sample();
    for (verified, phase) in [
        (false, Phase::Ready),
        (true, Phase::Offline),
        (true, Phase::Failed),
    ] {
        view.coverage[0].verified = verified;
        view.coverage[0].phase = phase;
        assert_eq!(
            view.search(&req, UNIX_EPOCH, &ticket).unwrap_err(),
            Error::Unavailable
        );
    }
    view.coverage[0].phase = Phase::Ready;
    view.coverage[0].root.identity = "dir:2".into();
    assert!(search(&view, &req, UNIX_EPOCH, &ticket).is_none());
    view.coverage[0].root.identity = "dir:1".into();
    view.coverage[0].root.path = r"D:/Synthetic".into();
    assert!(search(&view, &req, UNIX_EPOCH, &ticket).is_none());
    let mut view = sample();
    Arc::make_mut(&mut view.coverage[0].entries).clear();
    assert!(search(&view, &req, UNIX_EPOCH, &ticket).is_none());
    assert_eq!(view.search(&req, UNIX_EPOCH, &ticket).unwrap().total, 0);
}

#[test]
fn unsupported_requests_and_extra_roots_keep_all_reference_checks() {
    let ticket = Generation::default().begin();
    let mut view = sample();
    for req in [
        Request {
            sort: Sort::Modified,
            ..request("main")
        },
        Request {
            limit: 0,
            ..request("main")
        },
        Request {
            offset: usize::MAX,
            ..request("main")
        },
        Request {
            offset: 505,
            ..request("main")
        },
        Request {
            reverse: true,
            ..request("main")
        },
        Request {
            min_bytes: 1,
            ..request("main")
        },
        Request {
            modified_days: 1,
            ..request("main")
        },
        Request {
            category: Category::Code,
            ..request("main")
        },
        request("!main"),
        request("main | z"),
        request("ext:"),
        request(r"D:\Synthetic"),
    ] {
        assert!(search(&view, &req, UNIX_EPOCH, &ticket).is_none());
    }
    let mut other = view.coverage[0].clone();
    other.root.identity = "dir:2".into();
    other.root.alias = "other".into();
    view.coverage.push(other);
    assert!(search(&view, &request("main"), UNIX_EPOCH, &ticket).is_none());
    compare_pages(&view, &request("@demo main"));
}

#[test]
fn expired_generation_partial_build_and_out_of_budget_leave_no_bad_cache() {
    let source = sample();
    let view = source.for_policy();
    let early = view.for_policy();
    let generation = Generation::default();
    let expired = generation.begin();
    let live = generation.begin();
    assert_eq!(
        source
            .search(&request("main"), UNIX_EPOCH, &expired)
            .unwrap_err(),
        Error::Cancelled
    );
    view.prepare_names(&expired);
    assert_eq!(view.name_bytes(), 0);
    let calls = AtomicUsize::new(0);
    view.prepare_while(|| calls.fetch_add(1, Ordering::Relaxed) < 2);
    assert_eq!(view.name_bytes(), 0);
    let used = MAX_BYTES - 700_000;
    let budget = Budget(AtomicUsize::new(used));
    assert!(Part::build(&view.coverage[0], &budget, &|| true).is_none());
    assert_eq!(budget.remaining(), MAX_BYTES - used);
    view.prepare_names(&live);
    assert!(view.name_bytes() > 0);
    assert_eq!(early.name_bytes(), 0);
    let cache = view.names.0.cell.get().unwrap();
    cache.budget.charge(cache.budget.remaining()).unwrap();
    let req = request("pysx:xm");
    assert!(search(&view, &req, UNIX_EPOCH, &live).is_none());
    assert_eq!(
        view.search(&req, UNIX_EPOCH, &live).unwrap().total,
        view.count() / 16
    );
}
