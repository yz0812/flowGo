//! Only use the Shell's dedicated recycling operation. There is no delete path.
use super::{PinnedDirectory, directory_identity, fixed_path, shell, shortcut};
use std::{
    fs::File,
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows::{
    Win32::UI::Shell::{
        BHID_Transfer, FOLDERID_RecycleBinFolder, IShellItem, ITransferSource, KF_FLAG_DEFAULT,
        SHCreateItemFromParsingName, SHGetKnownFolderItem, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    },
    core::PCWSTR,
};
use windows_sys::Win32::Storage::FileSystem::*;

/// The path is inseparable from the reviewed object and its parent.
#[derive(Clone, PartialEq, Eq)]
pub struct RecycleTarget {
    path: PathBuf,
    parent: String,
    identity: String,
    modified: SystemTime,
    size: u64,
    attributes: u32,
    descendants: Vec<Self>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RecycleOutcome {
    Recycled,
    Cancelled,
    Changed,
    Unavailable,
    /// A shell operation was attempted. Never retry without checking both locations.
    Unconfirmed,
}

fn deny() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn in_bin(path: &Path) -> bool {
    path.components()
        .nth(2)
        .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case("$Recycle.Bin"))
}
impl RecycleTarget {
    fn inspect(path: &Path, parent: &str, directory: bool) -> io::Result<(Self, File)> {
        // Deny writers. The shell needs delete sharing to rename the original into the bin.
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(path)?;
        let info = shell::file_info(&file)?;
        let forbidden = FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_SYSTEM;
        if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
            || info.dwFileAttributes & forbidden != 0
            || info.nNumberOfLinks != 1
            || (info.nFileIndexLow == 0 && info.nFileIndexHigh == 0)
            || shell::final_name(&file)? != path
        {
            return Err(deny());
        }
        let meta = file.metadata()?;
        Ok((
            Self {
                path: path.to_owned(),
                parent: parent.to_owned(),
                identity: shell::identity_from_info(info, directory)?,
                modified: meta.modified()?,
                size: if directory { 0 } else { meta.len() },
                descendants: Vec::new(),
                attributes: info.dwFileAttributes,
            },
            file,
        ))
    }

    pub fn capture(path: &Path) -> io::Result<Self> {
        if !fixed_path(path) || in_bin(path) {
            return Err(deny());
        }
        let folder = path.parent().ok_or_else(deny)?;
        let parent = directory_identity(folder)?;
        let _guard = PinnedDirectory::open(folder, &parent)?;
        Self::inspect(path, &parent, false).map(|(item, _)| item)
    }

    pub fn capture_directory(
        path: &Path,
        limit: usize,
        allowed: impl Fn(&Path) -> bool,
    ) -> io::Result<Self> {
        if !fixed_path(path) || in_bin(path) || !allowed(path) {
            return Err(deny());
        }
        let folder = path.parent().ok_or_else(deny)?;
        let parent = directory_identity(folder)?;
        let _guard = PinnedDirectory::open(folder, &parent)?;
        Self::tree(path, &parent, limit.min(250), allowed).map(|(item, _)| item)
    }

    fn tree(
        path: &Path,
        parent: &str,
        limit: usize,
        allowed: impl Fn(&Path) -> bool,
    ) -> io::Result<(Self, File)> {
        let (mut root, handle) = Self::inspect(path, parent, true)?;
        let mut pending = vec![(path.to_owned(), root.identity.clone())];
        while let Some((folder, id)) = pending.pop() {
            let _pin = PinnedDirectory::open(&folder, &id)?;
            for child in std::fs::read_dir(&folder)? {
                let child = child?;
                let path = child.path();
                if root.descendants.len() >= limit || !fixed_path(&path) || !allowed(&path) {
                    return Err(deny());
                }
                let directory = child.file_type()?.is_dir();
                let (item, _) = Self::inspect(&path, &id, directory)?;
                if directory {
                    pending.push((path, item.identity.clone()));
                }
                root.descendants.push(item);
            }
        }
        root.descendants
            .sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok((root, handle))
    }

    fn revalidate(&self) -> io::Result<File> {
        let (actual, file) = if self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            Self::tree(&self.path, &self.parent, self.descendants.len(), |path| {
                self.descendants
                    .binary_search_by(|item| item.path.as_path().cmp(path))
                    .is_ok()
            })?
        } else {
            Self::inspect(&self.path, &self.parent, false)?
        };
        if actual != *self {
            return Err(deny());
        }
        Ok(file)
    }

    pub fn contents(&self) -> impl Iterator<Item = (&Path, u64)> {
        self.descendants
            .iter()
            .map(|it| (it.path.as_path(), it.size))
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub fn recycle(&self, current: impl Fn() -> bool) -> RecycleOutcome {
        use RecycleOutcome::*;
        if !current() {
            return Cancelled;
        }
        let Some(folder) = self.path.parent() else {
            return Changed;
        };
        let Ok(_parents) = PinnedDirectory::open(folder, &self.parent) else {
            return Changed;
        };
        let Ok(original) = self.revalidate() else {
            return Changed;
        };

        let Ok(Some(_com)) = shortcut::apartment() else {
            return Unavailable;
        };
        let wide: Vec<_> = self.path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path is checked and NUL-terminated. All COM objects stay
        // in this STA and are dropped before the apartment guard.
        let bind = || -> windows::core::Result<_> {
            unsafe {
                let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
                let source: ITransferSource =
                    item.GetParent()?.BindToHandler(None, &BHID_Transfer)?;
                let bin: IShellItem =
                    SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
                Ok((source, item, bin))
            }
        };
        let Ok((source, item, bin)) = bind() else {
            return Unavailable;
        };
        // Binding to the shell can take time. Reopen the exact path immediately
        // before dispatch. Keep the original handle to check where it ended up.
        if self.revalidate().is_err() {
            return Changed;
        }
        if !current() {
            return Cancelled;
        }
        // SAFETY: both items belong to the current apartment and the destination
        // is the Windows recycle bin, never a location supplied by the user.
        let result =
            unsafe { source.RecycleItem(&item, &bin, TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) };
        if result.is_ok()
            && shell::final_name(&original)
                .is_ok_and(|p| in_bin(&p) && p.components().next() == self.path.components().next())
            && matches!(self.path.try_exists(), Ok(false))
        {
            Recycled
        } else {
            Unconfirmed
        }
    }
}

#[test]
fn folder_review_requires_exact_descendants_and_never_recycles_in_test() -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!(
        "flowgo-review-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder)?;
    let child = folder.join("child");
    std::fs::create_dir(&child)?;
    let file = child.join("doc.txt");
    std::fs::write(&file, b"review")?;
    assert!(RecycleTarget::capture(&folder).is_err());
    assert!(RecycleTarget::capture_directory(&folder, 1, |_| true).is_err());
    assert!(RecycleTarget::capture_directory(&folder, 2, |p| p != file).is_err());
    let item = RecycleTarget::capture_directory(&folder, 2, |_| true)?;
    assert_eq!(item.contents().count(), 2);
    drop(item.revalidate()?);
    let extra = child.join("new.txt");
    std::fs::write(&extra, b"added")?;
    assert!(item.revalidate().is_err());
    std::fs::remove_file(extra)?;
    std::fs::remove_file(file)?;
    std::fs::remove_dir(child)?;
    std::fs::remove_dir(folder)
}
