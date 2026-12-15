//! Compare the default and named data streams before recycling a cross-drive
//! original. Only enumerate streams of an already pinned regular file.
use super::{ScopedFile, file_info, final_name, wide};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{self, Read},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::*,
};

struct Search(HANDLE);
impl Drop for Search {
    fn drop(&mut self) {
        // SAFETY: only valid stream enumeration handles enter Search.
        unsafe {
            FindClose(self.0);
        }
    }
}

pub struct CopyGuard {
    _streams: BTreeMap<OsString, File>,
    _main: ScopedFile,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn named(file: &File) -> io::Result<BTreeMap<OsString, File>> {
    let path = final_name(file)?;
    let name = wide(path.as_os_str())?;
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let mut streams = BTreeMap::new();
    // SAFETY: name is terminated and data matches the standard info class.
    let search = unsafe {
        FindFirstStreamW(
            name.as_ptr(),
            FindStreamInfoStandard,
            std::ptr::from_mut(&mut data).cast(),
            0,
        )
    };
    if search == INVALID_HANDLE_VALUE {
        let e = io::Error::last_os_error();
        // File systems without named streams report ERROR_INVALID_PARAMETER.
        if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(streams);
        }
        return Err(e);
    }
    let search = Search(search);
    let base = file_info(file)?;
    // The first record is the unnamed data stream, checked separately.
    loop {
        // SAFETY: search is live and data is writable until the call completes.
        if unsafe { FindNextStreamW(search.0, std::ptr::from_mut(&mut data).cast()) } == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
                break;
            }
            return Err(e);
        }
        let end = data
            .cStreamName
            .iter()
            .position(|c| *c == 0)
            .ok_or_else(invalid)?;
        let suffix = OsString::from_wide(&data.cStreamName[..end]);
        let stream = suffix
            .to_str()
            .and_then(|s| s.strip_prefix(':'))
            .and_then(|s| s.strip_suffix(":$DATA"))
            .ok_or_else(invalid)?;
        if stream.is_empty() || stream.contains([':', '/', '\\']) || streams.len() >= 64 {
            return Err(invalid());
        }
        let mut key = path.as_os_str().to_owned();
        key.push(&suffix);
        let handle = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(key)?;
        let info = file_info(&handle)?;
        if info.dwVolumeSerialNumber != base.dwVolumeSerialNumber
            || info.nFileIndexHigh != base.nFileIndexHigh
            || info.nFileIndexLow != base.nFileIndexLow
            || streams.insert(suffix, handle).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(streams)
}

impl ScopedFile {
    pub fn compare_copy(
        &mut self,
        mut dest: Self,
        current: impl Fn(u64, u64) -> bool,
    ) -> io::Result<CopyGuard> {
        let mut source_streams = named(&self.data)?;
        let mut copy_streams = named(&dest.data)?;
        if !source_streams.keys().eq(copy_streams.keys()) {
            return Err(invalid());
        }
        let total = source_streams
            .values()
            .try_fold(self.metadata()?.len(), |n, stream| {
                n.checked_add(stream.metadata()?.len()).ok_or_else(invalid)
            })?;
        let mut done = 0;
        let mut a = vec![0u8; 256 << 10];
        let mut b = vec![0u8; a.len()];
        let mut compare = |left: &mut File, right: &mut File| -> io::Result<()> {
            let mut remaining = left.metadata()?.len();
            if remaining != right.metadata()?.len() {
                return Err(invalid());
            }
            while remaining != 0 {
                if !current(done, total) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let n = remaining.min(a.len() as u64) as usize;
                left.read_exact(&mut a[..n])?;
                right.read_exact(&mut b[..n])?;
                if a[..n] != b[..n] {
                    return Err(invalid());
                }
                done += n as u64;
                remaining -= n as u64;
            }
            Ok(())
        };
        compare(&mut self.data, &mut dest.data)?;
        for (left, right) in source_streams.values_mut().zip(copy_streams.values_mut()) {
            compare(left, right)?;
        }
        if !current(done, total) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(CopyGuard {
            _streams: copy_streams,
            _main: dest,
        })
    }
}
