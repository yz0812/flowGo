//! Query .lnk properties without invoking the target or asking the shell to resolve it.
use std::{
    io,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{IShellLinkDataList, IShellLinkW, SLDF_RUNAS_USER, SLGP_RAWPATH, ShellLink},
    },
    core::{HSTRING, Interface},
};

#[derive(Clone, PartialEq, Eq)]
pub struct LinkInfo {
    pub program: PathBuf,
    pub arguments: String,
    pub working_dir: PathBuf,
    pub elevated: bool,
    pub show: i32,
}

pub(super) struct Apartment;
pub(super) fn apartment() -> io::Result<Option<Apartment>> {
    // SAFETY: initialize on this thread. The caller holds the guard longer than all interfaces.
    let status = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if status == RPC_E_CHANGED_MODE {
        return Ok(None);
    }
    status.ok().map_err(io::Error::other)?;
    Ok(Some(Apartment))
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balanced once for each successful CoInitializeEx, on this thread.
        unsafe { CoUninitialize() }
    }
}

fn with_link<T>(
    f: impl FnOnce(&IShellLinkW, &IPersistFile) -> windows::core::Result<T>,
) -> io::Result<T> {
    let _guard = apartment()?;
    // SAFETY: use the built-in Shell Link class, not a CLSID supplied by the file.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(io::Error::other)?;
    let file = link.cast::<IPersistFile>().map_err(io::Error::other)?;
    f(&link, &file).map_err(io::Error::other)
}

// Caller holds the verified local shortcut open. Do not resolve or launch it.
pub(super) fn icon_location(path: &Path) -> io::Result<(PathBuf, i32)> {
    use std::os::windows::ffi::OsStringExt;
    with_link(|link, file| {
        let mut buf = vec![0u16; 32768];
        let mut index = 0;
        // SAFETY: IPersistFile is read-only and the icon location buffer is writable.
        unsafe {
            file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
            link.GetIconLocation(&mut buf, &mut index)?;
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(0);
        Ok((std::ffi::OsString::from_wide(&buf[..end]).into(), index))
    })
}

pub fn read_link(path: &Path) -> io::Result<LinkInfo> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
        || path.to_string_lossy().contains('\0')
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let filename = HSTRING::from(path.as_os_str());
    with_link(|link, file| {
        let mut buf = vec![0_u16; 32768];
        let value = |s: &[u16]| -> windows::core::Result<String> {
            let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
            if end >= s.len() - 1 {
                return Err(windows::Win32::Foundation::E_INVALIDARG.into());
            }
            String::from_utf16(&s[..end])
                .map_err(|_| windows::Win32::Foundation::E_INVALIDARG.into())
        };
        // SAFETY: Load is read-only. Each getter receives a valid writable buffer.
        // GetPath permits a null WIN32_FIND_DATA when only the raw path is wanted.
        unsafe {
            file.Load(&filename, STGM_READ)?;
            link.GetPath(&mut buf, null_mut(), SLGP_RAWPATH.0 as u32)?;
            let program = PathBuf::from(value(&buf)?);
            buf.fill(0);
            link.GetArguments(&mut buf)?;
            let arguments = value(&buf)?;
            buf.fill(0);
            link.GetWorkingDirectory(&mut buf)?;
            let working_dir = PathBuf::from(value(&buf)?);
            let flags = link.cast::<IShellLinkDataList>()?.GetFlags()?;
            Ok(LinkInfo {
                program,
                arguments,
                working_dir,
                elevated: flags & SLDF_RUNAS_USER.0 as u32 != 0,
                show: link.GetShowCmd()?.0,
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_real_shell_link_without_launching_or_saving_it() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("flowgo-link-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("示例.lnk");
        let program = dir.join("无效程序.exe");
        std::fs::write(&program, b"fixture")?;
        let args = r#"--profile "本地 样例""#;
        with_link(|link, file| {
            // SAFETY: all strings live through the calls and Save creates a new test file.
            unsafe {
                link.SetPath(&HSTRING::from(program.as_os_str()))?;
                link.SetArguments(&HSTRING::from(args))?;
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
                file.Save(&HSTRING::from(path.as_os_str()), true)
            }
        })?;
        let before = std::fs::read(&path)?;
        let info = read_link(&path)?;
        assert_eq!(info.program, program);
        assert_eq!(info.working_dir, dir);
        assert_eq!(info.arguments, args);
        assert!(!info.elevated);
        assert_eq!(std::fs::read(&path)?, before);
        std::fs::remove_file(path)?;
        std::fs::remove_file(program)?;
        std::fs::remove_dir(dir)
    }
}
