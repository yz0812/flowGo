//! Time mutations to verified queries using the same index writer, notification
//! handles and cache as the desktop. No directory is supplied by the caller.
#![forbid(unsafe_code)]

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
        let base = env::current_exe()?
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?
            .join(format!("events-{}", Operation::begin().id()));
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
                && page.total == usize::from(expected.is_some())
                && page.items.len() == page.total
                && page.items.first().map(|h| h.path.as_path()) == expected
                && view.count() == FILES + 2 + page.total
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
                assert_eq!(change.kind, kind);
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

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let history = match args.as_slice() {
        [] => false,
        [mode] if mode == "history" => true,
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    println!("dataset=1 rounds=3 warmup={WARMUP} samples={SAMPLES} unit=us");
    run(history, 3, WARMUP, SAMPLES)
}

#[test]
fn each_mutation_is_visible_and_history_survives_reopening() -> io::Result<()> {
    run(true, 1, 0, 4)
}
