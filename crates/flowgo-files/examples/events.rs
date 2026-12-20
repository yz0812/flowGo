//! Time mutations to verified queries using the same index writer, notification
//! handles and cache as the desktop. No directory is supplied by the caller.
#![forbid(unsafe_code)]

#[path = "events/multi.rs"]
mod multi;
#[path = "events/tree.rs"]
mod tree;

use flowgo_core::{Generation, diagnostics::Operation, index::IndexSettings};
use flowgo_files::{ChangeKind, Controller, FileView, Phase, authorize, query::Request};
use flowgo_platform::windows::process_memory;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant, SystemTime},
};

const FILES: usize = 1000;
const WARMUP: usize = 20;
const SAMPLES: usize = 200;
const STEPS: [&str; 4] = ["create", "rename", "move", "delete"];
const LIMIT: Duration = Duration::from_secs(10);

struct Fixture {
    base: PathBuf,
    files: PathBuf,
    private: PathBuf,
    created: PathBuf,
    renamed: PathBuf,
    moved: PathBuf,
}

impl Fixture {
    fn new() -> io::Result<Self> {
        Self::under(
            env::current_exe()?
                .parent()
                .ok_or(io::ErrorKind::InvalidInput)?,
        )
    }

    fn under(parent: &Path) -> io::Result<Self> {
        flowgo_platform::windows::directory_identity(parent)?;
        let base = parent.join(format!("events-{}", Operation::begin().id()));
        fs::create_dir(&base)?;
        let files = base.join("files");
        let private = base.join("private");
        let fixture = Self {
            created: files.join("甲/event-old.tmp"),
            renamed: files.join("甲/event-new.tmp"),
            moved: files.join("乙/event-new.tmp"),
            base,
            files,
            private,
        };
        for p in [
            &fixture.private,
            &fixture.files,
            &fixture.files.join("甲"),
            &fixture.files.join("乙"),
        ] {
            fs::create_dir(p)?;
        }
        for i in 0..FILES {
            fs::write(fixture.files.join(format!("样本{i:04}.txt")), b"fixture")?;
        }
        Ok(fixture)
    }

    fn mutate(&self, step: usize) -> io::Result<(Option<&Path>, ChangeKind)> {
        Ok(match step {
            0 => {
                fs::write(&self.created, b"probe")?;
                (Some(&self.created), ChangeKind::Added)
            }
            1 => {
                fs::rename(&self.created, &self.renamed)?;
                (Some(&self.renamed), ChangeKind::Renamed)
            }
            2 => {
                fs::rename(&self.renamed, &self.moved)?;
                (Some(&self.moved), ChangeKind::Moved)
            }
            3 => {
                fs::remove_file(&self.moved)?;
                (None, ChangeKind::Removed)
            }
            _ => unreachable!(),
        })
    }

    fn scope(&self, history: bool) -> io::Result<IndexSettings> {
        let mut scope = IndexSettings {
            enabled: true,
            history,
            ..Default::default()
        };
        scope
            .roots
            .push(authorize(&self.files, "events", &scope, &self.private)?);
        Ok(scope)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for path in [&self.created, &self.renamed, &self.moved] {
            let _ = fs::remove_file(path);
        }
        for i in 0..FILES {
            let _ = fs::remove_file(self.files.join(format!("样本{i:04}.txt")));
        }
        let _ = fs::remove_file(self.private.join("file-index-v1.cache"));
        let _ = fs::remove_dir_all(self.private.join("file-index-v2"));
        for dir in [
            &self.files.join("甲"),
            &self.files.join("乙"),
            &self.files,
            &self.private,
            &self.base,
        ] {
            let _ = fs::remove_dir(dir);
        }
    }
}

struct Watch {
    engine: Controller,
    notifications: Receiver<()>,
    query: Request,
    generation: Generation,
}

impl Watch {
    fn start(private: &Path, scope: &IndexSettings) -> io::Result<Self> {
        let (tx, notifications) = mpsc::sync_channel(1);
        let engine = Controller::start(private.into(), move || {
            let _ = tx.try_send(());
        })?;
        engine.configure(scope.clone(), false)?;
        Ok(Self {
            engine,
            notifications,
            query: Request::shortcut("f @events event-*.tmp").unwrap(),
            generation: Generation::default(),
        })
    }

    fn wait(&self, start: Instant, after: u64, expected: Option<&Path>) -> io::Result<FileView> {
        self.wait_for_paths(start, after, expected.as_slice())
    }

    fn wait_for_paths(
        &self,
        start: Instant,
        after: u64,
        expected: &[&Path],
    ) -> io::Result<FileView> {
        self.wait_for_layout(start, after, expected, 2)
    }

    fn wait_for_layout(
        &self,
        start: Instant,
        after: u64,
        expected: &[&Path],
        directories: usize,
    ) -> io::Result<FileView> {
        loop {
            let elapsed = start.elapsed();
            if elapsed >= LIMIT {
                break;
            }
            self.notifications
                .recv_timeout(LIMIT - elapsed)
                .map_err(|_| io::ErrorKind::TimedOut)?;
            let Some(view) = self.engine.take() else {
                continue;
            };
            if view.revision <= after || view.coverage[0].phase != Phase::Ready {
                continue;
            }
            if !view.coverage[0].watching || view.cache_failed {
                return Err(io::Error::other("notification or cache unavailable"));
            }
            let page = view
                .search(&self.query, SystemTime::now(), &self.generation.begin())
                .map_err(io::Error::other)?;
            if !page.partial
                && page.revision == view.revision
                && page.total == expected.len()
                && page.items.len() == page.total
                && expected
                    .iter()
                    .all(|path| page.items.iter().any(|h| h.path == *path))
                && view.count() == FILES + directories + page.total
            {
                return Ok(view);
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

fn report(round: usize, step: usize, mut values: Vec<u128>) {
    values.sort_unstable();
    let pct = |n: usize| values[(values.len() * n).div_ceil(100) - 1];
    let late = values.iter().filter(|v| **v > 1_000_000).count();
    println!(
        "round={round} operation={} n={} p50_us={} p95_us={} p99_us={} peak_us={} above_1s={late}",
        STEPS[step],
        values.len(),
        pct(50),
        pct(95),
        pct(99),
        pct(100)
    );
}

fn run(history: bool, rounds: usize, warmup: usize, samples: usize) -> io::Result<()> {
    let fixture = Fixture::new()?;
    let scope = fixture.scope(history)?;
    let before = process_memory()?;
    let start = Instant::now();
    let watcher = Watch::start(&fixture.private, &scope)?;
    let initial = watcher.wait(start, 0, None)?;
    let first = start.elapsed();
    let mut revision = initial.revision;
    let cache = fixture.private.join("file-index-v1.cache");
    let after = process_memory()?;
    println!(
        "mode=B backend=directory_notifications history={history} files={FILES} entries={} first_us={} cache_B={} working_commit_B_before={before:?} after={after:?}",
        initial.count(),
        first.as_micros(),
        fs::metadata(&cache)?.len()
    );
    drop(initial);
    let mut sequence = 0;
    for round in 1..=rounds {
        let mut times = [const { Vec::new() }; 4];
        for i in 0..warmup + samples {
            let step = i % 4;
            let start = Instant::now();
            let (expected, kind) = fixture.mutate(step)?;
            let view = watcher.wait(start, revision, expected)?;
            let us = start.elapsed().as_micros();
            revision = view.revision;
            assert!(!view.gap);
            if history {
                // NTFS may also report changed metadata on either parent.
                let mut files = view
                    .changes
                    .iter()
                    .take_while(|c| c.sequence > sequence)
                    .filter(|c| !matches!(c.path.to_str(), Some("甲" | "乙")));
                let change = files.next().expect("file event must be recorded");
                assert_eq!(
                    change.kind,
                    kind,
                    "round={round} sample={i} revision={revision} file events={:?}",
                    view.changes
                        .iter()
                        .filter(|c| c.path.extension().is_some_and(|ext| ext == "tmp"))
                        .take(3)
                        .map(|c| (&c.kind, &c.path, c.object))
                        .collect::<Vec<_>>()
                );
                assert_eq!(
                    fixture.files.join(&change.path),
                    expected.unwrap_or(&fixture.moved)
                );
                assert!(files.next().is_none());
                sequence = view.changes[0].sequence;
            } else {
                assert!(view.changes.is_empty());
            }
            if i >= warmup {
                times[step].push(us);
            }
        }
        for (step, values) in times.into_iter().enumerate() {
            report(round, step, values);
        }
    }
    let trigger = Instant::now();
    watcher
        .engine
        .rebuild_volume(&scope, scope.roots[0].drive().unwrap())?;
    let rebuilt = watcher.wait(trigger, revision, None)?;
    let rebuild = trigger.elapsed();
    assert_eq!(rebuilt.changes.len() as u64, sequence);
    drop(rebuilt);
    drop(watcher);
    let reopen = Instant::now();
    let watcher = Watch::start(&fixture.private, &scope)?;
    let reopened = watcher.wait(reopen, 0, None)?;
    let restart = reopen.elapsed();
    assert!(reopened.gap);
    assert_eq!(reopened.changes.len() as u64, sequence);
    println!(
        "rebuild_us={} restart_us={} gap={} history_rows={} cache_B={} working_commit_B_after_restart={:?}",
        rebuild.as_micros(),
        restart.as_micros(),
        reopened.gap,
        sequence,
        fs::metadata(&cache)?.len(),
        process_memory()?
    );
    drop(reopened);
    drop(watcher);
    let base = fixture.base.clone();
    drop(fixture);
    match fs::metadata(base) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(io::Error::other("fixture cleanup incomplete")),
    }
}

// NTFS can give a renamed file the birth time of a recently deleted name.
// Keep this separate from the strict rename benchmark. Reopen from disk to
// ensure the watcher never sees creation/deletion of the unrelated target.
fn reused_name_probe() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let scope = fixture.scope(true)?;
    let old = fixture.created.strip_prefix(&fixture.files).unwrap();
    let new = fixture.renamed.strip_prefix(&fixture.files).unwrap();
    fixture.mutate(0)?;
    let start = Instant::now();
    let watcher = Watch::start(&fixture.private, &scope)?;
    let before = watcher.wait(start, 0, Some(&fixture.created))?;
    drop(watcher);
    let original = &before.coverage[0].entries.get(old).unwrap();
    assert!(original.number.is_some() && original.created.is_some());
    std::thread::sleep(Duration::from_millis(50));
    fs::File::create_new(&fixture.renamed)?;
    let removed_time = fs::metadata(&fixture.renamed)?.created()?;
    fs::remove_file(&fixture.renamed)?;
    fixture.mutate(1)?;
    let start = Instant::now();
    let watcher = Watch::start(&fixture.private, &scope)?;
    let after = watcher.wait(start, before.revision, Some(&fixture.renamed))?;
    let updated = &after.coverage[0].entries.get(new).unwrap();
    assert_eq!(updated.number, original.number);
    assert!(updated.created.is_some() && after.gap);
    let events: Vec<_> = after
        .changes
        .iter()
        .filter(|c| c.path == old || c.path == new)
        .map(|c| (&c.kind, c.path.as_path(), c.object))
        .collect();
    let from = original.number.zip(original.created);
    let to = updated.number.zip(updated.created);
    if from == to {
        assert_eq!(events, [(&ChangeKind::Renamed, new, to)]);
    } else {
        assert_eq!(
            events,
            [
                (&ChangeKind::Added, new, to),
                (&ChangeKind::Removed, old, from)
            ]
        );
    }
    println!(
        "stable_id=true birth_time_changed={} inherited_deleted_time={} events={:?}",
        from != to,
        updated.created == Some(removed_time),
        events.iter().map(|e| e.0).collect::<Vec<_>>()
    );
    Ok(())
}

fn audit_restart(fixture: &Fixture, view: &FileView) -> io::Result<()> {
    assert!(!view.cache_failed);
    let row = &view.coverage[0];
    assert!(row.visible() && row.watching);
    // scan() uses ordinary enumeration without identity metadata. Compare
    // identity separately so that the full walk also checks all other fields.
    let mut walked = flowgo_files::scan(&fixture.files)?;
    for path in walked.keys().collect::<Vec<_>>() {
        let number = flowgo_platform::windows::history_number(&fixture.files.join(&path));
        walked.update(&path, |entry| entry.number = number);
    }
    assert_eq!(row.entries.len(), walked.len());
    for (path, entry) in walked {
        assert_eq!(row.entries.get(&path), Some(entry), "mismatch at {path:?}");
    }
    Ok(())
}

// Restart after each mutation. An ordinary-permission fallback is an explicit
// outcome, never evidence that the volume log was successfully replayed.
fn restart_probe(use_journal: bool) -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut scope = fixture.scope(true)?;
    scope.use_journal = use_journal;
    let root = &scope.roots[0].identity;
    let before = process_memory()?;
    let start = Instant::now();
    let watcher = Watch::start(&fixture.private, &scope)?;
    let first = watcher.wait(start, 0, None)?;
    let initial = start.elapsed();
    let after = process_memory()?;
    let mut prior = first.journal_checkpoint(root);
    assert!(first.changes.is_empty());
    audit_restart(&fixture, &first)?;
    println!(
        "baseline requested_journal={use_journal} checkpoint={} entries={} initial_us={} working_set_B/private_commit_B before={before:?} after={after:?} walk_match=true",
        prior.is_some(),
        first.count(),
        initial.as_micros(),
    );
    drop(first);
    drop(watcher);
    let mut sequence = 0;
    for (step, operation) in STEPS.iter().enumerate() {
        let (expected, kind) = fixture.mutate(step)?;
        let start = Instant::now();
        let watcher = Watch::start(&fixture.private, &scope)?;
        let view = watcher.wait(start, 0, expected)?;
        let elapsed = start.elapsed();
        let memory = process_memory()?;
        let next = view.journal_checkpoint(root);
        let continued = prior
            .zip(next)
            .is_some_and(|(a, b)| a.journal_id == b.journal_id && b.next_usn > a.next_usn)
            && !view.gap;
        if !use_journal {
            assert!(next.is_none());
        }
        if !continued {
            assert!(view.gap, "discontinuous journal without a history gap");
        }
        audit_restart(&fixture, &view)?;
        let mut fresh = view.changes.iter().filter(|v| {
            v.sequence > sequence && v.path.extension().is_some_and(|ext| ext == "tmp")
        });
        let change = fresh.next().expect("missing file event");
        assert_eq!(change.kind, kind);
        assert_eq!(
            fixture.files.join(&change.path),
            expected.unwrap_or(&fixture.moved)
        );
        assert!(fresh.next().is_none(), "duplicate or ambiguous file event");
        sequence = view.changes[0].sequence;
        println!(
            "operation={operation} restart_us={} continuous_journal={continued} gap={} entries={} sequence={sequence} memory={memory:?} walk_match=true",
            elapsed.as_micros(),
            view.gap,
            view.count()
        );
        prior = next;
    }
    let start = Instant::now();
    let watcher = Watch::start(&fixture.private, &scope)?;
    let idle = watcher.wait(start, 0, None)?;
    let elapsed = start.elapsed();
    audit_restart(&fixture, &idle)?;
    assert_eq!(idle.changes[0].sequence, sequence);
    println!(
        "idle_restart_us={} no_duplicate_history=true walk_match=true",
        elapsed.as_micros()
    );
    Ok(())
}

fn reused_source_probe(use_journal: bool) -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut scope = fixture.scope(true)?;
    scope.use_journal = use_journal;
    fixture.mutate(0)?;
    let watcher = Watch::start(&fixture.private, &scope)?;
    let before = watcher.wait(Instant::now(), 0, Some(&fixture.created))?;
    drop(watcher);

    // Both files are still alive, so this does not depend on how quickly the
    // filesystem reuses a deleted file's number or creation time.
    fixture.mutate(1)?;
    fs::File::create_new(&fixture.created)?;
    let both = [fixture.created.as_path(), fixture.renamed.as_path()];
    let watcher = Watch::start(&fixture.private, &scope)?;
    let after = watcher.wait_for_paths(Instant::now(), before.revision, &both)?;
    audit_restart(&fixture, &after)?;
    let from = fixture.created.strip_prefix(&fixture.files).unwrap();
    let to = fixture.renamed.strip_prefix(&fixture.files).unwrap();
    let original = &before.coverage[0].entries.get(from).unwrap();
    let replacement = &after.coverage[0].entries.get(from).unwrap();
    let moved = &after.coverage[0].entries.get(to).unwrap();
    assert_eq!(original.number, moved.number);
    assert_ne!(original.number, replacement.number);
    let history: Vec<_> = after
        .changes
        .iter()
        .filter(|e| e.path == from || e.path == to)
        .collect();
    assert_eq!(history.len(), 2);
    for (path, kind, entry) in [
        (to, ChangeKind::Renamed, moved),
        (from, ChangeKind::Added, replacement),
    ] {
        let event = history.iter().find(|e| e.path == path).unwrap();
        assert_eq!(event.kind, kind);
        assert_eq!(event.object, entry.number.zip(entry.created));
    }
    drop(watcher);
    let watcher = Watch::start(&fixture.private, &scope)?;
    let idle = watcher.wait_for_paths(Instant::now(), after.revision, &both)?;
    assert_eq!(idle.changes, after.changes);
    println!(
        "reused_source=true requested_journal={use_journal} renamed=1 added=1 walk_match=true no_duplicate_history=true"
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let history = match args.as_slice() {
        [] => false,
        [mode] if mode == "history" => true,
        [mode] if mode == "journal" => return restart_probe(true),
        [mode] if mode == "restart" => return restart_probe(false),
        [mode] if mode == "multi" => return multi::run(),
        [mode] if mode == "tree" => return tree::run(),
        [mode] if mode == "reuse" => {
            reused_name_probe()?;
            reused_source_probe(false)?;
            return reused_source_probe(true);
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    println!("dataset=1 rounds=3 warmup={WARMUP} samples={SAMPLES} unit=us");
    run(history, 3, WARMUP, SAMPLES)
}

#[test]
fn reused_source_distinguishes_new_identity_from_the_renamed_file() -> io::Result<()> {
    reused_source_probe(false)?;
    reused_source_probe(true)
}

#[test]
fn reused_destination_is_not_paired_when_the_birth_time_changes() -> io::Result<()> {
    reused_name_probe()
}

#[test]
fn journal_restart_preserves_rename_and_move_history() -> io::Result<()> {
    restart_probe(true)
}

#[test]
fn each_mutation_is_visible_and_history_survives_reopening() -> io::Result<()> {
    run(true, 1, 0, 4)
}
