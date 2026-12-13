//! Serialize history edits and encrypted writes. A new permission generation
//! invalidates both outstanding reads and in-flight updates to the archive.
use super::*;
use flowgo_storage::clipboard::Archive;
use image::{ImageFormat, ImageReader, Limits};
use native::{Formats, Value};
use std::{io::Cursor, sync::mpsc::RecvTimeoutError, time::Duration};

pub(super) enum Job {
    Capture(u32),
    Current(u32, Ticket),
    Favorite(String),
    Remove(String),
    Clear,
}
pub(in crate::desktop) enum Answer {
    History(Arc<History>, Option<&'static str>),
    Suggestion(Ticket, u32, String),
    Failed,
}
fn png(raw: &[u8]) -> Option<Content> {
    let mut reader = ImageReader::with_format(Cursor::new(raw), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let (width, height) = ImageReader::with_format(Cursor::new(raw), ImageFormat::Png)
        .into_dimensions()
        .ok()?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16_777_216 {
        return None;
    }
    let img = reader.decode().ok()?.into_rgba8();
    if img.dimensions() != (width, height) {
        return None;
    }
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for row in img.as_raw().chunks_exact(width as usize * 4).rev() {
        for [r, g, b, _] in row.as_chunks::<4>().0 {
            pixels.extend([*b, *g, *r, 0]);
        }
    }
    Some(Content::Bitmap {
        width,
        height,
        pixels: pixels.into(),
    })
}
fn capture(config: &Clipboard, sequence: u32, ticket: &Ticket) -> Option<Content> {
    if !config.permits(Read::Change, false, false) {
        return None;
    }
    let formats = Formats {
        text: config.text,
        files: config.files,
        images: config.images,
    };
    let value = native::read(
        sequence,
        formats,
        |path| config.accepts_owner(path),
        || ticket.current(),
    )?;
    let data = match value {
        Value::Text(text) => Content::Text(text),
        Value::Files(paths) => Content::Files(paths),
        Value::Bitmap {
            width,
            height,
            pixels,
        } => Content::Bitmap {
            width,
            height,
            pixels: pixels.into(),
        },
        Value::Png(bytes) => png(&bytes)?,
    };
    (ticket.current() && data.valid()).then_some(data)
}
fn suggestion(
    config: &Clipboard,
    revision: u32,
    ticket: &Ticket,
    focus: &Ticket,
) -> Option<String> {
    if !config.permits(Read::Current, false, false) {
        return None;
    }
    let Value::Text(text) = native::read(
        revision,
        Formats {
            text: true,
            ..Default::default()
        },
        |path| config.accepts_owner(path),
        || ticket.current() && focus.current(),
    )?
    else {
        return None;
    };
    (text.len() <= 2048 && flowgo_core::clipboard::safe_text(&text)).then_some(text)
}

struct Session {
    archive: Archive,
    history: Arc<History>,
    ticket: Ticket,
    config: Clipboard,
    port: Port,
}
impl Session {
    fn reply(&self, reply: Answer) {
        if self.ticket.current()
            && self
                .port
                .tx
                .send(Message::Clipboard(self.ticket.clone(), reply))
                .is_ok()
        {
            self.port.wake.wake();
        }
    }
    fn publish(&self, error: Option<&'static str>) {
        self.reply(Answer::History(self.history.clone(), error));
    }
    fn change(&mut self, job: Option<Job>) -> io::Result<()> {
        if let Some(Job::Current(rev, ref focus)) = job {
            if let Some(text) = suggestion(&self.config, rev, &self.ticket, focus)
                && focus.current()
            {
                self.reply(Answer::Suggestion(focus.clone(), rev, text));
            }
            return Ok(());
        }
        if matches!(job, Some(Job::Clear)) {
            self.archive.clear()?;
            self.history = Arc::default();
            self.publish(None);
            return Ok(());
        }
        if !self.config.history {
            return Ok(());
        }
        let now = now();
        if job.is_none() && self.history.rows().iter().all(|r| r.live(now)) {
            return Ok(());
        }
        let mut next = self.history.as_ref().clone();
        if !self.ticket.current() {
            return Ok(());
        }
        next.prune(now);
        match job {
            Some(Job::Capture(sequence)) => {
                let Some(value) = capture(&self.config, sequence, &self.ticket) else {
                    return Ok(());
                };
                if next.record(value, now) {
                    self.archive.save(&next.rows()[0], &self.ticket)?;
                }
            }
            Some(Job::Favorite(id)) => {
                next.favorite(&id);
                if let Some(item) = next.get(&id, now) {
                    self.archive.save(item, &self.ticket)?;
                }
            }
            Some(Job::Remove(id)) => next.remove(&id),
            _ => {}
        }
        for entry in self.history.rows() {
            if !self.ticket.current() {
                return Ok(());
            }
            if !next.rows().iter().any(|r| r.id == entry.id) {
                self.archive.remove(&entry.id)?;
            }
        }
        self.history = Arc::new(next);
        self.publish(None);
        Ok(())
    }
}

pub(super) fn run(root: PathBuf, config: Clipboard, ticket: Ticket, port: Port, rx: Receiver<Job>) {
    if !ticket.current() {
        return;
    }
    if !config.history {
        while let Ok(job) = rx.recv() {
            if !ticket.current() {
                return;
            }
            match job {
                Job::Current(rev, focus) => {
                    if let Some(text) = suggestion(&config, rev, &ticket, &focus)
                        && focus.current()
                    {
                        port.send(Message::Clipboard(
                            ticket.clone(),
                            Answer::Suggestion(focus, rev, text),
                        ));
                    }
                }
                Job::Clear => {
                    let err = Archive::open(&root)
                        .and_then(|a| a.clear())
                        .err()
                        .map(|_| "无法清空剪贴板历史。");
                    port.send(Message::Clipboard(
                        ticket.clone(),
                        Answer::History(Arc::default(), err),
                    ));
                }
                _ => {}
            }
        }
        return;
    }
    let Ok(archive) = Archive::open(&root) else {
        port.send(Message::Clipboard(ticket, Answer::Failed));
        return;
    };
    let mut session = Session {
        archive,
        history: Arc::default(),
        ticket,
        config,
        port,
    };
    if session.config.history {
        match session.archive.load(now(), &session.ticket) {
            Ok((history, failed)) => {
                session.history = Arc::new(history);
                session.publish(failed.then_some("部分剪贴板记录不可读，已跳过。"));
            }
            Err(_) => {
                session.reply(Answer::Failed);
                return;
            }
        }
    }
    while session.ticket.current() {
        let job = match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => None,
        };
        if !session.ticket.current() {
            return;
        }
        if session.change(job).is_err() {
            session.publish(Some("无法保存剪贴板更改，请检查数据目录和可用空间。"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revoked_and_paused_calls_return_before_any_clipboard_access() {
        let config = Clipboard::default();
        let generation = Generation::default();
        let ticket = generation.begin();
        assert!(capture(&config, 1, &ticket).is_none());
        assert!(suggestion(&config, 1, &ticket, &ticket).is_none());
        generation.cancel();
        let active = Clipboard {
            history: true,
            suggestions: true,
            ..Default::default()
        };
        assert!(capture(&active, 1, &ticket).is_none());
        assert!(suggestion(&active, 1, &ticket, &ticket).is_none());
        assert!(png(&[1, 2, 3]).is_none());
    }
}
