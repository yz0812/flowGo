//! Resolve journal hints under verified parents. Whole drives can also use
//! NTFS metadata to seed the baseline before replaying concurrent changes.
use super::*;
use crate::engine::cache::ManifestV2;
use flowgo_platform::windows::{
    JournalBatch, JournalWindow, history_number, open_usn_journal, protect_local, read_usn_journal,
    unprotect_local, usn_reason::{USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME},
};
use journal::{JournalDecision, reconcile_checkpoint};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const DOMAIN: &[u8] = b"flowGo/index/snapshot/v2";
#[cfg(test)]
mod tests;

fn digest_manifest(manifest: &ManifestV2) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut writer = BufWriter::with_capacity(64 * 1024, &mut hash);
    serde_json::to_writer(
        &mut writer,
        &(
            &manifest.scope,
            manifest.gap,
            manifest.revision,
            manifest.sequence,
            &manifest.changes,
        ),
    )?;
    for row in &manifest.coverage {
        serde_json::to_writer(
            &mut writer,
            &(
                &row.root,
                row.updated,
                manifest.checkpoints.get(&row.root.identity),
                &row.segment,
                &row.segment_sha256,
            ),
        )?;
    }
    writer.flush()?;
    drop(writer);
    Ok(hash.finalize().into())
}

pub(super) fn seal_manifest(manifest: &ManifestV2, ticket: &Ticket) -> io::Result<Vec<u8>> {
    if !manifest.scope.history && !manifest.scope.use_journal {
        return Ok(Vec::new());
    }
    if !ticket.current() {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    protect_local(&digest_manifest(manifest)?, DOMAIN)
}

pub(super) fn trusted_manifest(manifest: &ManifestV2) -> bool {
    !manifest.proof.is_empty()
        && manifest.proof.len() <= 4096
        && unprotect_local(&manifest.proof, DOMAIN).is_ok_and(|plain| {
            digest_manifest(manifest).is_ok_and(|actual| plain == actual)
        })
}

pub(super) struct Scan<'a> {
    pub root: &'a Root,
    pub scope: &'a IndexSettings,
    pub private: &'a Path,
    pub seg_dir: Option<&'a Path>,
    pub ticket: &'a Ticket,
    pub volume: Option<&'a std::cell::RefCell<volume::Parents>>,
}

pub(super) struct Update {
    pub entries: Snapshot,
    pub checkpoint: Option<JournalCheckpoint>,
    pub base_checkpoint: Option<JournalCheckpoint>,
    pub gap: bool,
}

#[derive(Default)]
struct ChangedChildren {
    names: BTreeSet<String>,
    unnamed: HashSet<u64>,
}

impl Scan<'_> {
    pub(super) fn excluded(&self, p: &Path) -> bool {
        covered(p, self.private) || self.scope.excludes(p)
    }

    pub fn refresh(
        &self,
        previous: &Snapshot,
        saved: Option<JournalCheckpoint>,
        force: bool,
        progress: impl FnMut(Phase, usize),
    ) -> io::Result<Update> {
        let drive = || {
            self.root
                .drive()
                .filter(|_| self.scope.use_journal)
                .map(char::from)
                .ok_or(io::ErrorKind::Unsupported)
        };
        let journal = drive().map_err(io::Error::from).and_then(open_usn_journal).ok();
        self.refresh_from(
            previous,
            saved,
            force,
            progress,
            || match &journal {
                Some(j) => j.query_window(),
                None => journal_window(drive()?),
            },
            |journal_id, cursor| match &journal {
                Some(j) => j.read_batch(journal_id, cursor, 1024),
                None => read_usn_journal(drive()?, journal_id, cursor, 1024),
            },
        )
    }

    fn refresh_from(
        &self,
        previous: &Snapshot,
        saved: Option<JournalCheckpoint>,
        force: bool,
        mut progress: impl FnMut(Phase, usize),
        query: impl Fn() -> io::Result<JournalWindow>,
        mut read: impl FnMut(u64, i64) -> io::Result<JournalBatch>,
    ) -> io::Result<Update> {
        let first = query().ok();
        let mut catch_up = |baseline: &Snapshot,
                            start: JournalCheckpoint,
                            window,
                            report: &mut dyn FnMut(Phase, usize)| {
            let mut batches = 0;
            report(Phase::CatchingUp, batches);
            self.replay(
                baseline,
                start,
                window,
                |cursor| {
                    let batch = read(start.journal_id, cursor)?;
                    batches += 1;
                    report(Phase::CatchingUp, batches);
                    Ok(batch)
                },
                &query,
            )
        };
        let mut gap = saved.is_some();
        if let Some(window) = first
            && let JournalDecision::Continue(cp) = reconcile_checkpoint(saved, Ok(window))
        {
            gap = false;
            if !force {
                if let Ok(update) = catch_up(previous, cp, window, &mut progress) {
                    return Ok(update);
                }
                gap = true;
            }
        }
        if !self.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // Capture the baseline BEFORE enumerating. A cursor sampled after the
        // walk would silently lose writes to already visited directories.
        let mut report = |n| {
            progress(Phase::Building, n);
            self.ticket.current()
        };
        let entries = if let Some(seg_dir) = self.seg_dir {
            fs::create_dir_all(seg_dir)?;
            let seg_path = cache::next_seg_path(seg_dir, self.root);
            if self.root.path.parent().is_none() {
                mft::scan_to_disk(
                    self.root,
                    |p| self.excluded(p),
                    &mut report,
                    seg_path.clone(),
                    cache::DISK_LIMIT,
                    Some(self.ticket),
                )
                .or_else(|e| {
                    if !self.ticket.current() {
                        return Err(e);
                    }
                    walk_to_disk(
                        &self.root.path,
                        self.scope.history,
                        |p| self.excluded(p),
                        report,
                        seg_path,
                        cache::DISK_LIMIT,
                        Some(self.ticket),
                    )
                })?
            } else {
                walk_to_disk(
                    &self.root.path,
                    self.scope.history || first.is_some(),
                    |p| self.excluded(p),
                    report,
                    seg_path,
                    cache::DISK_LIMIT,
                    Some(self.ticket),
                )?
            }
        } else if self.root.path.parent().is_none() {
            mft::scan(self.root, |p| self.excluded(p), &mut report).or_else(|e| {
                if !self.ticket.current() {
                    return Err(e);
                }
                walk(
                    &self.root.path,
                    // Volume replay needs only directory IDs. Avoid opening every
                    // individual file on the unprivileged fallback path.
                    self.scope.history,
                    |p| self.excluded(p),
                    report,
                )
            })?
        } else {
            walk(
                &self.root.path,
                self.scope.history || first.is_some(),
                |p| self.excluded(p),
                report,
            )?
        };
        if let Some(before) = first {
            let start = JournalCheckpoint {
                journal_id: before.id,
                next_usn: before.end,
            };
            for attempt in 0..2 {
                let Ok(after) = query() else {
                    break;
                };
                if !after.contains(before.id, before.end) {
                    break;
                }
                match catch_up(&entries, start, after, &mut progress) {
                    Ok(mut update) => {
                        update.gap = gap;
                        update.base_checkpoint = Some(start);
                        return Ok(update);
                    }
                    Err(e)
                        if attempt == 0
                            && self.ticket.current()
                            && matches!(
                                e.kind(),
                                io::ErrorKind::InvalidData | io::ErrorKind::TimedOut
                            ) =>
                    {
                        continue;
                    }
                    Err(_) => break,
                }
            }
        }
        if !self.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(Update {
            entries,
            checkpoint: None,
            base_checkpoint: None,
            // A window was available before enumeration, but we could not
            // establish continuity through the walk, even on a forced scan.
            gap: gap || first.is_some(),
        })
    }

    fn replay(
        &self,
        previous: &Snapshot,
        start: JournalCheckpoint,
        window: JournalWindow,
        mut read: impl FnMut(i64) -> io::Result<JournalBatch>,
        recheck: impl FnOnce() -> io::Result<JournalWindow>,
    ) -> io::Result<Update> {
        if !window.contains(start.journal_id, start.next_usn) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(parents) = self.volume {
            return parents
                .borrow_mut()
                .replay(self, previous, start, window, read, recheck);
        }
        let mut cursor = start.next_usn;
        let mut changes = JournalBatch {
            next_usn: cursor,
            records: Vec::new(),
        };
        let mut touched = HashSet::new();
        let mut pending_renames = HashSet::new();
        let mut dirs = HashMap::new();
        let root_ref = history_number(&self.root.path)
            .ok_or(io::ErrorKind::InvalidData)?
            .get();
        dirs.insert(root_ref, PathBuf::new());
        for (path, entry) in previous {
            if !self.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let id = entry.number.ok_or(io::ErrorKind::InvalidData)?.get();
            if entry.directory && dirs.insert(id, path).is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        // Limit the total amount of volume-wide work even on very busy drives.
        // Query permission is not proof of read permission. Probe the tail even
        // when the journal appears idle, before trusting a restored snapshot.
        for n in 0..256 {
            if n > 0 && cursor >= window.end {
                break;
            }
            if !self.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let batch = read(cursor)?;
            if !self.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if batch.next_usn == cursor && batch.records.is_empty() && cursor == window.end {
                break;
            }
            if batch.next_usn <= cursor {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut last = None;
            for rec in batch.records {
                if rec.usn < cursor
                    || rec.usn >= batch.next_usn
                    || rec.file_ref == root_ref
                    || last.replace(rec.usn).is_some_and(|n| n >= rec.usn)
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                // A write via another hard link can be reported under an unrelated
                // parent. Retain only the number for such events, never the name.
                touched.insert(rec.file_ref);
                // A move may span pages or end outside this root. Match by
                // number before dropping out-of-scope names. An unpaired old
                // name cannot tell us where to enumerate the destination.
                if rec.reason & USN_REASON_RENAME_NEW_NAME != 0 {
                    pending_renames.remove(&rec.file_ref);
                }
                if dirs.contains_key(&rec.parent_ref) {
                    if rec.reason & USN_REASON_RENAME_OLD_NAME != 0
                        && !pending_renames.insert(rec.file_ref)
                    {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    changes.records.push(rec);
                }
            }
            cursor = batch.next_usn;
        }
        if cursor < window.end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if !pending_renames.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        changes.next_usn = cursor;
        let entries = self.reconcile(previous, start, root_ref, &dirs, changes, &touched)?;
        let end = recheck()?;
        if !self.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if !end.contains(start.journal_id, start.next_usn)
            || !end.contains(start.journal_id, cursor)
            || !current(self.root)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Update {
            entries,
            checkpoint: Some(JournalCheckpoint {
                next_usn: cursor,
                ..start
            }),
            base_checkpoint: None,
            gap: false,
        })
    }

    fn reconcile(
        &self,
        previous: &Snapshot,
        start: JournalCheckpoint,
        root_ref: u64,
        dirs: &HashMap<u64, PathBuf>,
        batch: JournalBatch,
        touched: &HashSet<u64>,
    ) -> io::Result<Snapshot> {
        let mut state = JournalState {
            checkpoint: start,
            root_ref,
            entries: HashMap::new(),
        };
        let mut changed = BTreeMap::<&Path, ChangedChildren>::new();
        for rec in &batch.records {
            let parent = dirs
                .get(&rec.parent_ref)
                .ok_or(io::ErrorKind::InvalidData)?;
            // Both halves of a rename matter, including moves across the scope.
            // Hard-link changes have no unique parent. Prefer a full comparison.
            if rec.file_ref == 0
                || rec.file_name.contains(['/', '\\', ':', '\0'])
                || rec.file_name.ends_with([' ', '.'])
                || rec.reason & 0x00010000 != 0
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let children = changed.entry(parent).or_default();
            if rec.file_name.is_empty() {
                children.unnamed.insert(rec.file_ref);
            } else {
                children.names.insert(rec.file_name.clone());
            }
            if rec.parent_ref != root_ref {
                state
                    .entries
                    .entry(rec.parent_ref)
                    .or_insert_with(|| JournalEntry {
                        file_ref: rec.parent_ref,
                        parent_ref: root_ref,
                        name: parent.to_string_lossy().into_owned(),
                        directory: true,
                    });
            }
        }
        if !touched.is_empty() {
            for (path, entry) in previous {
                if !self.ticket.current() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                if !entry.number.is_some_and(|n| touched.contains(&n.get())) {
                    continue;
                }
                let parent = path.parent().ok_or(io::ErrorKind::InvalidData)?;
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(io::ErrorKind::InvalidData)?;
                let children = changed.get_mut(parent).ok_or(io::ErrorKind::InvalidData)?;
                if entry
                    .number
                    .is_some_and(|id| children.unnamed.contains(&id.get()))
                {
                    // Retire the previous path even when the file was deleted or moved.
                    children.names.insert(name.to_owned());
                } else if !children.names.contains(name) {
                    // At least one indexed path with this identity would otherwise
                    // retain stale metadata or an entire moved subtree.
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
        }
        let outcome = apply_journal_batch(&mut state, &batch);
        if outcome.invalidated || state.checkpoint.next_usn != batch.next_usn {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut next = previous.clone();
        // Process ancestors first. A renamed or removed subtree supersedes
        // records referring to its old children.
        for (parent, ChangedChildren { names, unnamed }) in changed {
            if !parent.as_os_str().is_empty() && !next.get(parent).is_some_and(|e| e.directory) {
                continue;
            }
            let base = self.root.path.join(parent);
            directory_identity(&base)?;
            if self.excluded(&base) || !self.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let selected = |path: &Path| {
                // New names come only from directory enumeration. Unaffected
                // siblings retain their subtrees and need no extra handle.
                path.file_name().is_some_and(|name| {
                    name.to_str().is_some_and(|s| names.contains(s))
                        || (!unnamed.is_empty() && !previous.contains_key(&parent.join(name)))
                })
            };
            let additions = crate::walk_matching(
                &base,
                true,
                |p| self.excluded(p),
                &mut |_| self.ticket.current(),
                selected,
                |_, _| true,
                false,
                None,
            )?;
            for name in &names {
                let path = parent.join(name);
                if next.remove(&path).is_some_and(|e| e.directory) {
                    next.remove_subtree(&path);
                }
            }
            next.extend(additions.iter().map(|(p, e)| (parent.join(p), e)));
            if let Some(mut entry) = next.get(parent) {
                let meta = fs::symlink_metadata(&base)?;
                if history_number(&base) != entry.number {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                entry.modified = meta.modified().ok();
                entry.created = meta.created().ok();
                entry.attributes = std::os::windows::fs::MetadataExt::file_attributes(&meta);
                next.insert(parent, entry);
            }
        }
        Ok(next)
    }
}
