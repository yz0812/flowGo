//! Read-only change hints. A signal invalidates a tree, it is never a list of file names.
use std::{
    fs::OpenOptions,
    io,
    mem::size_of,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::null_mut,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SECURITY, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FindCloseChangeNotification,
        FindFirstChangeNotificationW, FindNextChangeNotification,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_QUERY_USN_JOURNAL, USN_JOURNAL_DATA_V0},
        Threading::WaitForSingleObject,
    },
};

pub struct ChangeSignal(HANDLE);

impl ChangeSignal {
    pub fn watch(root: &Path) -> io::Result<Self> {
        Self::watch_tree(root, true)
    }

    pub fn watch_tree(root: &Path, recursive: bool) -> io::Result<Self> {
        let mut path: Vec<_> = root.as_os_str().encode_wide().collect();
        if path.contains(&0) || !root.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        path.push(0);
        let flags = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SECURITY
            | FILE_NOTIFY_CHANGE_ATTRIBUTES;
        // SAFETY: nul-terminated buffer lives through this call; we exclusively own the result.
        let handle =
            unsafe { FindFirstChangeNotificationW(path.as_ptr(), recursive.into(), flags) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    pub fn changed(&mut self, timeout: Duration) -> io::Result<bool> {
        let ms = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
        // SAFETY: only this wrapper closes or rearms the handle. Rearm before reading the tree.
        unsafe {
            match WaitForSingleObject(self.0, ms) {
                WAIT_TIMEOUT => Ok(false),
                WAIT_OBJECT_0 if FindNextChangeNotification(self.0) != 0 => Ok(true),
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
}

impl Drop for ChangeSignal {
    fn drop(&mut self) {
        // SAFETY: single matching close for a successful watch.
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct JournalWindow {
    pub id: u64,
    pub first: i64,
    pub end: i64,
}

impl JournalWindow {
    /// Only meaningful after the caller has verified the volume and scope identities.
    pub fn contains(&self, journal: u64, next: i64) -> bool {
        self.id == journal && (self.first..=self.end).contains(&next)
    }
}

/// Query an existing local volume journal. Never create a journal or request elevation.
pub fn journal_window(drive: char) -> io::Result<JournalWindow> {
    if !drive.is_ascii_alphabetic() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let volume = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(format!(r"\\.\{drive}:"))?;
    let mut info = USN_JOURNAL_DATA_V0::default();
    let mut bytes = 0u32;
    let size = size_of::<USN_JOURNAL_DATA_V0>() as u32;
    // SAFETY: synchronous call on an open file. Writable output is exactly size bytes.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            FSCTL_QUERY_USN_JOURNAL,
            null_mut(),
            0,
            (&raw mut info).cast(),
            size,
            &mut bytes,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if bytes != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(JournalWindow {
        id: info.UsnJournalID,
        first: info.FirstUsn.max(info.LowestValidUsn),
        end: info.NextUsn,
    })
}
