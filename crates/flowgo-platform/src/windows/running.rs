//! Collect executable paths of visible, unowned windows in this desktop only.
//! No captions, document names, command lines or process memory are requested.
use std::{collections::BTreeSet, ffi::OsString, io, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetShellWindow, GetWindow, GetWindowLongW,
        GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOOLWINDOW,
    },
};

unsafe extern "system" fn window(hwnd: HWND, state: LPARAM) -> i32 {
    // SAFETY: EnumWindows synchronously supplies a window and the caller's
    // exclusive collection. No reference survives the callback.
    unsafe {
        if IsWindowVisible(hwnd) != 0
            && hwnd != GetShellWindow()
            && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
        {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != 0 && pid != std::process::id() {
                let set = &mut *(state as *mut BTreeSet<u32>);
                set.insert(pid);
            }
        }
    }
    1
}

pub(super) fn image(pid: u32) -> Option<PathBuf> {
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: query-only handle closed on both success and failure, no handle inheritance.
    let ok = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok != 0
    };
    if !ok {
        return None;
    }
    Some(OsString::from_wide(path.get(..len as usize)?).into())
}

pub fn running_programs() -> io::Result<BTreeSet<PathBuf>> {
    let mut ids = BTreeSet::<u32>::new();
    // SAFETY: ids is valid for the entire synchronous enumeration.
    if unsafe { EnumWindows(Some(window), (&mut ids as *mut BTreeSet<u32>) as LPARAM) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ids
        .into_iter()
        .take(512)
        .filter_map(image)
        .filter(|p| {
            super::fixed_path(p)
                && p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && !p
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("ApplicationFrameHost.exe"))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_own_image_without_a_command_line() {
        assert_eq!(
            super::image(std::process::id()),
            std::env::current_exe().ok()
        );
    }
}
