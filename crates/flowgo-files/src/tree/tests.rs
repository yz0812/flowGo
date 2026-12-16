use super::*;
use std::ops::Bound::{Excluded, Included, Unbounded};

type Reference = imbl::OrdMap<PathBuf, Entry>;

fn entry(n: u64, directory: bool) -> Entry {
    Entry {
        number: std::num::NonZeroU64::new(n),
        directory,
        size: n * 3,
        modified: None,
        created: None,
        attributes: n as u32,
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() % items.len() as u64) as usize]
    }
}

// Names chosen to stress byte order: prefixes, spaces, dots, case, CJK.
const NAMES: &[&str] = &[
    "a", "a b", "a.b", "ab", "A", "b", "中", "中文", "z", "Z.txt", "é",
];

fn random_path(rng: &mut Rng) -> PathBuf {
    let depth = 1 + rng.next() % 4;
    let mut p = PathBuf::new();
    for _ in 0..depth {
        p.push(rng.pick(NAMES));
    }
    p
}

fn assert_same(tree: &Snapshot, reference: &Reference) {
    assert_eq!(tree.len(), reference.len());
    let ours: Vec<_> = tree.iter().collect();
    let theirs: Vec<_> = reference.iter().map(|(p, e)| (p.clone(), *e)).collect();
    assert_eq!(ours, theirs);
    // Rebuilt keys must keep the exact spelling (separator) of the old keys.
    for ((a, _), (b, _)) in ours.iter().zip(&theirs) {
        assert_eq!(a.as_os_str(), b.as_os_str());
    }
    let mut visited = Vec::new();
    let _ = tree.visit::<()>(|item| {
        assert_eq!(item.path.file_name(), Some(item.name));
        visited.push((item.ordinal, item.path.to_owned(), *item.entry));
        ControlFlow::Continue(())
    });
    let expected: Vec<_> = theirs
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, (p, e))| (i, p, e))
        .collect();
    assert_eq!(visited, expected);
    let names: Vec<_> = tree.names().map(|(i, n, e)| (i, n.to_owned(), e)).collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(i, p, e)| (*i, p.file_name().unwrap().to_owned(), *e))
        .collect();
    assert_eq!(names, expected);
    for (i, item) in theirs.iter().enumerate() {
        let (p, e) = tree.nth(i).unwrap();
        assert_eq!((&p, &e), (&item.0, &item.1));
        assert_eq!(tree.get(&item.0), Some(item.1));
    }
    assert!(tree.nth(theirs.len()).is_none());
    assert_eq!(
        serde_json::to_string(tree).unwrap(),
        serde_json::to_string(reference).unwrap()
    );
}

#[test]
fn matches_ordered_map_under_random_edits() {
    for seed in 1..40u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut tree = Snapshot::new();
        let mut reference = Reference::new();
        for step in 0..400u64 {
            let path = random_path(&mut rng);
            match rng.next() % 10 {
                0..=4 => {
                    let e = entry(step + 1, rng.next().is_multiple_of(2));
                    assert_eq!(tree.insert(&path, e), reference.insert(path, e));
                }
                5..=6 => assert_eq!(tree.remove(&path), reference.remove(&path)),
                7 => {
                    // The old code removed a subtree with a range scan.
                    let doomed: Vec<_> = reference
                        .range::<_, Path>((Excluded(path.as_path()), Unbounded))
                        .take_while(|(p, _)| p.starts_with(&path))
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in &doomed {
                        reference.remove(p);
                    }
                    assert_eq!(tree.remove_subtree(&path), doomed.len());
                }
                8 => {
                    let ours = tree.update(&path, |a| a.size += 1);
                    match reference.get_mut(&path) {
                        Some(b) => {
                            b.size += 1;
                            assert!(ours);
                        }
                        None => assert!(!ours),
                    }
                }
                _ => {
                    for bound in [
                        Excluded(path.as_path()),
                        Included(path.as_path()),
                        Unbounded,
                    ] {
                        let mut ours = Vec::new();
                        let _ = tree.visit_from::<()>(bound, |item| {
                            ours.push((item.ordinal, item.path.to_owned()));
                            ControlFlow::Continue(())
                        });
                        let tail = reference.range::<_, Path>((bound, Unbounded)).count();
                        let skipped = reference.len() - tail;
                        let theirs: Vec<_> = reference
                            .range::<_, Path>((bound, Unbounded))
                            .enumerate()
                            .map(|(i, (p, _))| (skipped + i, p.clone()))
                            .collect();
                        assert_eq!(ours, theirs, "bound {bound:?}");
                    }
                    let children: Vec<_> = tree
                        .children(&path)
                        .map(|(n, e)| (path.join(n), e))
                        .collect();
                    let expected: Vec<_> = reference
                        .range::<_, Path>((Excluded(path.as_path()), Unbounded))
                        .take_while(|(p, _)| p.starts_with(&path))
                        .filter(|(p, _)| p.parent() == Some(&path))
                        .map(|(p, e)| (p.clone(), *e))
                        .collect();
                    assert_eq!(children, expected);
                }
            }
            if step % 50 == 0 {
                assert_same(&tree, &reference);
            }
        }
        assert_same(&tree, &reference);
        let rebuilt: Snapshot = reference.iter().map(|(p, e)| (p.clone(), *e)).collect();
        assert!(rebuilt == tree);
        assert_same(&rebuilt, &reference);
        // Out of order input revisits directories; their nodes are merged.
        let mut items: Vec<_> = reference.iter().map(|(p, e)| (p.clone(), *e)).collect();
        for i in (1..items.len()).rev() {
            items.swap(i, (rng.next() % (i as u64 + 1)) as usize);
        }
        let shuffled: Snapshot = items.into_iter().collect();
        assert_same(&shuffled, &reference);
        let json = serde_json::to_string(&reference).unwrap();
        let decoded: Snapshot = serde_json::from_str(&json).unwrap();
        assert_same(&decoded, &reference);
    }
}

#[test]
fn diff_reports_changes_and_skips_shared_directories() {
    let mut rng = Rng(7);
    let mut before = Snapshot::new();
    let mut reference = Reference::new();
    for i in 0..300 {
        let p = random_path(&mut rng);
        before.insert(&p, entry(i + 1, false));
        reference.insert(p, entry(i + 1, false));
    }
    let mut after = before.clone();
    let mut changed = reference.clone();
    for i in 0..40 {
        let p = random_path(&mut rng);
        if i % 3 == 0 {
            after.remove(&p);
            changed.remove(&p);
        } else {
            after.insert(&p, entry(1000 + i, true));
            changed.insert(p, entry(1000 + i, true));
        }
    }
    let mut ours = Vec::new();
    let _ = before.diff::<()>(&after, |p, a, b| {
        ours.push((p.to_owned(), a.cloned(), b.cloned()));
        ControlFlow::Continue(())
    });
    let theirs: Vec<_> = reference
        .diff(&changed)
        .map(|d| match d {
            imbl::ordmap::DiffItem::Add(p, e) => (p.clone(), None, Some(*e)),
            imbl::ordmap::DiffItem::Remove(p, e) => (p.clone(), Some(*e), None),
            imbl::ordmap::DiffItem::Update { old, new } => {
                (new.0.clone(), Some(*old.1), Some(*new.1))
            }
        })
        .collect();
    assert_eq!(ours, theirs);
    assert!(
        before
            .diff::<()>(&before.clone(), |_, _, _| ControlFlow::Break(()))
            .is_continue()
    );
    assert!(before != after);
}

#[test]
fn edits_share_untouched_directories_and_keep_pointer_identity() {
    let mut base = Snapshot::new();
    for i in 0..50 {
        base.insert(format!(r"left\{i}"), entry(i + 1, false));
        base.insert(format!(r"right\{i}"), entry(i + 100, false));
    }
    let mut next = base.clone();
    assert!(next.ptr_eq(&base));
    // Misses must not copy anything.
    assert!(next.remove(Path::new(r"left\missing")).is_none());
    assert!(!next.update(Path::new("nope"), |e| e.size = 1));
    assert_eq!(next.remove_subtree(Path::new("nope")), 0);
    assert!(next.ptr_eq(&base));
    next.insert(r"left\new", entry(999, false));
    assert!(!next.ptr_eq(&base));
    let (l, r) = (
        base.root.find(OsStr::new("right")).unwrap(),
        next.root.find(OsStr::new("right")).unwrap(),
    );
    assert!(Arc::ptr_eq(
        base.root.sub(l).unwrap(),
        next.root.sub(r).unwrap()
    ));
    assert_eq!(base.len(), 100);
    assert_eq!(next.len(), 101);
}

#[test]
fn placeholders_follow_ordered_map_semantics() {
    let mut s = Snapshot::new();
    s.insert(r"a\b\c", entry(1, false));
    assert!(!s.contains_key(Path::new("a")));
    assert_eq!(s.child_names(Path::new("")), vec![OsString::from("a")]);
    assert_eq!(s.children(Path::new("")).count(), 0);
    s.insert("a", entry(2, true));
    assert_eq!(s.remove(Path::new("a")), Some(entry(2, true)));
    assert!(s.contains_key(Path::new(r"a\b\c")));
    assert_eq!(s.remove(Path::new(r"a\b\c")), Some(entry(1, false)));
    assert!(s.is_empty());
    assert!(s.child_names(Path::new("")).is_empty());
    // Mixed separators address the same key, rebuilt with the native one.
    s.insert("x/y", entry(3, false));
    assert_eq!(s.get(Path::new(r"x\y")), Some(entry(3, false)));
    assert_eq!(s.keys().next().unwrap().as_os_str(), OsStr::new(r"x\y"));
}

#[test]
fn non_unicode_names_round_trip_in_order() {
    use std::os::windows::ffi::OsStringExt;
    let lone = OsString::from_wide(&[0x61, 0xD800]); // "a" + unpaired surrogate
    let mut tree = Snapshot::new();
    let mut reference = Reference::new();
    for (i, name) in [
        OsString::from("a"),
        lone.clone(),
        OsString::from("b"),
        OsString::from("a\u{10000}"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = PathBuf::from("d").join(&name);
        tree.insert(&p, entry(i as u64 + 1, false));
        reference.insert(p, entry(i as u64 + 1, false));
    }
    let ours: Vec<_> = tree.keys().collect();
    let theirs: Vec<_> = reference.keys().cloned().collect();
    assert_eq!(ours, theirs);
    assert!(tree.get(&PathBuf::from("d").join(&lone)).is_some());
    assert_eq!(
        tree.remove(&PathBuf::from("d").join(&lone)),
        Some(entry(2, false))
    );
    assert_eq!(tree.len(), 3);
    let built: Snapshot = reference.iter().map(|(p, e)| (p.clone(), *e)).collect();
    assert_eq!(built.keys().collect::<Vec<_>>(), theirs);
}

#[test]
fn builder_keeps_the_last_duplicate() {
    let mut b = Builder::new();
    b.insert(Path::new(r"d\f"), entry(1, false));
    b.insert(Path::new("d"), entry(2, true));
    b.insert(Path::new(r"d\f"), entry(3, false));
    let s = b.finish();
    assert_eq!(s.len(), 2);
    assert_eq!(s.get(Path::new(r"d\f")), Some(entry(3, false)));
    assert_eq!(s.get(Path::new("d")), Some(entry(2, true)));
}

#[test]
fn packed_columns_keep_exact_values_and_expand_only_the_edited_directory() {
    let mut huge = entry(1, false);
    huge.size = u64::MAX;
    huge.attributes = u32::MAX;
    huge.number = NonZeroU64::new(u64::MAX);
    huge.modified = Some(UNIX_EPOCH + Duration::new(20, 100));
    huge.created = Some(UNIX_EPOCH + Duration::new(21, 900));
    let mut ordinary = entry(2, false);
    ordinary.attributes = 0x20;
    ordinary.size = (1 << 27) - 1;
    ordinary.number = None;
    let mut directory = entry(3, true);
    directory.attributes = 0x10;
    let reference: Reference = [
        (PathBuf::from("left"), directory),
        (PathBuf::from(r"left\文件"), huge),
        (PathBuf::from(r"left\z"), ordinary),
        (PathBuf::from(r"right\文件"), ordinary),
        (PathBuf::from(r"right\z"), huge),
        (
            PathBuf::from("sparse"),
            Entry {
                size: 1 << 27,
                ..ordinary
            },
        ),
    ]
    .into_iter()
    .collect();
    let bytes = serde_json::to_vec(&reference).unwrap();
    let original: Snapshot = serde_json::from_slice(&bytes).unwrap();
    assert_same(&original, &reference);
    let mut changed = original.clone();
    let mut expected = reference.clone();
    assert!(changed.update(Path::new(r"left\z"), |e| *e = huge));
    expected.insert(PathBuf::from(r"left\z"), huge);
    changed.insert(r"left\a", ordinary);
    expected.insert(PathBuf::from(r"left\a"), ordinary);
    changed.remove(Path::new("left"));
    expected.remove(&PathBuf::from("left"));
    assert_same(&changed, &expected);
    assert_same(&original, &reference);
    let right = Path::new("right");
    assert!(std::ptr::eq(
        original.dir_at(right).unwrap(),
        changed.dir_at(right).unwrap()
    ));
    assert!(matches!(
        changed.dir_at(right).unwrap().columns,
        Columns::Packed(_)
    ));
    assert!(matches!(
        changed.dir_at(Path::new("left")).unwrap().columns,
        Columns::Editable(_)
    ));
}

#[test]
fn cache_reader_keeps_unsorted_and_duplicate_keys_and_validates_tail() {
    let a = serde_json::to_string(&entry(1, false)).unwrap();
    let b = serde_json::to_string(&entry(2, true)).unwrap();
    let input = format!(r#"{{"b/x":{a},"b/y":{a},"a":{a},"b":{b},"b/x":{b}}}"#);
    let cache: Snapshot = serde_json::from_str(&input).unwrap();
    assert_eq!(cache.len(), 4);
    assert_eq!(cache.get(Path::new("b/x")), Some(entry(2, true)));
    assert_eq!(cache.get(Path::new("b/y")), Some(entry(1, false)));
    assert_eq!(cache.get(Path::new("b")), Some(entry(2, true)));
    let bad = format!(r#"{{"z":{a},"a":{b},"../escape":{a}}}"#);
    assert!(serde_json::from_str::<Snapshot>(&bad).is_err());
}

#[test]
fn directory_walk_sorts_each_level_and_rejects_inconsistent_names() {
    let tree = walk_directories(Path::new("root"), 0, |_, id| {
        Ok(match id {
            0 => vec![
                ("z".into(), entry(1, false), None),
                ("a".into(), entry(2, true), Some(1)),
            ],
            1 => vec![
                ("b".into(), entry(3, true), Some(2)),
                ("a".into(), entry(4, false), None),
            ],
            2 => vec![("leaf".into(), entry(5, false), None)],
            _ => unreachable!(),
        })
    })
    .unwrap();
    assert_eq!(
        tree.keys().collect::<Vec<_>>(),
        ["a", r"a\a", r"a\b", r"a\b\leaf", "z"].map(PathBuf::from)
    );
    let duplicate = walk_directories(Path::new("root"), (), |_, ()| {
        Ok(vec![
            ("x".into(), entry(1, false), None),
            ("x".into(), entry(2, false), None),
        ])
    });
    assert_eq!(
        duplicate.unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
}
