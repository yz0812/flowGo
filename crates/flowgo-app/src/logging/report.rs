//! A report is an immutable snapshot. The log writer captures bounded input
//! between writes, then parsing runs off the writer and desktop threads.
use super::*;
use flowgo_core::{
    Ticket,
    diagnostics::report::{Entry, Filter, Report},
};
use flowgo_platform::windows::{ScopedFile, directory_identity, fixed_path};
use std::io::{BufWriter, Read};

pub type Answer = mpsc::Receiver<io::Result<Report>>;
pub(super) struct Request {
    filter: Filter,
    startup: Option<Entry>,
    ticket: Ticket,
    reply: SyncSender<io::Result<Report>>,
}

impl Log {
    /// Hold a single typed failure for this process only, without writing to disk.
    pub fn settings_load_failure(&self, os_error: Option<i32>) -> String {
        let event = Event::failure(Module::Settings, Stage::Start, Code::LoadFailed, os_error);
        *self.startup.lock().unwrap() = Some(Entry::new(event, now()));
        event.operation.id()
    }
    pub fn report(&self, filter: Filter, ticket: Ticket) -> io::Result<Answer> {
        if !filter.valid() || !ticket.current() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (reply, rx) = mpsc::sync_channel(1);
        let request = Request {
            startup: self.startup.lock().unwrap().clone(),
            filter,
            ticket,
            reply,
        };
        self.tx
            .try_send(Message::Read(request))
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        Ok(rx)
    }
}

impl Request {
    pub(super) fn start(self, disk: &Disk) {
        if !self.ticket.current() {
            return;
        }
        let mut draft = Report::empty(self.filter, now());
        if let Some(row) = self.startup.filter(|row| draft.includes(row)) {
            match serde_json::to_vec(&row) {
                Ok(bytes) => {
                    draft.bytes = bytes.len() + 1;
                    draft.entries.push(row);
                }
                Err(e) => {
                    let _ = self.reply.try_send(Err(e.into()));
                    return;
                }
            }
        }
        let buffers = match snapshot(disk, &draft, &self.ticket) {
            Ok(raw) => raw,
            Err(error) => {
                let _ = self.reply.try_send(Err(error));
                return;
            }
        };
        if !self.ticket.current() {
            return;
        }
        let reply = self.reply.clone();
        let result = thread::Builder::new()
            .name("flowgo-log-filter".into())
            .spawn(move || {
                let answer = decode(draft, buffers, &self.ticket);
                if self.ticket.current() {
                    let _ = self.reply.try_send(answer);
                }
            });
        if let Err(e) = result {
            let _ = reply.try_send(Err(e));
        }
    }
}

type Buffers = Vec<(u64, Vec<u8>)>;
fn snapshot(disk: &Disk, draft: &Report, ticket: &Ticket) -> io::Result<Buffers> {
    let identity = directory_identity(&disk.dir)?;
    let mut buffers = Vec::new();
    let mut remaining = TOTAL_CAP;
    for (day, _, path, n) in disk.files()?.into_iter().rev() {
        if day < draft.start / DAILY || day > draft.end / DAILY || n == 0 {
            continue;
        }
        if !ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if n > FILE_CAP || n > remaining || buffers.len() >= 128 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let file = ScopedFile::open(&disk.dir, &identity, &path)?;
        if file.metadata()?.len() != n {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut data = Vec::with_capacity(n as usize);
        file.take(n).read_to_end(&mut data)?;
        if data.len() != n as usize {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        remaining -= n;
        buffers.push((day, data));
    }
    Ok(buffers)
}

fn decode(mut draft: Report, buffers: Buffers, ticket: &Ticket) -> io::Result<Report> {
    let mut encoded = Vec::with_capacity(400);
    for (day, bytes) in buffers {
        for line in bytes.rsplit(|b| *b == b'\n') {
            if !ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if line.is_empty() {
                continue;
            }
            let entry = match (line.len() <= 4096)
                .then(|| serde_json::from_slice::<Entry>(line).ok())
                .flatten()
            {
                Some(row) if row.valid() && row.utc_s / DAILY == day => row,
                _ => {
                    draft.skipped += 1;
                    continue;
                }
            };
            if !draft.includes(&entry) {
                continue;
            }
            encoded.clear();
            serde_json::to_writer(&mut encoded, &entry)?;
            draft.bytes += encoded.len() + 1;
            if draft.bytes as u64 > TOTAL_CAP {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            draft.entries.push(entry);
        }
    }
    draft
        .entries
        .sort_by_key(|entry| std::cmp::Reverse(entry.utc_s));
    Ok(draft)
}

fn write_report(writer: &mut impl Write, report: &Report) -> io::Result<()> {
    if report.entries.is_empty()
        || !report.filter.valid()
        || report.start != report.end.saturating_sub(report.filter.period.seconds())
        || report.bytes as u64 > TOTAL_CAP
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut encoded = Vec::with_capacity(400);
    let mut written = 0;
    for row in &report.entries {
        if !row.valid() || !report.includes(row) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        encoded.clear();
        serde_json::to_writer(&mut encoded, row)?;
        encoded.push(b'\n');
        written += encoded.len();
        if written > report.bytes {
            return Err(io::ErrorKind::InvalidData.into());
        }
        writer.write_all(&encoded)?;
    }
    if written != report.bytes {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writer.flush()
}

/// Called only for the snapshot shown by the preview after the user chooses
/// a destination. Never append to existing files or create a log in our archive.
pub fn save(path: &Path, logs: &Path, report: &Report) -> io::Result<()> {
    if !fixed_path(path)
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let identity = directory_identity(parent)?;
    if identity == directory_identity(logs)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = File::create_new(path)?;
    let mut out = BufWriter::new(file);
    let result = write_report(&mut out, report).and_then(|_| out.get_ref().sync_all());
    drop(out);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

#[cfg(test)]
mod tests;
