//! One optional builder per active index. The writer remains available
//! for filesystem notifications and owns the lifetime of the builder.
use super::*;
use crate::query::fast::MIN_ROWS;

#[derive(Default)]
pub(super) struct Builder {
    generation: Generation,
    job: Option<JoinHandle<()>>,
}
impl Builder {
    pub(super) fn cancel(&mut self) {
        self.generation.cancel();
        if let Some(worker) = self.job.take() {
            let _ = worker.join();
        }
    }

    pub(super) fn replace(&mut self, view: &FileView, authority: &Ticket) {
        self.cancel();
        if !authority.current()
            || !view
                .coverage
                .iter()
                .any(|row| row.visible() && row.entries.len() >= MIN_ROWS)
        {
            return;
        }
        let authority = authority.clone();
        let revision = self.generation.begin();
        let view = view.clone();
        // Thread creation failure only disables acceleration for this revision.
        self.job = thread::Builder::new()
            .name("flowgo-file-names".into())
            .spawn(move || {
                view.prepare_while(|| authority.current() && revision.current());
            })
            .ok();
    }
}
impl Drop for Builder {
    fn drop(&mut self) {
        self.cancel();
    }
}
