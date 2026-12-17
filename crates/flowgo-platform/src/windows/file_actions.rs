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
