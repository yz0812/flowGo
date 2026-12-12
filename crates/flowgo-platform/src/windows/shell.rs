use std::{
    ffi::OsStr,
    fs::File,
    io,
    num::NonZeroIsize,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, GetDriveTypeW, GetFileInformationByHandle,
        },
        System::{
            Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
            Threading::GetCurrentThreadId,
            WindowsProgramming::DRIVE_FIXED,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::w,
};

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut v: Vec<_> = value.encode_wide().collect();
    if v.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    v.push(0);
    Ok(v)
}
pub fn shell_open(value: &OsStr) -> io::Result<()> {
    let path = wide(value)?;
    // SAFETY: no arguments or alternate command interpreter, one nul-terminated target.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        Err(io::Error::from_raw_os_error(result as i32))
    } else {
        Ok(())
    }
}

pub fn set_startup(on: bool) -> io::Result<()> {
    let path = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = w!("flowGo");
    let mut command = vec![b'"' as u16];
    command.extend(std::env::current_exe()?.as_os_str().encode_wide());
    command.extend("\" --background\0".encode_utf16());
    // SAFETY: fixed current-user key/value, REG_SZ size in bytes including terminator.
    let code = unsafe {
        if on {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                path,
                name,
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, path, name)
        }
    };
    if code == ERROR_SUCCESS || (!on && code == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

pub fn set_pinned(id: NonZeroIsize, on: bool) -> io::Result<()> {
    let window = id.get() as HWND;
    // SAFETY: apply only to the caller's own window.
    unsafe {
        if GetWindowThreadProcessId(window, null_mut()) != GetCurrentThreadId() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        if SetWindowPos(
            window,
            after,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn file_identity(path: &Path) -> io::Result<String> {
    identity(path, false)
}

/// Accept only normal drive-letter paths on local fixed volumes.
pub fn fixed_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return false;
    };
    if !matches!(parts.next(), Some(Component::RootDir))
        || !parts.all(|part| match part {
            Component::Normal(name) => name
                .to_str()
                .is_some_and(|s| !s.contains([':', '\0']) && !s.ends_with([' ', '.'])),
            _ => false,
        })
    {
        return false;
    }
    let volume = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: volume is a nul-terminated drive root, with no user supplied name.
    unsafe { GetDriveTypeW(volume.as_ptr()) == DRIVE_FIXED }
}

pub fn directory_identity(path: &Path) -> io::Result<String> {
    use std::os::windows::fs::MetadataExt;
    if !fixed_path(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut parent = std::path::PathBuf::new();
    for part in path.components() {
        parent.push(part);
        if !matches!(part, std::path::Component::Normal(_)) {
            continue;
        }
        let m = std::fs::symlink_metadata(&parent)?;
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    identity(path, true)
}

fn identity(path: &Path, directory: bool) -> io::Result<String> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(if directory {
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        } else {
            0
        })
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: we hold a valid file until the synchronous metadata call has completed.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if directory && info.dwFileAttributes & (0x400 | 0x10) != 0x10 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let kind = if directory { "dir" } else { "app" };
    let t = info.ftCreationTime;
    Ok(format!(
        "{kind}:{:08x}{:08x}{:08x}{:08x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        t.dwHighDateTime,
        t.dwLowDateTime
    ))
}

#[cfg(test)]
#[test]
fn local_directory_identity_excludes_alias_namespaces() {
    let dir = std::env::temp_dir();
    assert!(directory_identity(&dir).unwrap().starts_with("dir:"));
    for path in [
        r"\\example\share",
        r"\\?\C:\",
        r"C:\a\..\b",
        r"C:\bad:stream",
        "C:relative",
        r"relative",
    ] {
        assert!(!fixed_path(Path::new(path)));
    }
}
