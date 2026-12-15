use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const BACKOFF: [u64; 4] = [3, 10, 30, 60];

enum Failure {
    Offline,
    Replaced,
    Conflict,
}
impl Folder {
    fn publish(&self, job: &Pending, t: &Ticket) -> Result<(), Failure> {
        if !t.current() || self.id != job.folder {
            return Err(Failure::Replaced);
        }
        match windows::directory_identity(&self.path) {
            Ok(id) if id != self.id => return Err(Failure::Replaced),
            Err(_) => return Err(Failure::Offline),
            _ => (),
        }
        let _pin = self.pin().map_err(|_| Failure::Replaced)?;
        let key = job.key();
        let check = || match self.bytes(&key) {
            Ok(bytes) if bytes == job.payload.as_bytes() => Ok(()),
            Ok(_) => Err(Failure::Conflict),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::PermissionDenied
                ) =>
            {
                Err(Failure::Conflict)
            }
            Err(_) => Err(Failure::Offline),
        };
        if !t.current() {
            return Err(Failure::Offline);
        }
        match self.file(&key).try_exists() {
            Ok(true) => return check(),
            Ok(false) => (),
            Err(_) => return Err(Failure::Offline),
        }
        // A competing writer may have published exactly the same version.
        // Acknowledgement always requires a byte-for-byte read of the target.
        let _ =
            windows::publish_snapshot(&self.file(&key), &self.id, job.payload.as_bytes(), || {
                t.current()
            });
        if !t.current() {
            return Err(Failure::Offline);
        }
        check()
    }
}

pub(super) struct Writer {
    cancel: Generation,
    rx: Receiver<Result<(), Failure>>,
    key: String,
    deadline: Instant,
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl Writer {
    fn start(folder: Folder, job: Pending) -> R<Self> {
        static LIVE: AtomicUsize = AtomicUsize::new(0);
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                LIVE.fetch_sub(1, Ordering::AcqRel);
            }
        }
        LIVE.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < 2).then_some(n + 1)
        })
        .map_err(|_| {
            l(
                "仍有同步请求在退出，请稍后重试。",
                "Previous sync operations are closing. Try again shortly.",
            )
            .to_owned()
        })?;
        let permit = Permit;
        let cancel = Generation::default();
        let deadline = Instant::now() + Duration::from_secs(25);
        let t = cancel.begin().until(deadline);
        let (tx, rx) = mpsc::sync_channel(1);
        let key = job.key();
        thread::Builder::new()
            .name("flowgo-profile-sync".into())
            .spawn(move || {
                let _permit = permit;
                let _ = tx.send(folder.publish(&job, &t));
            })
            .map_err(ioerr)?;
        Ok(Self {
            cancel,
            rx,
            key,
            deadline,
        })
    }
}

impl SyncSession {
    fn tick(&mut self, s: &mut Studio, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        if self.paused {
            return Ok(());
        }
        let id = &self.folder.id;
        let Some(job) = s.data.sync_log.next(id) else {
            return Ok(());
        };
        if let Some(at) = self.retry {
            if at > Instant::now() {
                ui.request_repaint_after(Duration::from_secs(1));
                return Ok(());
            }
            self.retry = None;
        }
        if self.writer.is_none() {
            let record = job.record()?;
            if record.parent.as_ref() != s.data.sync_log.head(id, &job.slot).map(|h| &h.key) {
                return Err(l(
                    "待发版本的基线已变化，已暂停。",
                    "Pending version has a different base. Sync paused.",
                )
                .into());
            }
            self.writer = Some(Writer::start(self.folder.clone(), job.clone())?);
            self.status = l("正在写入并核对版本…", "Publishing and verifying version…").into();
        }
        ui.request_repaint_after(Duration::from_millis(120));
        let worker = self.writer.as_ref().ok_or_else(bad)?;
        if job.key() != worker.key {
            return Err(bad());
        }
        let result = match worker.rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) if Instant::now()>=worker.deadline => return Err(l("同步超时，已暂停。系统写入可能仍在结束，继续前会核对已有版本。","Sync timed out and paused. OS writes may still finish. Resume rechecks any existing version.").into()),
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => Err(Failure::Offline),
        };
        self.writer = None;
        let job = job.clone();
        let key = job.key();
        match result {
            Ok(()) => {
                let head = job.head()?;
                let slot = job.slot;
                // Both the accepted head and queue removal commit together.
                s.save_silent(d, |data| {
                    let log = &mut data.sync_log;
                    log.pending.retain(|v| v.folder != *id || v.key() != key);
                    log.heads
                        .entry(id.clone())
                        .or_default()
                        .insert(slot.clone(), head);
                    if slot.is_empty() {
                        data.sync_bases.remove(id);
                    }
                })?;
                self.listing = None;
                self.inspect = None;
                self.status = format!(
                    "{} · {} · {}",
                    l("已写入并核对", "Published and verified"),
                    label(&slot),
                    short(&key)
                );
            }
            Err(Failure::Replaced) => {
                return Err(l(
                    "目录身份已变化，已暂停。请重新授权原目录。",
                    "Folder identity changed. Reauthorize the original folder.",
                )
                .into());
            }
            Err(Failure::Conflict) => {
                return Err(l(
                    "已有同名文件无法核对。已暂停，未覆盖原文件。",
                    "Existing file could not be verified. Paused without overwriting.",
                )
                .into());
            }
            Err(Failure::Offline) => {
                let n = job.attempts.saturating_add(1);
                s.save_silent(d, |data| {
                    if let Some(p) = data.sync_log.pending.iter_mut().find(|p| p.folder == *id) {
                        p.attempts = n;
                    }
                })?;
                let Some(delay) = BACKOFF.get(n as usize - 1) else {
                    return Err(l(
                        "重试次数已用完。请检查同步盘、权限和剩余空间后手动继续。",
                        "Retry limit reached. Check folder, permissions and space before resuming.",
                    )
                    .into());
                };
                self.retry = Some(Instant::now() + Duration::from_secs(*delay));
                self.status = l(
                    "同步盘不可用或写入失败。版本仍保留在本机。",
                    "Folder unavailable or write failed. Version retained locally.",
                )
                .into();
            }
        }
        Ok(())
    }
}
impl Studio {
    pub(in crate::desktop::studio) fn sync_tick(&mut self, d: &Desktop, ui: &mut Ui<'_>) {
        if let Some(mut session) = self.sync.take() {
            if let Err(e) = session.tick(self, d, ui) {
                session.stop();
                session.status = e;
            }
            self.sync = Some(session);
        }
    }
}
