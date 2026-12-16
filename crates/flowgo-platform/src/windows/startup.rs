//! Manage per-user startup and Native Messaging values. Never interpret another command, expand
//! its variables, or adopt an existing entry when enabling startup.
use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
            REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
            RegSetValueExW,
        },
    },
    core::w,
};

const RUN: *const u16 = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: *const u16 = w!("flowGo");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Entry {
    Missing,
    Matching,
    Other,
}

fn command(program: &Path) -> io::Result<Vec<u16>> {
    let mut wide = vec![b'"' as u16];
    wide.extend(program.as_os_str().encode_wide());
    if !program.is_absolute() || wide[1..].iter().any(|c| matches!(c, 0 | 34)) || wide.len() > 32768
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    wide.extend("\" --background\0".encode_utf16());
    Ok(wide)
}

fn compare(expected: &[u16], actual: &[u16], kind: u32, bytes: u32) -> Entry {
    if kind == REG_SZ && bytes as usize == std::mem::size_of_val(expected) && actual == expected {
        Entry::Matching
    } else {
        Entry::Other
    }
}

fn should_change(entry: Entry, enable: bool) -> io::Result<bool> {
    match (entry, enable) {
        (Entry::Missing, true) | (Entry::Matching, false) => Ok(true),
        (_, true) => Err(io::ErrorKind::AlreadyExists.into()),
        (_, false) => Ok(false),
    }
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this guard owns the key obtained from open/create.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn open(path: *const u16, create: bool) -> io::Result<Option<Self>> {
        let mut key = null_mut();
        let rights = KEY_QUERY_VALUE | KEY_SET_VALUE;
        // SAFETY: fixed user key, valid output slot and no borrowed attributes.
        let code = unsafe {
            if create {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    path,
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    rights,
                    null(),
                    &mut key,
                    null_mut(),
                )
            } else {
                RegOpenKeyExW(HKEY_CURRENT_USER, path, 0, rights, &mut key)
            }
        };
        match code {
            ERROR_SUCCESS => Ok(Some(Self(key))),
            ERROR_FILE_NOT_FOUND if !create => Ok(None),
            other => Err(io::Error::from_raw_os_error(other as i32)),
        }
    }

    fn entry(&self, name: *const u16, expected: &[u16]) -> io::Result<Entry> {
        let mut value = vec![0u16; expected.len()];
        let mut bytes = std::mem::size_of_val(expected) as u32;
        let mut kind = 0;
        // SAFETY: read only the named value into a bounded buffer. Query the
        // exact stored bytes, without expansion or adding a terminator.
        let code = unsafe {
            RegQueryValueExW(
                self.0,
                name,
                null(),
                &mut kind,
                value.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match code {
            ERROR_FILE_NOT_FOUND => Ok(Entry::Missing),
            ERROR_MORE_DATA => Ok(Entry::Other),
            ERROR_SUCCESS => Ok(compare(expected, &value, kind, bytes)),
            other => Err(io::Error::from_raw_os_error(other as i32)),
        }
    }
}

fn change(program: &Path, enable: bool) -> io::Result<bool> {
    let expected = command(program)?;
    change_value(RUN, NAME, &expected, enable, false)
}

/// Register only a fixed application key. Never replace another host's manifest.
pub fn set_tab_host(browser: &str, manifest: &Path, enable: bool) -> io::Result<bool> {
    let path = match browser {
        "chrome" => w!(r"Software\Google\Chrome\NativeMessagingHosts\local.flowgo.tabs"),
        "edge" => w!(r"Software\Microsoft\Edge\NativeMessagingHosts\local.flowgo.tabs"),
        "firefox" => w!(r"Software\Mozilla\NativeMessagingHosts\local.flowgo.tabs"),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    if !super::fixed_path(manifest) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let value = super::shell::wide(manifest.as_os_str())?;
    change_value(path, w!(""), &value, enable, true)
}

fn change_value(
    path: *const u16,
    name: *const u16,
    expected: &[u16],
    enable: bool,
    host: bool,
) -> io::Result<bool> {
    let Some(key) = Key::open(path, enable)? else {
        return Ok(false);
    };
    let entry = key.entry(name, expected)?;
    if host && entry == Entry::Other {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if host && enable && entry == Entry::Matching {
        return Ok(false);
    }
    if !should_change(entry, enable)? {
        return Ok(false);
    }
    // SAFETY: use the same open key. REG_SZ includes exactly one trailing NUL.
    let code = unsafe {
        if enable {
            RegSetValueExW(
                key.0,
                name,
                0,
                REG_SZ,
                expected.as_ptr().cast(),
                (expected.len() * 2) as u32,
            )
        } else {
            RegDeleteValueW(key.0, name)
        }
    };
    match code {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND if !enable => Ok(false),
        other => Err(io::Error::from_raw_os_error(other as i32)),
    }
}

/// Returns whether the operating-system value was actually changed.
pub fn set_startup(on: bool) -> io::Result<bool> {
    change(&std::env::current_exe()?, on)
}

fn schtasks_exe() -> io::Result<std::path::PathBuf> {
    let sys = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?;
    Ok(sys.join("System32").join("schtasks.exe"))
}

fn run_schtasks(args: &[&str]) -> io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(schtasks_exe()?)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

fn task_command(program: &Path) -> io::Result<String> {
    if !super::fixed_path(program) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let s = program
        .to_str()
        .ok_or(io::ErrorKind::InvalidInput)?;
    if s.contains(['"', '\0', '\r', '\n']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!("\"{s}\" --background"))
}

/// Manage an elevated logon scheduled task (`flowGo`) so elevated installs
/// can start silently without a UAC prompt at logon.
pub fn set_elevated_startup(on: bool) -> io::Result<bool> {
    if on {
        if !super::is_elevated() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let exe = std::env::current_exe()?;
        let cmd = task_command(&exe)?;
        let out = run_schtasks(&[
            "/Create",
            "/TN",
            "flowGo",
            "/TR",
            &cmd,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/F",
        ])?;
        if !out.status.success() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ));
        }
        // Remove the ordinary Run key so the app does not launch twice at logon.
        let _ = change(&exe, false);
        Ok(true)
    } else {
        let query = run_schtasks(&["/Query", "/TN", "flowGo"])?;
        if !query.status.success() {
            return Ok(false);
        }
        let out = run_schtasks(&["/Delete", "/TN", "flowGo", "/F"])?;
        if !out.status.success() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ));
        }
        Ok(true)
    }
}

/// Synchronize startup mode: ordinary HKCU Run vs elevated scheduled task.
pub fn set_startup_mode(autostart: bool, run_as_admin: bool) -> io::Result<bool> {
    if !autostart {
        let reg = set_startup(false)?;
        let task = set_elevated_startup(false).unwrap_or(false);
        return Ok(reg || task);
    }
    if run_as_admin {
        set_elevated_startup(true)
    } else {
        let _ = set_elevated_startup(false);
        set_startup(true)
    }
}

/// The installer has verified the installed payload, not its own temporary executable.
pub fn enable_installed_startup(program: &Path) -> io::Result<()> {
    if !super::fixed_path(program) || program.file_name().is_none_or(|n| n != "flowgo.exe") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    change(program, true).map(|_| ())
}

/// A first-run skip must not grant permissions from an old profile, or revoke
/// startup explicitly selected and already registered by the installer.
pub fn current_startup_registered() -> io::Result<bool> {
    let Some(key) = Key::open(RUN, false)? else {
        return Ok(false);
    };
    Ok(key.entry(NAME, &command(&std::env::current_exe()?)?)? == Entry::Matching)
}

/// Remove only the exact registered command on uninstall or failed preference save.
pub fn remove_installed_startup(program: &Path) -> io::Result<()> {
    let _ = set_elevated_startup(false);
    change(program, false).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exact_command_is_required_and_an_existing_value_is_never_adopted() -> io::Result<()> {
        let program = Path::new(r"D:\本地 样本\flowgo.exe");
        let expected = command(program)?;
        assert_eq!(
            String::from_utf16(&expected).unwrap(),
            "\"D:\\本地 样本\\flowgo.exe\" --background\0"
        );
        let n = (expected.len() * 2) as u32;
        let exact = compare(&expected, &expected, REG_SZ, n);
        assert_eq!(exact, Entry::Matching);
        assert!(should_change(exact, true).is_err());
        assert!(should_change(exact, false)?);
        assert!(should_change(Entry::Missing, true)?);
        assert!(!should_change(Entry::Missing, false)?);
        let mut extra = expected.clone();
        extra.extend([1, 0]);
        for entry in [
            compare(
                &expected,
                &command(Path::new(r"E:\本地 样本\flowgo.exe"))?,
                REG_SZ,
                n,
            ),
            compare(&expected, &extra, REG_SZ, n + 4),
            compare(&expected, &expected, REG_SZ, n - 2),
            compare(&expected, &expected, REG_SZ, n - 1),
            compare(&expected, &expected, 2, n),
        ] {
            assert_eq!(entry, Entry::Other);
            assert!(!should_change(entry, false)?);
            assert!(should_change(entry, true).is_err());
        }
        assert!(command(Path::new("relative.exe")).is_err());
        assert!(command(Path::new("D:\\test\".exe")).is_err());
        Ok(())
    }
}
