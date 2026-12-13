use super::*;
use flowgo_files::Preview;
use flowgo_ui::preview::{Pane, Subject};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const BUDGET: Duration = Duration::from_millis(1800);

struct Task {
    ticket: Ticket,
    deadline: Instant,
    view: FileView,
    scope: Option<Request>,
    subject: Subject,
}

pub(in crate::desktop) struct Reply {
    quick: bool,
    revision: u64,
    subject: Subject,
    value: Result<Preview, io::ErrorKind>,
}

/// Each window can have one running and one replaceable pending read. Wakeups
/// coalesce, so dragging over rows cannot queue full snapshots or thumbnails.
#[derive(Default)]
pub(super) struct Reader {
    generation: Generation,
    pending: Arc<Mutex<Option<Task>>>,
    wake: Option<SyncSender<()>>,
    deadline: Option<Instant>,
}

impl Reader {
    pub(super) fn cancel(&mut self) {
        self.generation.cancel();
        self.deadline = None;
        self.pending.lock().unwrap().take();
    }

    fn enqueue(&mut self, quick: bool, port: &Port, task: Task) -> io::Result<()> {
        if self.wake.is_none() {
            let (tx, rx) = mpsc::sync_channel(1);
            let pending = self.pending.clone();
            let port = port.clone();
            thread::Builder::new()
                .name("flowgo-preview".into())
                .spawn(move || {
                    while rx.recv().is_ok() {
                        let task = pending.lock().unwrap().take();
                        let Some(Task {
                            ticket,
                            deadline,
                            view,
                            scope,
                            subject,
                        }) = task
                        else {
                            continue;
                        };
                        if !ticket.current() {
                            continue;
                        }
                        let timed = ticket.clone().until(deadline);
                        let check = || {
                            if let Some(request) = &scope {
                                view.verify_folder(request)
                                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                            }
                            io::Result::Ok(())
                        };
                        let result = check()
                            .and_then(|_| match &subject {
                                Subject::File(hit) => view.read_preview(hit, &timed),
                                Subject::Root(root) => view.preview_root(root, &timed),
                            })
                            .and_then(|value| check().map(|_| value));
                        if !ticket.current() {
                            continue;
                        }
                        let value = if timed.current() {
                            result.map_err(|e| e.kind())
                        } else {
                            Err(io::ErrorKind::TimedOut)
                        };
                        let reply = Reply {
                            quick,
                            revision: view.revision,
                            subject,
                            value,
                        };
                        if port
                            .tx
                            .send(Message::File(ticket, Answer::Preview(Box::new(reply))))
                            .is_err()
                        {
                            break;
                        }
                        port.wake.wake();
                    }
                })?;
            self.wake = Some(tx);
        }
        *self.pending.lock().unwrap() = Some(task);
        match self.wake.as_ref().unwrap().try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.wake = None;
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
    }
}

impl Desktop {
    fn preview_subject(&self, quick: bool) -> Option<Subject> {
        let prefs = &self.prefs.files;
        if !prefs.enabled || self.index_paused {
            return None;
        }
        let ops = &self.file_ops;
        let hit = if quick {
            if !self.active || !self.launcher.preview.open {
                return None;
            }
            let item = self.launcher.results.items.get(self.launcher.selected)?;
            if !matches!(
                item.destination,
                Destination::Folder(_) | Destination::Document(_)
            ) {
                return None;
            }
            let path = item.destination.path()?;
            if let Some(Directory::Open(root)) = &self.launcher.results.directory
                && root.launcher_target() == *item
                && prefs.roots.contains(root)
            {
                return Some(Subject::Root(root.clone()));
            }
            ops.quick.as_ref()?.items.iter().find(|h| h.path == path)?
        } else {
            if !ops.shown || !ops.browser.preview.open {
                return None;
            }
            ops.browser.hit(ops.browser.selected?)?
        };
        if prefs.excludes(&hit.path)
            || !prefs
                .roots
                .iter()
                .any(|r| r.identity == hit.root && hit.path.starts_with(&r.path))
        {
            return None;
        }
        Some(Subject::File(hit.clone()))
    }

    fn preview_parts(&mut self, quick: bool) -> (&mut Reader, &mut Pane) {
        if quick {
            (&mut self.file_ops.quick_reader, &mut self.launcher.preview)
        } else {
            (
                &mut self.file_ops.reader,
                &mut self.file_ops.browser.preview,
            )
        }
    }

    pub(in crate::desktop) fn sync_preview(&mut self, ui: &mut Ui<'_>, quick: bool) {
        let subject = self.preview_subject(quick);
        let (reader, pane) = self.preview_parts(quick);
        if subject.as_ref() == pane.source() {
            if subject.is_none() && reader.deadline.is_some() {
                reader.cancel();
            }
            if let Some(deadline) = reader.deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    reader.cancel();
                    if let Some(subject) = &subject {
                        pane.accept(subject, Err(io::ErrorKind::TimedOut));
                    }
                    ui.request_repaint();
                } else {
                    ui.request_repaint_after(remaining);
                }
            }
            return;
        }
        reader.cancel();
        pane.clear();
        let Some(subject) = subject else {
            return;
        };
        let deadline = Instant::now() + BUDGET;
        pane.begin(subject.clone());
        reader.deadline = Some(deadline);
        let ticket = reader.generation.begin();
        let task = Task {
            ticket,
            deadline,
            view: self.files.clone(),
            scope: if quick {
                self.launcher.location.as_ref().map(|loc| loc.request(""))
            } else {
                let req = &self.file_ops.browser.request;
                req.folder.is_some().then(|| req.clone())
            },
            subject: subject.clone(),
        };
        let reader = if quick {
            &mut self.file_ops.quick_reader
        } else {
            &mut self.file_ops.reader
        };
        if self
            .port
            .as_ref()
            .is_none_or(|port| reader.enqueue(quick, port, task).is_err())
        {
            reader.cancel();
            self.preview_parts(quick)
                .1
                .accept(&subject, Err(io::ErrorKind::BrokenPipe));
        }
        ui.request_repaint();
    }

    pub(super) fn finish_preview(&mut self, reply: Reply) {
        if reply.revision != self.files.revision
            || self.preview_subject(reply.quick).as_ref() != Some(&reply.subject)
        {
            return;
        }
        let (reader, pane) = self.preview_parts(reply.quick);
        let Some(deadline) = reader.deadline.take() else {
            return;
        };
        let value = if Instant::now() < deadline {
            reply.value
        } else {
            Err(io::ErrorKind::TimedOut)
        };
        pane.accept(&reply.subject, value);
    }

    pub(in crate::desktop) fn reset_previews(&mut self) {
        for quick in [true, false] {
            let (reader, pane) = self.preview_parts(quick);
            reader.cancel();
            pane.clear();
        }
    }
}
