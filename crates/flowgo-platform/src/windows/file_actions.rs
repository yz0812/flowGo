use std::{
    io,
    num::NonZeroIsize,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::{Shell::*, WindowsAndMessaging::*},
};
use windows::core::{PCSTR, PCWSTR};

/// Never fall back to copy/delete and never replace an existing item.
pub fn move_checked(
    source: &Path,
    id: &str,
    from: &str,
    target: &Path,
    directory: &str,
) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    if !super::fixed_path(source)
        || !super::fixed_path(target)
        || super::directory_identity(target.parent().ok_or_else(deny)?)? != directory
    {
        return Err(deny());
    }
    let _source_dirs = super::shell::pin_parents(source.parent().ok_or_else(deny)?, from, source)?;
    let _dest_dirs =
        super::shell::pin_parents(target.parent().ok_or_else(deny)?, directory, target)?;
    let f = std::fs::File::options()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source)?;
    let info = super::shell::file_info(&f)?;
    if info.dwFileAttributes & 0x410 != 0
        || info.nNumberOfLinks != 1
        || super::shell::identity_from_info(info, false)? != id
    {
        return Err(deny());
    }
    rename_exclusive(&f, target)
}

/// Publish an immutable version. The staging handle stays exclusive from
/// creation through flush and no-replace rename, including cancellation.
pub fn publish_snapshot(
    target: &Path,
    directory: &str,
    bytes: &[u8],
    current: impl Fn() -> bool,
) -> io::Result<()> {
    use std::io::Write;
    use windows_sys::Win32::Storage::FileSystem::*;
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    let parent = target.parent().ok_or_else(deny)?;
    if !super::fixed_path(target) || bytes.len() > 65536 || !current() {
        return Err(deny());
    }
    let _pin = super::PinnedDirectory::open(parent, directory)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = parent.join(format!(".flowgo-{}-{stamp}.part", std::process::id()));
    let mut f = std::fs::File::options()
        .write(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(tmp)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        rename_exclusive(&f, target)
    })();
    if result.is_err() {
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: only the newly created, still exclusive staging handle can
        // be removed. A cleanup failure leaves an ignored .part file.
        unsafe {
            SetFileInformationByHandle(
                f.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            );
        }
    }
    result
}

fn rename_exclusive(f: &std::fs::File, target: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let name: Vec<u16> = target.as_os_str().encode_wide().collect();
    let bytes = std::mem::size_of::<FILE_RENAME_INFO>() + name.len() * 2;
    let mut buffer = vec![0usize; bytes.div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: the aligned zeroed allocation includes the flexible UTF-16 tail.
    // RootDirectory and ReplaceIfExists remain zero. Source handle pins the verified file.
    unsafe {
        let ptr = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*ptr).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            std::ptr::addr_of_mut!((*ptr).FileName).cast(),
            name.len(),
        );
        if SetFileInformationByHandle(f.as_raw_handle(), FileRenameInfo, ptr.cast(), bytes as u32)
            == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
/// A normal filesystem copy. Keep both directories and the source pinned.
/// The native copy engine handles metadata, alternate streams and cancellation.
pub fn copy_checked(
    source: &Path,
    id: &str,
    from: &str,
    target: &Path,
    directory: &str,
    progress: impl Fn(u64, u64) -> bool + Sync,
) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    type Callback<'a> = &'a (dyn Fn(u64, u64) -> bool + Sync);
    unsafe extern "system" fn update(
        total: i64,
        done: i64,
        _: i64,
        _: i64,
        _: u32,
        _: u32,
        _: HANDLE,
        _: HANDLE,
        data: *const std::ffi::c_void,
    ) -> u32 {
        // SAFETY: CopyFileExW invokes the callback only during the call below.
        let cb = unsafe { *data.cast::<Callback<'_>>() };
        let proceed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cb(done.max(0) as u64, total.max(0) as u64)
        }))
        .unwrap_or(false);
        if proceed {
            PROGRESS_CONTINUE
        } else {
            PROGRESS_CANCEL
        }
    }
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    if !super::fixed_path(target) || source.extension() != target.extension() || !progress(0, 0) {
        return Err(deny());
    }
    let _dest = super::PinnedDirectory::open(target.parent().ok_or_else(deny)?, directory)?;
    let file = super::ScopedFile::open(source.parent().ok_or_else(deny)?, from, source)?;
    if super::file_identity(source)? != id
        || file.metadata()?.file_attributes()
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
    {
        return Err(deny());
    }
    let src: Vec<_> = source.as_os_str().encode_wide().chain([0]).collect();
    let dst: Vec<_> = target.as_os_str().encode_wide().chain([0]).collect();
    let cb: Callback<'_> = &progress;
    // SAFETY: terminated buffers and callback state live through this synchronous call.
    let ok = unsafe {
        CopyFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            Some(update),
            std::ptr::from_ref(&cb).cast(),
            std::ptr::null_mut(),
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn shell_item(owner: NonZeroIsize, path: &Path) -> io::Result<()> {
    let _com = super::shortcut::apartment()?;
    if !super::fixed_path(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let hwnd = HWND(owner.get() as _);
    // SAFETY: invoked on the owning UI thread for one explicitly selected shell item.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        {
            let menu: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject)?;
            let mut pt = POINT::default();
            GetCursorPos(&mut pt)?;
            let popup = CreatePopupMenu()?;
            let populated = menu.QueryContextMenu(popup, 0, 1, 0x7fff, 0).ok();
            let choice = if populated.is_ok() {
                TrackPopupMenu(
                    popup,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    None,
                    hwnd,
                    None,
                )
                .0
            } else {
                0
            };
            DestroyMenu(popup)?;
            populated?;
            if choice > 0 {
                let info = CMINVOKECOMMANDINFO {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                    hwnd,
                    lpVerb: PCSTR((choice - 1) as usize as _),
                    nShow: 1,
                    ..Default::default()
                };
                menu.InvokeCommand(&info)?;
            }
        }
    }
    Ok(())
}
