//! 由桌面实例持有的单写者文件快照；不依赖外部搜索服务。
#![forbid(unsafe_code)]
mod browse;
pub(crate) mod disk;
mod documents;
mod pdf;
pub use pdf::{Document, PdfInfo, PdfPage, PdfSource};
mod engine;
mod preview;
pub mod worker;
pub use preview::{Child, DirectoryPreview, Preview, Thumbnail};
pub mod query;
mod read;
pub mod text;
pub mod tree;
pub use engine::{
    Change, ChangeKind, Controller, Coverage, FileView, JournalCheckpoint, JournalEntry,
    JournalEvent, JournalState, Phase, ReplayOutcome, apply_journal_batch, authorize,
    cache_bytes, clear_offline_cache, convert_v1_cache_for_probe, fixed_drive_index, has_cache,
    open_v2_for_probe, read_cached_view_for_test,
};

use flowgo_platform::windows::ChangeSignal;
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<std::num::NonZeroU64>,
    pub directory: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub attributes: u32,
}

/// Readers retain their generation while journal updates copy only changed tree nodes.
pub use tree::Snapshot;

/// Ordinary access fallback. Never publish a half-walk as a new generation.
/// Directory reparse points (including junctions) must not expand the scope.
pub fn scan(root: &Path) -> io::Result<Snapshot> {
    walk(root, false, |_| false, |_| true)
}

fn walk(
    root: &Path,
    history: bool,
    excluded: impl Fn(&Path) -> bool,
    mut progress: impl FnMut(usize) -> bool,
) -> io::Result<Snapshot> {
    walk_matching(
        root,
        history,
        excluded,
        &mut progress,
        |_| true,
        |_, _| true,
        false,
        None,
    )
}

pub(crate) fn walk_to_disk(
    root: &Path,
    history: bool,
    excluded: impl Fn(&Path) -> bool,
    mut progress: impl FnMut(usize) -> bool,
    final_path: PathBuf,
    size_limit: u64,
    ticket: Option<&flowgo_core::Ticket>,
) -> io::Result<Snapshot> {
    walk_matching(
        root,
        history,
        excluded,
        &mut progress,
        |_| true,
        |_, _| true,
        false,
        Some((final_path, size_limit, ticket)),
    )
}

// Select changed children by enumeration under a verified parent. Never open
// a path constructed directly from a volume journal record.
#[allow(clippy::too_many_arguments)]
fn walk_matching(
    root: &Path,
    history: bool,
    excluded: impl Fn(&Path) -> bool,
    progress: &mut impl FnMut(usize) -> bool,
    include_child: impl Fn(&Path) -> bool,
    descend: impl Fn(&Path, &Entry) -> bool,
    volume_delta: bool,
    disk_target: Option<(PathBuf, u64, Option<&flowgo_core::Ticket>)>,
) -> io::Result<Snapshot> {
    const REPARSE: u32 = 0x400;
    let volume = volume_delta || (root.is_absolute() && root.parent().is_none());
    let mut count = 0;
    let read_dir_children = |parent: &Path, ()| {
        let mut entries = Vec::new();
        if !progress(count) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let children = fs::symlink_metadata(parent).and_then(|meta| {
            if meta.file_attributes() & REPARSE != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            fs::read_dir(parent)
        });
        let children = match children {
            Ok(children) => children,
            Err(e) if volume && parent != root && skippable(&e) => return Ok(entries),
            Err(e) => return Err(e),
        };
        for child in children {
            if !progress(count) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let child = match child {
                Ok(child) => child,
                Err(e) if volume && skippable(&e) => continue,
                Err(e) => return Err(e),
            };
            if parent.parent().is_none() && system_folder(&child.file_name()) {
                continue;
            }
            let path = child.path();
            if (parent == root && !include_child(&path)) || excluded(&path) {
                continue;
            }
            // Windows enumeration can return an older last-write time for a
            // directory than opening that directory by name. Use the same
            // source as verify_hit so a fresh snapshot can be selected.
            let meta = child.metadata().and_then(|meta| {
                if meta.is_dir() && meta.file_attributes() & REPARSE == 0 {
                    fs::symlink_metadata(&path)
                } else {
                    Ok(meta)
                }
            });
            let meta = match meta {
                Ok(meta) => meta,
                Err(e) if volume && skippable(&e) => continue,
                Err(e) => return Err(e),
            };
            if meta.file_attributes() & REPARSE != 0 {
                continue;
            }
            let relative = path.strip_prefix(root).map_err(io::Error::other)?;
            let entry = Entry {
                number: if history || (volume && meta.is_dir()) {
                    flowgo_platform::windows::history_number(&path)
                } else {
                    None
                },
                directory: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
                modified: meta.modified().ok(),
                created: meta.created().ok(),
                attributes: meta.file_attributes(),
            };
            let recurse = entry.directory && descend(relative, &entry);
            entries.push((child.file_name(), entry, recurse.then_some(())));
            count += 1;
        }
        Ok(entries)
    };
    match disk_target {
        Some((final_path, size_limit, ticket)) => tree::walk_directories_to_disk(
            root,
            (),
            final_path,
            size_limit,
            ticket,
            read_dir_children,
        ),
        None => tree::walk_directories(root, (), read_dir_children),
    }
}

fn system_folder(name: &std::ffi::OsStr) -> bool {
    name.eq_ignore_ascii_case("$Recycle.Bin")
        || name.eq_ignore_ascii_case("System Volume Information")
}

// Protected directories and transient items are expected during a volume walk.
// Keep cancellation, device errors and failures at the root fatal.
fn skippable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) || matches!(error.raw_os_error(), Some(32 | 33 | 123 | 206 | 303 | 1920))
}

pub struct DirectoryIndex {
    root: PathBuf,
    signal: ChangeSignal,
    snapshot: Snapshot,
    dirty: bool,
}

impl DirectoryIndex {
    /// On restart a notification stream has a gap, so always reconcile.
    pub fn open(root: &Path) -> io::Result<Self> {
        let signal = ChangeSignal::watch(root)?;
        let snapshot = scan(root)?;
        Ok(Self {
            root: root.to_owned(),
            signal,
            snapshot,
            dirty: false,
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn refresh(&mut self, timeout: Duration) -> io::Result<bool> {
        if !self.dirty && !self.signal.changed(timeout)? {
            return Ok(false);
        }
        self.dirty = true;
        let next = scan(&self.root)?;
        self.dirty = false;
        if next == self.snapshot {
            return Ok(false);
        }
        self.snapshot = next;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_platform::windows::JournalWindow;
    #[test]
    fn volume_skips_system_folders_and_transient_errors_only() {
        assert!(system_folder("$RECYCLE.bin".as_ref()));
        assert!(system_folder("System Volume Information".as_ref()));
        assert!(!system_folder("Users".as_ref()));
        assert!(skippable(&io::ErrorKind::PermissionDenied.into()));
        assert!(skippable(&io::ErrorKind::NotFound.into()));
        assert!(skippable(&io::Error::from_raw_os_error(303)));
        assert!(skippable(&io::Error::from_raw_os_error(1920)));
        assert!(!skippable(&io::ErrorKind::Interrupted.into()));
        assert!(!skippable(&io::ErrorKind::Other.into()));
    }

    #[test]
    fn reject_unrelated_wrapped_or_future_cursor() {
        let log = JournalWindow {
            id: 4,
            first: 50,
            end: 60,
        };
        assert!(log.contains(4, 50) && log.contains(4, 60));
        assert!(!log.contains(3, 55) && !log.contains(4, 49) && !log.contains(4, 61));
    }

    #[test]
    fn directory_rename_and_offline_move_reconcile_without_journal() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("flowgo-t03-{}", std::process::id()));
        fs::create_dir(&root)?;
        let src = root.join("项目甲/src");
        let dst = root.join("项目甲/新目录");
        fs::create_dir_all(&src)?;
        fs::write(src.join("main.rs"), "fn main() {}")?;
        let mut index = DirectoryIndex::open(&root)?;
        fs::rename(&src, &dst)?;
        assert!(index.refresh(Duration::from_secs(3))?);
        assert_eq!(index.snapshot().len(), 3);
        assert!(
            index
                .snapshot()
                .contains_key(Path::new("项目甲/新目录/main.rs"))
        );
        assert!(!index.refresh(Duration::ZERO)?);
        drop(index);
        fs::rename(dst.join("main.rs"), root.join("main.rs"))?;
        let mut index = DirectoryIndex::open(&root)?;
        assert!(index.snapshot().contains_key(Path::new("main.rs")));
        fs::remove_file(root.join("main.rs"))?;
        assert!(index.refresh(Duration::from_secs(3))?);
        assert_eq!(index.snapshot().len(), 2);
        drop(index);
        fs::remove_dir(dst)?;
        fs::remove_dir(root.join("项目甲"))?;
        fs::remove_dir(root)
    }
}
