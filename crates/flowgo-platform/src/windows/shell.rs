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
            WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::w,
};

pub(super) fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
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

/// A file number is local to its volume. Only compare within a verified root,
/// together with the creation time. Ambiguous hard links are never paired.
pub fn history_number(path: &Path) -> Option<std::num::NonZeroU64> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let info = file_info(&file).ok()?;
    if info.dwFileAttributes & 0x400 != 0 || info.nNumberOfLinks != 1 {
        return None;
    }
    std::num::NonZeroU64::new(
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    )
}

/// Accept only normal drive-letter paths on local fixed volumes.
pub fn fixed_path(path: &Path) -> bool {
    local_path(path, false)
}

fn local_path(path: &Path, accept_removable: bool) -> bool {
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
            Component::Normal(name) => name.to_str().is_some_and(|s| {
                let stem = s
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim_end()
                    .to_ascii_uppercase();
                !s.contains([':', '\0', '*', '?', '<', '>', '"', '|'])
                    && !s.ends_with([' ', '.'])
                    && !matches!(
                        stem.as_str(),
                        "NUL" | "CON" | "COM" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
                    )
                    && !stem
                        .strip_prefix("COM")
                        .or_else(|| stem.strip_prefix("LPT"))
                        .is_some_and(|tail| {
                            tail.chars().count() == 1 && tail.chars().all(char::is_numeric)
                        })
            }),
            _ => false,
        })
    {
        return false;
    }
    let volume = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: volume is a nul-terminated drive root, with no user supplied name.
    let kind = unsafe { GetDriveTypeW(volume.as_ptr()) };
    kind == DRIVE_FIXED || (accept_removable && kind == DRIVE_REMOVABLE)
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
    let info = file_info(&file)?;
    identity_from_info(info, directory)
}
pub(super) fn file_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: we hold a valid file until the synchronous metadata call has completed.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}
pub(super) fn identity_from_info(
    info: BY_HANDLE_FILE_INFORMATION,
    directory: bool,
) -> io::Result<String> {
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

fn final_name(file: &File) -> io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut data = vec![0_u16; 32768];
    // SAFETY: the file and writable UTF-16 output buffer live through this call.
    let n = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            data.as_mut_ptr(),
            data.len() as u32,
            0,
        )
    } as usize;
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    if n >= data.len() || !data[..n].starts_with(&[92, 92, 63, 92]) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(std::ffi::OsString::from_wide(&data[4..n]).into())
}

/// Keep the verified object and its non-reparse ancestors open through the read.
/// Share modes do not allow an ancestor to be renamed or deleted during this operation.
pub struct ScopedFile {
    _parents: Vec<File>,
    data: File,
}
impl io::Read for ScopedFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        io::Read::read(&mut self.data, buf)
    }
}
impl ScopedFile {
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.data.metadata()
    }
    pub fn open(root: &Path, expected: &str, path: &Path) -> io::Result<Self> {
        let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
        let relative = path.strip_prefix(root).map_err(|_| deny())?;
        if relative.as_os_str().is_empty()
            || !fixed_path(path)
            || !fixed_path(root)
            || root.parent().is_none()
        {
            return Err(deny());
        }
        let parents = pin_parents(root, expected, path)?;
        let data = checked_data(path)?;
        Ok(Self {
            _parents: parents,
            data,
        })
    }
}

fn pin_parents(root: &Path, expected: &str, path: &Path) -> io::Result<Vec<File>> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    let mut parents = Vec::new();
    let mut components = path
        .parent()
        .ok_or_else(deny)?
        .ancestors()
        .filter(|p| p.parent().is_some())
        .collect::<Vec<_>>();
    components.reverse();
    let mut checked = false;
    for parent in components {
        let dir = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(parent)?;
        let id = identity_from_info(file_info(&dir)?, true)?;
        if parent == root {
            if id != expected || final_name(&dir)? != root {
                return Err(deny());
            }
            checked = true;
        }
        parents.push(dir);
    }
    if !checked {
        return Err(deny());
    }
    Ok(parents)
}

fn checked_data(path: &Path) -> io::Result<File> {
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    let data = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let info = file_info(&data)?;
    if info.dwFileAttributes & (0x400 | 0x10) != 0
        || info.nNumberOfLinks != 1
        || final_name(&data)? != path
    {
        return Err(deny());
    }
    Ok(data)
}

/// Pin a user-selected directory while reading or replacing the single display
/// profile. Removable volumes are accepted here, never for ordinary scopes.
pub struct DisplayDirectory {
    path: std::path::PathBuf,
    id: String,
    _parents: Vec<File>,
}

impl DisplayDirectory {
    pub fn open(path: &Path) -> io::Result<Self> {
        if path.parent().is_none() || !local_path(path, true) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let id = identity(path, true)?;
        let parents = pin_parents(path, &id, &path.join("display-profile.json"))?;
        Ok(Self {
            path: path.into(),
            id,
            _parents: parents,
        })
    }
    pub fn identity(&self) -> &str {
        &self.id
    }
    pub fn profile(&self) -> std::path::PathBuf {
        self.path.join("display-profile.json")
    }
    pub fn read_profile(&self) -> io::Result<Vec<u8>> {
        const CAP: u64 = 4096;
        use std::io::Read;
        let file = checked_data(&self.profile())?;
        let size = file.metadata()?.len();
        if size > CAP {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let mut out = Vec::with_capacity(size as usize);
        file.take(CAP + 1).read_to_end(&mut out)?;
        if out.len() as u64 != size {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(out)
    }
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
        r"C:\NUL.txt",
        r"C:\con",
        r"C:\LPT1",
        "C:relative",
        r"relative",
    ] {
        assert!(!fixed_path(Path::new(path)));
    }
}

#[cfg(test)]
#[test]
fn scoped_file_refuses_other_objects_and_keeps_the_open_identity() -> io::Result<()> {
    use std::{fs, io::Read};
    let dir = std::env::temp_dir().join(format!("flowgo-read-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("中文字符 mixed.txt");
    let link = dir.join("link.txt");
    let id = directory_identity(&dir)?;
    fs::write(&path, b"data")?;
    assert!(history_number(&path).is_some());
    assert!(ScopedFile::open(&dir, "other", &path).is_err());
    assert!(ScopedFile::open(&dir, &id, &dir.join(r"..\other")).is_err());
    let mut file = ScopedFile::open(&dir, &id, &path)?;
    assert!(fs::rename(&path, &link).is_err());
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    assert_eq!(text, "data");
    drop(file);
    fs::hard_link(&path, &link)?;
    assert!(history_number(&link).is_none());
    assert!(ScopedFile::open(&dir, &id, &link).is_err());
    fs::remove_file(link)?;
    fs::remove_file(path)?;
    fs::remove_dir(dir)
}
