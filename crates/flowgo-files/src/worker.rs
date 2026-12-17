//! One binary request per process. Never accept filenames, command lines,
//! executable packages, URLs, arbitrary operations or credentials here.
use flowgo_core::{Generation, Ticket};
pub use flowgo_platform::windows::WORKER_FLAG as FLAG;
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};
static ENABLED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
pub fn enable() {
    ENABLED.store(true, Ordering::Release)
}
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Task {
    // Codes are part of the worker wire format; removed tasks keep their numbers unused.
    Office = 4,
    Pdf = 5,
    Image = 6,
    PdfOcr = 8,
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
impl Task {
    fn limit(self) -> usize {
        8 << 20
    }
    pub fn run(self, bytes: &[u8], ticket: &Ticket) -> io::Result<String> {
        String::from_utf8(self.run_raw(bytes, ticket, &[])?).map_err(|_| invalid())
    }
    fn check_pages(self, pages: &[u32]) -> io::Result<()> {
        let valid_count = match self {
            Self::PdfOcr => (1..=8).contains(&pages.len()),
            _ => pages.is_empty(),
        };
        if !valid_count || pages.contains(&0) || pages.windows(2).any(|p| p[0] >= p[1]) {
            return Err(invalid());
        }
        Ok(())
    }
    pub(crate) fn run_raw(
        self,
        bytes: &[u8],
        ticket: &Ticket,
        pages: &[u32],
    ) -> io::Result<Vec<u8>> {
        self.check_pages(pages)?;
        if !ticket.current() || bytes.len() > self.limit() || !ENABLED.load(Ordering::Acquire) {
            return Err(invalid());
        }
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                (v < 3).then_some(v + 1)
            })
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        let _slot = Slot;
        use std::os::windows::process::CommandExt;
        let mut command = Command::new(std::env::current_exe()?);
        command.env_clear();
        for key in [
            "SystemRoot",
            "WINDIR",
            "LOCALAPPDATA",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "SystemDrive",
        ] {
            if let Some(v) = std::env::var_os(key) {
                command.env(key, v);
            }
        }
        let mut child = command
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let _job = match flowgo_platform::windows::limit_worker(&child) {
            Ok(job) => job,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let mut input = child.stdin.take().ok_or_else(invalid)?;
        let output = child.stdout.take().ok_or_else(invalid)?;
        let deadline = Instant::now() + Duration::from_secs(25);
        thread::scope(|scope| {
            let transfer = thread::Builder::new()
                .name("flowgo-worker-pipe".into())
                .spawn_scoped(scope, move || -> io::Result<Vec<u8>> {
                    input.write_all(&[self as u8])?;
                    if !pages.is_empty() {
                        input.write_all(&[pages.len() as u8])?;
                        for n in pages {
                            input.write_all(&n.to_le_bytes())?;
                        }
                    }
                    input.write_all(bytes)?;
                    drop(input);
                    let max = 8 << 20;
                    let mut data = Vec::new();
                    output.take(max + 1).read_to_end(&mut data)?;
                    if data.len() as u64 > max {
                        return Err(invalid());
                    }
                    Ok(data)
                })?;
            loop {
                if !ticket.current() || Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(if ticket.current() {
                        io::ErrorKind::TimedOut
                    } else {
                        io::ErrorKind::Interrupted
                    }
                    .into());
                }
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => {
                        return transfer.join().map_err(|_| invalid())?;
                    }
                    Ok(Some(_)) => return Err(invalid()),
                    Ok(None) => thread::sleep(Duration::from_millis(20)),
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(e);
                    }
                }
            }
        })
    }
}
pub fn serve() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut kind = [0u8; 1];
    stdin.read_exact(&mut kind)?;
    let task = match kind[0] {
        4 => Task::Office,
        5 => Task::Pdf,
        6 => Task::Image,
        8 => Task::PdfOcr,
        _ => return Err(invalid()),
    };
    let mut pages = vec![];
    if matches!(task, Task::PdfOcr) {
        let mut count = [0u8];
        stdin.read_exact(&mut count)?;
        if count[0] > 8 {
            return Err(invalid());
        }
        for _ in 0..count[0] {
            let mut n = [0u8; 4];
            stdin.read_exact(&mut n)?;
            pages.push(u32::from_le_bytes(n));
        }
        task.check_pages(&pages)?;
    }
    let mut data = Vec::new();
    stdin.take(task.limit() as u64 + 1).read_to_end(&mut data)?;
    if data.len() > task.limit() {
        return Err(invalid());
    }
    let out = match task {
        Task::Office => super::documents::office(&data, &Generation::default().begin())?,
        Task::Pdf | Task::PdfOcr => {
            let out = super::pdf::process(task, &data, &pages)?;
            if out.len() > task.limit() {
                return Err(invalid());
            }
            let mut stdout = io::stdout().lock();
            stdout.write_all(&out)?;
            return stdout.flush();
        }
        Task::Image => flowgo_platform::windows::ocr(&data, false, || true)?,
    };
    if out.len() > 8 << 20 {
        return Err(invalid());
    }
    let mut stdout = io::stdout().lock();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()
}
