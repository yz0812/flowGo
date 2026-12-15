//! Bounded local diagnostics. Only the writer owns the files.
pub mod report;
use flowgo_core::{diagnostics::*, now};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const DAILY: u64 = 86400;
const FILE_CAP: u64 = 5 * 1024 * 1024;
const TOTAL_CAP: u64 = 4 * FILE_CAP;
const RETENTION: u64 = 7;
const DETAIL: Duration = Duration::from_secs(900);
#[derive(Default)]
struct State {
    failed: AtomicBool,
    lost: AtomicU64,
    epoch: AtomicU64,
    closing: AtomicBool,
}
enum Message {
    Write(Event, u64, u64),
    Read(report::Request),
    Clear,
    Finish,
}

#[derive(Default)]
struct Policy {
    errors: bool,
    private: bool,
    until: Option<(Instant, Level)>,
}
impl Policy {
    fn accepts(&self, level: Level, at: Instant) -> bool {
        !self.private
            && (self.errors && level == Level::Error
                || self
                    .until
                    .is_some_and(|(deadline, filter)| at < deadline && level <= filter))
    }
}

pub struct Log {
    // Startup cannot trust the privacy policy in an unreadable document.
    startup: Mutex<Option<flowgo_core::diagnostics::report::Entry>>,
    state: Arc<State>,
    policy: Arc<Mutex<Policy>>,
    tx: SyncSender<Message>,
    done: mpsc::Receiver<()>,
    // Reserved error queue is drained before normal messages.
    urgent: SyncSender<Message>,
}

#[derive(Clone)]
pub struct Writer {
    state: Arc<State>,
    policy: Arc<Mutex<Policy>>,
    tx: SyncSender<Message>,
    urgent: SyncSender<Message>,
}
impl Diagnostics for Writer {
    fn record(&self, e: Event) {
        let Ok(p) = self.policy.try_lock() else {
            self.state.lost.fetch_add(1, Relaxed);
            return;
        };
        if self.state.closing.load(Relaxed) || !p.accepts(e.level, Instant::now()) {
            return;
        }
        let msg = Message::Write(e, now(), self.state.epoch.load(Relaxed));
        let sender = if e.level == Level::Error {
            &self.urgent
        } else {
            &self.tx
        };
        if sender.try_send(msg).is_err() {
            self.state.lost.fetch_add(1, Relaxed);
        }
    }
}
impl Log {
    pub fn open(dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::sync_channel(128);
        let (urgent, high) = mpsc::sync_channel(32);
        let (finish, done) = mpsc::channel();
        let state = Arc::new(State::default());
        let status = state.clone();
        let worker = thread::Builder::new()
            .name("flowgo-log".into())
            .spawn(move || {
                let mut disk = Disk {
                    dir,
                    file_cap: FILE_CAP,
                    total_cap: TOTAL_CAP,
                };
                if disk.maintain(now(), 0, false).is_err() {
                    status.failed.store(true, Relaxed);
                }
                loop {
                    let msg = match high.try_recv() {
                        Ok(m) => m,
                        Err(_) => match rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(m) => m,
                            Err(mpsc::RecvTimeoutError::Timeout)
                                if status.closing.load(Relaxed) =>
                            {
                                Message::Finish
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        },
                    };
                    let result = match msg {
                        Message::Write(e, at, epoch) if epoch == status.epoch.load(Relaxed) => {
                            disk.append(e, at)
                        }
                        Message::Write(..) => continue,
                        Message::Read(request) => {
                            // A pending error may have arrived while this worker
                            // was waiting for a normal-priority request.
                            for message in high.try_iter().take(32) {
                                if let Message::Write(e, at, epoch) = message
                                    && epoch == status.epoch.load(Relaxed)
                                {
                                    status.failed.store(disk.append(e, at).is_err(), Relaxed);
                                }
                            }
                            request.start(&disk);
                            continue;
                        }
                        Message::Clear => disk.maintain(now(), 0, true).map(|_| ()),
                        Message::Finish => {
                            while let Ok(Message::Write(e, at, epoch)) = high.try_recv() {
                                if epoch == status.epoch.load(Relaxed) {
                                    let _ = disk.append(e, at);
                                }
                            }
                            break;
                        }
                    };
                    status.failed.store(result.is_err(), Relaxed);
                }
                let _ = finish.send(());
            });
        if worker.is_err() {
            state.failed.store(true, Relaxed);
        }
        Self {
            startup: Mutex::default(),
            state,
            policy: Arc::new(Mutex::new(Policy {
                errors: true,
                ..Default::default()
            })),
            tx,
            urgent,
            done,
        }
    }
    pub fn writer(&self) -> Writer {
        Writer {
            policy: self.policy.clone(),
            state: self.state.clone(),
            tx: self.tx.clone(),
            urgent: self.urgent.clone(),
        }
    }
    pub fn configure(&self, errors: bool, private: bool) {
        let mut p = self.policy.lock().unwrap();
        if private || (p.errors && !errors) {
            p.until = None;
            self.state.epoch.fetch_add(1, Relaxed);
        }
        p.errors = errors;
        p.private = private;
    }
    pub fn detail(&self, level: Option<Level>) {
        let mut p = self.policy.lock().unwrap();
        if !p.private {
            p.until = level.map(|l| (Instant::now() + DETAIL, l));
        }
    }
    pub fn remaining(&self) -> Duration {
        self.policy
            .lock()
            .unwrap()
            .until
            .map(|(t, _)| t.saturating_duration_since(Instant::now()))
            .unwrap_or_default()
    }
    pub fn detail_level(&self) -> Option<Level> {
        self.policy
            .lock()
            .unwrap()
            .until
            .filter(|(end, _)| *end > Instant::now())
            .map(|(_, level)| level)
    }
    pub fn status(&self) -> (bool, u64) {
        (
            self.state.failed.load(Relaxed),
            self.state.lost.load(Relaxed),
        )
    }
    pub fn clear(&self) -> bool {
        self.state.epoch.fetch_add(1, Relaxed);
        if self.tx.try_send(Message::Clear).is_err() {
            return false;
        }
        self.startup.lock().unwrap().take();
        true
    }
}
impl Drop for Log {
    fn drop(&mut self) {
        self.state.closing.store(true, Relaxed);
        let _ = self.tx.try_send(Message::Finish);
        let _ = self.done.recv_timeout(Duration::from_millis(300));
    }
}

struct Disk {
    dir: PathBuf,
    file_cap: u64,
    total_cap: u64,
}
impl Disk {
    fn files(&self) -> io::Result<Vec<(u64, u32, PathBuf, u64)>> {
        fs::create_dir_all(&self.dir)?;
        if fs::symlink_metadata(&self.dir)?.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut files = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let name = item.file_name();
            let Some((day, part)) = name.to_str().and_then(|n| {
                n.strip_prefix("flowgo-")?
                    .strip_suffix(".jsonl")?
                    .split_once('-')
            }) else {
                continue;
            };
            let (Ok(day), Ok(part)) = (day.parse::<u64>(), part.parse::<u32>()) else {
                continue;
            };
            if name != std::ffi::OsStr::new(&format!("flowgo-{day}-{part}.jsonl")) {
                continue;
            }
            let m = item.metadata()?;
            if m.is_file() && m.file_attributes() & 0x400 == 0 {
                files.push((day, part, item.path(), m.len()));
            }
        }
        files.sort();
        Ok(files)
    }
    fn maintain(&self, at: u64, reserve: u64, clear: bool) -> io::Result<(PathBuf, bool)> {
        let day = at / DAILY;
        let files = self.files()?;
        let mut total: u64 = files.iter().map(|f| f.3).sum();
        let mut part = 0;
        let mut exists = false;
        for (d, i, path, size) in files {
            if clear
                || day.saturating_sub(d) >= RETENTION
                || total.saturating_add(reserve) > self.total_cap
            {
                fs::remove_file(&path)?;
                total -= size;
            } else if d == day {
                exists = size.saturating_add(reserve) <= self.file_cap;
                part = if exists {
                    i
                } else {
                    i.checked_add(1).ok_or(io::ErrorKind::InvalidData)?
                };
            }
        }
        Ok((self.dir.join(format!("flowgo-{day}-{part}.jsonl")), exists))
    }
    fn append(&mut self, e: Event, at: u64) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&flowgo_core::diagnostics::report::Entry::new(e, at))?;
        bytes.push(b'\n');
        let len = bytes.len() as u64;
        if len > self.file_cap.min(self.total_cap) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let (path, exists) = self.maintain(at, len, false)?;
        let mut f = if exists {
            open_existing(&path)?
        } else {
            File::create_new(&path)?
        };
        f.write_all(&bytes)
    }
}
fn open_existing(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    let f = File::options()
        .append(true)
        .custom_flags(0x00200000)
        .open(path)?;
    if f.metadata()?.file_attributes() & 0x400 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event() -> Event {
        Event::failure(
            Module::Desktop,
            Stage::Register,
            Code::HotkeyConflict,
            Some(1409),
        )
    }
    fn temp() -> PathBuf {
        std::env::temp_dir().join(Operation::begin().id())
    }
    #[test]
    fn quota_timeouts_and_clear_leave_unrelated_files() -> io::Result<()> {
        let mut disk = Disk {
            dir: temp(),
            file_cap: 320,
            total_cap: 640,
        };
        let t = DAILY * 12;
        disk.append(event(), t)?;
        let other = disk.dir.join("unrelated.jsonl");
        fs::write(&other, b"keep")?;
        for _ in 0..6 {
            disk.append(event(), t)?;
        }
        let files = disk.files()?;
        assert!(files.len() > 1 && files.iter().map(|f| f.3).sum::<u64>() <= 640);
        disk.append(event(), t + 7 * DAILY)?;
        assert_eq!(disk.files()?.len(), 1);
        disk.maintain(t, 0, true)?;
        assert_eq!(fs::read(&other)?, b"keep");
        fs::remove_file(other)?;
        fs::remove_dir(disk.dir)
    }
    #[test]
    fn detail_expires_and_privacy_cancels_it() {
        let at = Instant::now();
        let p = Policy {
            errors: false,
            private: false,
            until: Some((at + DETAIL, Level::Debug)),
        };
        assert!(p.accepts(Level::Debug, at));
        assert!(!p.accepts(Level::Error, at + DETAIL));
        let path = temp();
        let log = Log::open(path.clone());
        log.detail(Some(Level::Debug));
        log.configure(true, true);
        assert!(log.remaining().is_zero());
        log.writer().record(event());
        drop(log);
        fs::remove_dir(path).unwrap();
    }
    #[test]
    fn failed_disk_and_saturated_queue_do_not_block() -> io::Result<()> {
        let path = temp();
        fs::write(&path, b"not a directory")?;
        let log = Log::open(path.clone());
        let writer = log.writer();
        for _ in 0..500 {
            writer.record(event());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !log.status().0 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert!(log.status().0);
        drop(log);
        assert_eq!(fs::read(&path)?, b"not a directory");
        fs::remove_file(path)
    }
    #[test]
    fn free_form_os_errors_cannot_reach_json() -> io::Result<()> {
        let dir = temp();
        let log = Log::open(dir.clone());
        let e = event();
        log.writer().record(e);
        drop(log);
        let path = dir.join(format!("flowgo-{}-0.jsonl", now() / DAILY));
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(value["operation"], e.operation.id());
        assert_eq!(value["event"], "HotkeyConflict");
        assert_eq!(value.as_object().unwrap().len(), 10);
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }

    #[test]
    fn concurrent_logging_is_bounded_and_flushes_cleanly_on_drop() -> io::Result<()> {
        let dir = temp();
        let log = Log::open(dir.clone());
        log.configure(true, false);
        log.detail(Some(Level::Debug));

        let mut handles = Vec::new();
        for t in 0..4 {
            let writer = log.writer();
            handles.push(thread::spawn(move || {
                for i in 0..20 {
                    let level = match (t + i) % 4 {
                        0 => Level::Error,
                        1 => Level::Warn,
                        2 => Level::Info,
                        _ => Level::Debug,
                    };
                    writer.record(Event {
                        operation: Operation::begin(),
                        module: Module::Index,
                        level,
                        stage: Stage::Scan,
                        elapsed_ms: (i as u64) + 1,
                        code: (level == Level::Error).then_some(Code::IndexFallback),
                        os_error: (level == Level::Error).then_some(5),
                    });
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert!(!log.status().0);

        let start = Instant::now();
        drop(log);
        assert!(start.elapsed() < Duration::from_secs(1));

        let path = dir.join(format!("flowgo-{}-0.jsonl", now() / DAILY));
        let raw = fs::read_to_string(&path)?;
        assert!(!raw.contains(&dir.to_string_lossy().to_string()));
        let mut error_count = 0usize;
        for line in raw.lines() {
            let value: serde_json::Value = serde_json::from_str(line)?;
            assert_eq!(value.as_object().unwrap().len(), 10);
            if value["level"] == "Error" {
                assert_eq!(value["event"], "IndexFallback");
                error_count += 1;
            }
        }
        assert!(error_count > 0);
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }
}
