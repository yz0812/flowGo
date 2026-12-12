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
            BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
        },
        System::{
            Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
            Threading::GetCurrentThreadId,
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
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: we hold a valid file until the synchronous metadata call has completed.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let t = info.ftCreationTime;
    Ok(format!(
        "app:{:08x}{:08x}{:08x}{:08x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        t.dwHighDateTime,
        t.dwLowDateTime
    ))
}
