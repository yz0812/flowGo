//! Read-only change hints. A signal invalidates a tree, it is never a list of file names.
use std::{
    fs::{File, OpenOptions},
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
        FILE_FLAG_BACKUP_SEMANTICS, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SECURITY,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FindCloseChangeNotification,
        FindFirstChangeNotificationW, FindNextChangeNotification,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL,
            READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
        },
        Threading::WaitForSingleObject,
    },
};

pub struct ChangeSignal(HANDLE);

impl ChangeSignal {
    pub fn watch(root: &Path) -> io::Result<Self> {
        Self::watch_tree(root, true)
    }

    pub fn watch_tree(root: &Path, recursive: bool) -> io::Result<Self> {
        Self::subscribe(root, recursive, true)
    }
    /// Only subscribe to file/directory name additions, removals, and renames,
    /// ignoring file data writes, attribute updates, and ACL changes.
    pub fn watch_names_tree(root: &Path, recursive: bool) -> io::Result<Self> {
        Self::subscribe_mode(root, recursive, false, false)
    }
    /// External snapshots only contain names. ACL and attribute changes can
    /// still affect visibility, but ordinary file writes need no directory walk.
    pub fn watch_names(root: &Path) -> io::Result<Self> {
        Self::subscribe(root, true, false)
    }
    fn subscribe(root: &Path, recursive: bool, writes: bool) -> io::Result<Self> {
        Self::subscribe_mode(root, recursive, writes, true)
    }
    fn subscribe_mode(
        root: &Path,
        recursive: bool,
        writes: bool,
        attrs_and_acl: bool,
    ) -> io::Result<Self> {
        let mut path: Vec<_> = root.as_os_str().encode_wide().collect();
        if path.contains(&0) || !root.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        path.push(0);
        let mut flags = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;
        if attrs_and_acl {
            flags |= FILE_NOTIFY_CHANGE_SECURITY | FILE_NOTIFY_CHANGE_ATTRIBUTES;
        }
        if writes {
            flags |= FILE_NOTIFY_CHANGE_LAST_WRITE;
        }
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

// Prefer the privileged volume journal when running elevated so records carry
// file names directly. Fall back to the unprivileged root handle otherwise.
fn with_journal<T>(drive: char, operation: impl Fn(&File, u32) -> io::Result<T>) -> io::Result<T> {
    if !drive.is_ascii_alphabetic() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    if let Ok(volume) = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .open(format!(r"\\.\{drive}:"))
    {
        match operation(&volume, FSCTL_READ_USN_JOURNAL) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
            result => return result,
        }
    }
    let root = OpenOptions::new()
        .share_mode(share)
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!(r"{drive}:\"))?;
    operation(&root, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL)
}

/// Reusable volume/root journal handle so one refresh cycle avoids reopening `\\.\X:` repeatedly.
pub struct VolumeJournal {
    file: File,
    control: u32,
}

impl VolumeJournal {
    pub fn query_window(&self) -> io::Result<JournalWindow> {
        query_window(&self.file)
    }

    pub fn read_batch(
        &self,
        journal_id: u64,
        start_usn: i64,
        max_records: usize,
    ) -> io::Result<JournalBatch> {
        if max_records == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let query = journal_query(journal_id, start_usn);
        let batch = read_batch(&self.file, self.control, &query)?;
        Ok(limit_batch(batch, max_records))
    }
}

pub fn open_usn_journal(drive: char) -> io::Result<VolumeJournal> {
    if !drive.is_ascii_alphabetic() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    if let Ok(volume) = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .open(format!(r"\\.\{drive}:"))
        && query_window(&volume).is_ok()
    {
        return Ok(VolumeJournal {
            file: volume,
            control: FSCTL_READ_USN_JOURNAL,
        });
    }
    let root = OpenOptions::new()
        .share_mode(share)
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!(r"{drive}:\"))?;
    query_window(&root)?;
    Ok(VolumeJournal {
        file: root,
        control: FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
    })
}

/// Query an existing local volume journal. Never create a journal or request elevation.
pub fn journal_window(drive: char) -> io::Result<JournalWindow> {
    with_journal(drive, |volume, _| query_window(volume))
}

fn query_window(volume: &File) -> io::Result<JournalWindow> {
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

pub mod usn_reason {
    pub use windows_sys::Win32::System::Ioctl::{
        USN_REASON_BASIC_INFO_CHANGE, USN_REASON_CLOSE, USN_REASON_DATA_EXTEND,
        USN_REASON_DATA_OVERWRITE, USN_REASON_DATA_TRUNCATION, USN_REASON_FILE_CREATE,
        USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRecord {
    pub usn: i64,
    pub file_ref: u64,
    pub parent_ref: u64,
    pub reason: u32,
    pub attributes: u32,
    /// Empty for unprivileged reads. Resolve changes by ID under authorized parents.
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalBatch {
    pub next_usn: i64,
    pub records: Vec<JournalRecord>,
}

/// Parse a raw `FSCTL_READ_USN_JOURNAL` buffer into bounded V2 records.
pub fn parse_usn_records(buf: &[u8]) -> io::Result<JournalBatch> {
    parse_batch(buf, false)
}

fn parse_batch(buf: &[u8], strict: bool) -> io::Result<JournalBatch> {
    if buf.len() < 8 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let next_usn = i64::from_le_bytes(buf[..8].try_into().unwrap());
    let mut records = Vec::new();
    let mut offset = 8;
    while offset < buf.len() {
        if offset + 8 > buf.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let record_len = u32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap()) as usize;
        let major = u16::from_le_bytes(buf[offset + 4..offset + 6].try_into().unwrap());
        if record_len < 8
            || offset
                .checked_add(record_len)
                .is_none_or(|end| end > buf.len())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let rec = &buf[offset..offset + record_len];
        if strict && major != 2 {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if major == 2 {
            if record_len < 60 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let file_ref = u64::from_le_bytes(rec[8..16].try_into().unwrap());
            let parent_ref = u64::from_le_bytes(rec[16..24].try_into().unwrap());
            let usn = i64::from_le_bytes(rec[24..32].try_into().unwrap());
            let reason = u32::from_le_bytes(rec[40..44].try_into().unwrap());
            let attributes = u32::from_le_bytes(rec[52..56].try_into().unwrap());
            let name_len = u16::from_le_bytes(rec[56..58].try_into().unwrap()) as usize;
            let name_off = u16::from_le_bytes(rec[58..60].try_into().unwrap()) as usize;
            if name_off < 60
                || !name_len.is_multiple_of(2)
                || name_off
                    .checked_add(name_len)
                    .is_none_or(|end| end > record_len)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let units: Vec<u16> = rec[name_off..name_off + name_len]
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect();
            let file_name = String::from_utf16(&units)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            records.push(JournalRecord {
                usn,
                file_ref,
                parent_ref,
                reason,
                attributes,
                file_name,
            });
        }
        offset += record_len;
    }
    Ok(JournalBatch { next_usn, records })
}

fn journal_query(journal_id: u64, start_usn: i64) -> READ_USN_JOURNAL_DATA_V0 {
    use windows_sys::Win32::System::Ioctl::{
        USN_REASON_HARD_LINK_CHANGE, USN_REASON_REPARSE_POINT_CHANGE,
    };
    const MASK: u32 = usn_reason::USN_REASON_FILE_CREATE
        | usn_reason::USN_REASON_FILE_DELETE
        | usn_reason::USN_REASON_RENAME_OLD_NAME
        | usn_reason::USN_REASON_RENAME_NEW_NAME
        | usn_reason::USN_REASON_CLOSE
        | usn_reason::USN_REASON_BASIC_INFO_CHANGE
        | usn_reason::USN_REASON_DATA_OVERWRITE
        | usn_reason::USN_REASON_DATA_EXTEND
        | usn_reason::USN_REASON_DATA_TRUNCATION
        | USN_REASON_HARD_LINK_CHANGE
        | USN_REASON_REPARSE_POINT_CHANGE;
    READ_USN_JOURNAL_DATA_V0 {
        StartUsn: start_usn,
        ReasonMask: MASK,
        ReturnOnlyOnClose: 0,
        Timeout: 0,
        BytesToWaitFor: 0,
        UsnJournalID: journal_id,
    }
}

/// Read existing USN records without creating a journal or requesting elevation.
pub fn read_usn_journal(
    drive: char,
    journal_id: u64,
    start_usn: i64,
    max_records: usize,
) -> io::Result<JournalBatch> {
    if max_records == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let query = journal_query(journal_id, start_usn);
    let batch = with_journal(drive, |volume, control| read_batch(volume, control, &query))?;
    Ok(limit_batch(batch, max_records))
}

fn read_batch(
    volume: &File,
    control: u32,
    query: &READ_USN_JOURNAL_DATA_V0,
) -> io::Result<JournalBatch> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut bytes = 0u32;
    // SAFETY: synchronous call on an open volume handle with valid input struct and writable buffer.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            control,
            std::ptr::from_ref(query).cast(),
            size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
            &mut bytes,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    parse_batch(&buf[..bytes as usize], true)
}

fn limit_batch(mut batch: JournalBatch, max_records: usize) -> JournalBatch {
    if let Some(next) = batch.records.get(max_records) {
        // StartUsn is inclusive. Resume at the first omitted record.
        batch.next_usn = next.usn;
        batch.records.truncate(max_records);
    }
    batch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v2_record(usn: i64, file_ref: u64, parent_ref: u64, reason: u32, name: &str) -> Vec<u8> {
        let utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let rec_len = (60 + utf16.len() + 7) & !7;
        let mut rec = vec![0u8; rec_len];
        rec[0..4].copy_from_slice(&(rec_len as u32).to_le_bytes());
        rec[4..6].copy_from_slice(&2u16.to_le_bytes());
        rec[8..16].copy_from_slice(&file_ref.to_le_bytes());
        rec[16..24].copy_from_slice(&parent_ref.to_le_bytes());
        rec[24..32].copy_from_slice(&usn.to_le_bytes());
        rec[40..44].copy_from_slice(&reason.to_le_bytes());
        rec[52..56].copy_from_slice(&0x20u32.to_le_bytes());
        rec[56..58].copy_from_slice(&(utf16.len() as u16).to_le_bytes());
        rec[58..60].copy_from_slice(&60u16.to_le_bytes());
        rec[60..60 + utf16.len()].copy_from_slice(&utf16);
        rec
    }

    #[test]
    fn parse_usn_records_handles_valid_v2_skips_other_versions_and_rejects_truncation() {
        let mut buf = 96i64.to_le_bytes().to_vec();
        buf.extend(v2_record(
            32,
            10,
            5,
            usn_reason::USN_REASON_FILE_CREATE,
            "说明.txt",
        ));
        let mut v3 = vec![0u8; 16];
        v3[0..4].copy_from_slice(&16u32.to_le_bytes());
        v3[4..6].copy_from_slice(&3u16.to_le_bytes());
        buf.extend(v3);
        buf.extend(v2_record(
            64,
            11,
            5,
            usn_reason::USN_REASON_RENAME_NEW_NAME,
            "新文件.rs",
        ));

        let batch = parse_usn_records(&buf).unwrap();
        assert!(parse_batch(&buf, true).is_err());
        let first = limit_batch(batch.clone(), 1);
        assert_eq!(first.next_usn, 64);
        assert_eq!(first.records.len(), 1);
        assert_eq!(batch.next_usn, 96);
        assert_eq!(batch.records.len(), 2);
        assert_eq!(batch.records[0].file_name, "说明.txt");
        assert_eq!(batch.records[1].file_name, "新文件.rs");

        assert_eq!(
            parse_usn_records(&buf[..4]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            parse_usn_records(&buf[..buf.len() - 4]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut bad_off = 96i64.to_le_bytes().to_vec();
        let mut rec = v2_record(32, 10, 5, 1, "a.txt");
        rec[58..60].copy_from_slice(&40u16.to_le_bytes());
        bad_off.extend(rec);
        assert_eq!(
            parse_usn_records(&bad_off).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
