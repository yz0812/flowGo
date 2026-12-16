//! Reuse a directory name, then move the original subtree out and back.
//! All mutations occur while the desktop writer is stopped.
use super::*;
use ChangeKind::{Added, Moved, Removed};

fn probe(parent: &Path, use_journal: bool) -> io::Result<()> {
    let fixture = Fixture::under(parent)?;
    let mut scope = fixture.scope(true)?;
    scope.use_journal = use_journal;
    let root = &scope.roots[0].identity;
    let original = fixture.files.join("甲");
    let archive = fixture.files.join("乙/归档");
    let outside = fixture.base.join("outside-sentinel");
    let archived = archive.join("event-old.tmp");
    let outside_file = outside.join("event-old.tmp");
    let check = |expected: &[&Path], directories| {
        let watcher = Watch::start(&fixture.private, &scope)?;
        let view = watcher.wait_for_layout(Instant::now(), 0, expected, directories)?;
        audit_restart(&fixture, &view)?;
        let page = view
            .search(
                &watcher.query,
                SystemTime::now(),
                &watcher.generation.begin(),
            )
            .map_err(io::Error::other)?;
        assert_eq!(page.items.len(), expected.len());
        for hit in &page.items {
            view.verify_hit(hit)?;
        }
        assert!(
            view.changes
                .iter()
                .all(|e| e.root == *root && !e.path.to_string_lossy().contains("outside-sentinel"))
        );
        Ok::<_, io::Error>((view, page.items.len()))
    };
    fixture.mutate(0)?;
    let (mut prior, _) = check(&[&fixture.created], 2)?;
    assert!(prior.changes.is_empty());
    let number = prior.coverage[0]
        .entries
        .get(Path::new("甲"))
        .unwrap()
        .number
        .unwrap();
    for stage in ["reuse", "out", "back"] {
        let ((next, verified), events) = match stage {
            "reuse" => {
                fs::rename(&original, &archive)?;
                fs::create_dir(&original)?;
                fs::write(&fixture.renamed, b"replacement")?;
                let (view, hits) = check(&[&archived, &fixture.renamed], 3)?;
                assert_ne!(
                    view.coverage[0]
                        .entries
                        .get(Path::new("甲"))
                        .unwrap()
                        .number,
                    Some(number)
                );
                (
                    (view, hits),
                    vec![
                        (&archive, Moved),
                        (&archived, Moved),
                        (&original, Added),
                        (&fixture.renamed, Added),
                    ],
                )
            }
            "out" => {
                fs::rename(&archive, &outside)?;
                (
                    check(&[&fixture.renamed], 2)?,
                    vec![(&archive, Removed), (&archived, Removed)],
                )
            }
            _ => {
                fs::write(&outside_file, b"changed while outside")?;
                fs::rename(&outside, &archive)?;
                (
                    check(&[&archived, &fixture.renamed], 3)?,
                    vec![(&archive, Added), (&archived, Added)],
                )
            }
        };
        let last = prior.changes.front().map_or(0, |e| e.sequence);
        let fresh: Vec<_> = next
            .changes
            .iter()
            .take_while(|e| e.sequence > last)
            .filter(|e| e.path != Path::new("乙"))
            .collect();
        assert_eq!(fresh.len(), events.len(), "{stage}: {fresh:?}");
        for (path, kind) in events {
            assert_eq!(
                fresh
                    .iter()
                    .filter(|e| fixture.files.join(&e.path) == *path && e.kind == kind)
                    .count(),
                1
            );
        }
        if stage != "out" {
            assert_eq!(
                next.coverage[0]
                    .entries
                    .get(Path::new("乙/归档"))
                    .unwrap()
                    .number,
                Some(number)
            );
        }
        let continued = prior
            .journal_checkpoint(root)
            .zip(next.journal_checkpoint(root))
            .is_some_and(|(a, b)| a.journal_id == b.journal_id && b.next_usn > a.next_usn)
            && !next.gap;
        assert!(continued || next.gap);
        println!(
            "drive={} requested_journal={use_journal} stage={stage} entries={} events={} continuous_journal={continued} gap={} walk_match=true hits_verified={}",
            char::from(scope.roots[0].drive().unwrap()),
            next.count(),
            fresh.len(),
            next.gap,
            verified
        );
        prior = next;
    }
    let (idle, _) = check(&[&archived, &fixture.renamed], 3)?;
    assert_eq!(prior.changes, idle.changes);
    println!("idle_restart=true no_duplicate_history=true walk_match=true");
    fs::remove_file(archived)?;
    fs::remove_dir(archive)
}

pub(super) fn run() -> io::Result<()> {
    let exe = env::current_exe()?;
    let build = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let temporary = env::temp_dir();
    let build_id = flowgo_platform::windows::directory_identity(build)?;
    let temp_id = flowgo_platform::windows::directory_identity(&temporary)?;
    let distinct =
        matches!((build_id.get(4..12), temp_id.get(4..12)), (Some(a), Some(b)) if a != b);
    println!("distinct_volumes={distinct} files_per_root={FILES}");
    for parent in [build, &temporary] {
        probe(parent, false)?;
        probe(parent, true)?;
    }
    Ok(())
}

#[test]
fn moved_subtrees_and_reused_names_are_reconciled_across_restarts() -> io::Result<()> {
    probe(&env::temp_dir(), false)
}
