//! One binary request per process. Never accept filenames, command lines,
//! executable packages, URLs, arbitrary operations or credentials here.
use flowgo_core::{Generation, Ticket};
use flowgo_platform::windows::TextSandbox;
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
    Upper = 1,
    Lower,
    Trim,
    Office,
    Pdf,
    Image,
    Table,
    PdfOcr,
    PdfPreview,
    Outline,
    Numbered,
    Svg,
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
impl Task {
    fn sandboxed(self) -> bool {
        matches!(
            self,
            Self::Upper | Self::Lower | Self::Trim | Self::Outline | Self::Numbered
        )
    }
    fn limit(self) -> usize {
        if matches!(self, Self::Svg) {
            return 256 << 10;
        }
        if self.sandboxed() { 65536 } else { 8 << 20 }
    }
    pub fn run(self, bytes: &[u8], ticket: &Ticket) -> io::Result<String> {
        String::from_utf8(self.run_raw(bytes, ticket, &[])?).map_err(|_| invalid())
    }
    fn check_pages(self, pages: &[u32]) -> io::Result<()> {
        let valid_count = match self {
            Self::PdfOcr => (1..=8).contains(&pages.len()),
            Self::PdfPreview => pages.len() == 1,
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
        if self.sandboxed() {
            let deadline = Instant::now() + Duration::from_secs(5);
            let check = || {
                if !ticket.current() {
                    Err(io::ErrorKind::Interrupted.into())
                } else if Instant::now() >= deadline {
                    Err(io::ErrorKind::TimedOut.into())
                } else {
                    Ok(())
                }
            };
            // A platform/setup error is distinct from a failed extension.
            // Neither case may retry the operation outside the container.
            let sandbox = TextSandbox::start(&check).map_err(|e| match e.kind() {
                io::ErrorKind::TimedOut | io::ErrorKind::Interrupted => e,
                _ => io::ErrorKind::PermissionDenied.into(),
            })?;
            return sandbox
                .exchange(self as u8, bytes, check)
                .map(String::into_bytes);
        }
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
// Declarative preview extensions select one fixed renderer. They cannot
// supply expressions, markup, filesystem paths or executable code.
fn preview(text: &str, outline: bool) -> String {
    let mut out = String::new();
    let mut fence: Option<(char, usize)> = None;
    for (i, line) in text.lines().enumerate() {
        if i == 4096 {
            out.push_str("…\n");
            break;
        }
        if outline {
            let s = line.trim_start_matches(' ');
            if line.len() - s.len() > 3 {
                continue;
            }
            if let Some((ch, n)) = fence {
                let end = s.trim_start_matches(ch);
                if s.len() - end.len() >= n && end.trim().is_empty() {
                    fence = None;
                }
                continue;
            }
            if let Some(ch @ ('`' | '~')) = s.chars().next() {
                let count = s.len() - s.trim_start_matches(ch).len();
                if count >= 3 {
                    fence = Some((ch, count));
                }
                continue;
            }
            let title = s.trim_start_matches('#');
            if !(1..=6).contains(&(s.len() - title.len())) || !title.starts_with([' ', '\t']) {
                continue;
            }
        }
        out.push_str(&format!("L{}  {line}\n", i + 1));
    }
    out
}

pub fn serve() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut kind = [0u8; 1];
    stdin.read_exact(&mut kind)?;
    let task = match kind[0] {
        1 => Task::Upper,
        2 => Task::Lower,
        3 => Task::Trim,
        4 => Task::Office,
        5 => Task::Pdf,
        6 => Task::Image,
        7 => Task::Table,
        8 => Task::PdfOcr,
        9 => Task::PdfPreview,
        10 => Task::Outline,
        11 => Task::Numbered,
        12 => Task::Svg,
        _ => return Err(invalid()),
    };
    let mut pages = vec![];
    if matches!(task, Task::PdfOcr | Task::PdfPreview) {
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
    if task.sandboxed() {
        TextSandbox::verify_current()?;
        let mut size = [0u8; 4];
        stdin.read_exact(&mut size)?;
        let size = u32::from_le_bytes(size) as usize;
        if size > task.limit() {
            return Err(invalid());
        }
        data.resize(size, 0);
        stdin.read_exact(&mut data)?;
    } else {
        stdin.take(task.limit() as u64 + 1).read_to_end(&mut data)?;
        if data.len() > task.limit() {
            return Err(invalid());
        }
    }
    let text = || std::str::from_utf8(&data).map_err(|_| invalid());
    let out = match task {
        Task::Svg => {
            let pixels = raster(text()?)?;
            return io::stdout().lock().write_all(&pixels);
        }
        Task::Upper => text()?.to_uppercase(),
        Task::Lower => text()?.to_lowercase(),
        Task::Trim => text()?.trim().to_owned(),
        Task::Outline | Task::Numbered => preview(text()?, matches!(task, Task::Outline)),
        Task::Office => super::documents::office(&data, &Generation::default().begin())?,
        Task::Pdf | Task::PdfOcr | Task::PdfPreview => {
            let out = super::pdf::process(task, &data, &pages)?;
            if out.len() > task.limit() {
                return Err(invalid());
            }
            let mut stdout = io::stdout().lock();
            stdout.write_all(&out)?;
            return stdout.flush();
        }
        Task::Table => flowgo_platform::windows::ocr_table(&data)?,
        Task::Image => flowgo_platform::windows::ocr(&data, false, || true)?,
    };
    if out.len() > 8 << 20 {
        return Err(invalid());
    }
    let mut stdout = io::stdout().lock();
    if task.sandboxed() {
        if out.len() > 256 << 10 {
            return Err(invalid());
        }
        stdout.write_all(&(out.len() as u32).to_le_bytes())?;
    }
    stdout.write_all(out.as_bytes())?;
    stdout.flush()
}

pub fn svg_icon(bytes: &[u8], ticket: &Ticket) -> io::Result<Vec<u8>> {
    let pixels = Task::Svg.run_raw(bytes, ticket, &[])?;
    if pixels.len() != 64 * 64 * 4 {
        return Err(invalid());
    }
    Ok(pixels)
}
fn raster(text: &str) -> io::Result<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    if text.contains("<!")
        || text.contains("<script")
        || text.contains("<image")
        || text.contains("<foreignObject")
    {
        return Err(invalid());
    }
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree =
        usvg::Tree::from_str(text, &usvg::Options::default(), &resolvers).map_err(|_| invalid())?;
    let size = tree.size();
    let scale = 64. / size.width().max(size.height());
    let transform = tiny_skia::Transform::from_row(
        scale,
        0.,
        0.,
        scale,
        (64. - scale * size.width()) / 2.,
        (64. - scale * size.height()) / 2.,
    );
    let mut image = tiny_skia::Pixmap::new(64, 64).ok_or_else(invalid)?;
    resvg::render(&tree, transform, &mut image.as_mut());
    let mut bytes = image.take();
    if !bytes.as_chunks::<4>().0.iter().any(|c| c[3] > 0) {
        return Err(invalid());
    }
    for pixel in bytes.as_chunks_mut::<4>().0 {
        let a = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = (u16::from(*channel) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or_default()
                .min(255) as u8;
        }
    }
    Ok(bytes)
}

#[test]
fn svg_never_reads_external_images() {
    let pixels=raster(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><circle cx="16" cy="16" r="12" fill="red"/></svg>"#).unwrap();
    assert_eq!(pixels.len(), 64 * 64 * 4);
    assert_eq!(&pixels[(32 * 64 + 32) * 4..][..4], &[255, 0, 0, 255]);
    assert!(
        raster(r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="test.png"/></svg>"#)
            .is_err()
    );
}
