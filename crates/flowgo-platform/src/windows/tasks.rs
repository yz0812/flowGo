//! Explicit, per-program operations for the launcher. No window data is serialized.
mod admin;
mod chord;
pub use chord::{Chord, ChordTarget};
mod paste;
mod selection;
pub use selection::selected_text;
mod search;
pub use admin::{elevate_program, relaunch_elevated};
pub use paste::PasteTarget;
pub use search::{SearchWindow, WindowResults, launcher_windows, searchable_windows};

use super::{
    directory_identity, fixed_path,
    running::image,
    shell::{file_info, identity_from_info},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    num::NonZeroIsize,
    os::windows::fs::OpenOptionsExt,
    os::windows::io::AsRawHandle,
    path::Path,
    process::{Child, Command},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL,
            MONITORINFO, MonitorFromWindow,
        },
    },
    Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ},
    System::Threading::{
        GetProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetShellWindow, GetWindow,
        GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        MONITORINFOF_PRIMARY, PostMessageW, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE,
        SW_SHOWNORMAL, SetForegroundWindow, ShowWindowAsync, WM_CLOSE, WS_EX_TOOLWINDOW,
    },
};

/// Make one ordinary activation request for a visible window on the calling
/// UI thread. A negative result means it has not been shown yet.
pub fn activate_own_window(handle: std::num::NonZeroIsize) -> bool {
    let hwnd = handle.get() as HWND;
    let mut pid = 0;
    // SAFETY: check thread and process before operating on the borrowed HWND.
    unsafe {
        if GetWindowThreadProcessId(hwnd, &mut pid)
            != windows_sys::Win32::System::Threading::GetCurrentThreadId()
            || pid != std::process::id()
        {
            return true;
        }
        if IsWindowVisible(hwnd) == 0 {
            return false;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        if GetForegroundWindow() != hwnd {
            SetForegroundWindow(hwnd);
        }
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProcessStamp {
    pid: u32,
    born: u64,
}
impl ProcessStamp {
    fn from_handle(handle: HANDLE) -> Option<Self> {
        let mut times = [FILETIME::default(); 4];
        let [created, exit, kernel, user] = &mut times;
        // SAFETY: caller keeps a valid query handle alive. Each time has distinct storage.
        unsafe {
            let pid = GetProcessId(handle);
            if pid == 0 || GetProcessTimes(handle, created, exit, kernel, user) == 0 {
                return None;
            }
            Some(Self {
                pid,
                born: ticks(*created),
            })
        }
    }
    fn of_child(child: &Child) -> Option<Self> {
        Self::from_handle(child.as_raw_handle())
    }
    fn query(pid: u32) -> Option<Self> {
        // SAFETY: no inheritance, read-only query rights, handle closed on all paths.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let result = Self::from_handle(h);
            CloseHandle(h);
            result
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WindowKey {
    handle: NonZeroIsize,
    thread: u32,
    pub process: ProcessStamp,
}

#[derive(Clone)]
pub struct ProgramWindow {
    pub key: WindowKey,
    pub title: String,
    pub screen: Option<u32>,
    pub minimized: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShowState {
    Default,
    Minimized,
    Maximized,
}
impl ShowState {
    fn flag(self) -> i32 {
        match self {
            Self::Default => SW_SHOWNORMAL,
            Self::Minimized => SW_SHOWMINNOACTIVE,
            Self::Maximized => SW_SHOWMAXIMIZED,
        }
    }
}

fn stale() -> io::Error {
    io::ErrorKind::NotFound.into()
}
fn owner(hwnd: HWND) -> Option<(u32, u32)> {
    let mut pid = 0;
    // SAFETY: borrowed window handle and writable process id. A closed window returns zero.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, &mut pid);
        if thread == 0
            || pid == 0
            || pid == std::process::id()
            || IsWindowVisible(hwnd) == 0
            || hwnd == GetShellWindow()
            || !GetWindow(hwnd, GW_OWNER).is_null()
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        {
            return None;
        }
        Some((pid, thread))
    }
}

fn displayed(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: DWMWA_CLOAKED returns one DWORD. If unavailable, require a new choice.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked == 0
    }
}

pub fn foreground() -> Option<WindowKey> {
    // SAFETY: the foreground handle is borrowed and validated below.
    let hwnd = unsafe { GetForegroundWindow() };
    let (pid, thread) = owner(hwnd)?;
    Some(WindowKey {
        handle: NonZeroIsize::new(hwnd as isize)?,
        thread,
        process: ProcessStamp::query(pid)?,
    })
}

// Device names can have large gaps after docking or remote sessions.
// Give the active displays compact labels, primary first, then by desktop position.
type Monitors = Vec<(bool, i32, i32, HMONITOR)>;
unsafe extern "system" fn monitor_info(
    monitor: HMONITOR,
    _dc: HDC,
    _area: *mut RECT,
    data: LPARAM,
) -> i32 {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: monitors() keeps this vector exclusively available for the synchronous call.
    unsafe {
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let list = &mut *(data as *mut Monitors);
            list.push((
                info.dwFlags & MONITORINFOF_PRIMARY == 0,
                info.rcMonitor.left,
                info.rcMonitor.top,
                monitor,
            ));
        }
    }
    1
}
fn monitors() -> Monitors {
    let mut output = Monitors::new();
    // SAFETY: null DC/clip requests all displays. No handles are retained after listing windows.
    if unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(monitor_info),
            (&mut output as *mut Monitors) as LPARAM,
        )
    } == 0
    {
        output.clear();
    }
    output.sort_unstable();
    output
}
fn screen(hwnd: HWND, monitors: &Monitors) -> Option<u32> {
    // SAFETY: borrowed HWND, no handle ownership transfer.
    let current = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    monitors
        .iter()
        .position(|m| m.3 == current)
        .map(|i| i as u32 + 1)
}
fn title(hwnd: HWND) -> io::Result<String> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: maximum length includes space for the terminating zero.
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
        if n + 1 < buf.len() {
            return String::from_utf16(&buf[..n]).map_err(|_| stale());
        }
        // A truncated prefix cannot identify the window at confirmation time.
        if buf.len() >= 32768 {
            return Err(stale());
        }
        buf.resize(buf.len() * 2, 0);
    }
}
struct Candidates {
    pid: Option<u32>,
    windows: Vec<(NonZeroIsize, u32, u32)>,
}
unsafe extern "system" fn gather(hwnd: HWND, state: LPARAM) -> i32 {
    // SAFETY: EnumWindows is synchronous. Only this callback borrows the caller's list.
    let targets = unsafe { &mut *(state as *mut Candidates) };
    if let Some((pid, thread)) = owner(hwnd)
        && targets.pid.is_none_or(|wanted| wanted == pid)
        && let Some(handle) = NonZeroIsize::new(hwnd as isize)
    {
        targets.windows.push((handle, pid, thread));
    }
    1
}
fn handles(pid: Option<u32>) -> io::Result<Vec<(NonZeroIsize, u32, u32)>> {
    let mut data = Candidates {
        pid,
        windows: vec![],
    };
    // SAFETY: data remains live and immobile until all callbacks complete.
    if unsafe { EnumWindows(Some(gather), (&mut data as *mut Candidates) as LPARAM) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(data.windows)
}
fn ticks(t: FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}
struct Program<'a> {
    path: &'a Path,
    _file: File,
    changed: u64,
}
impl<'a> Program<'a> {
    fn check(program: &'a Path, id: &str) -> io::Result<Self> {
        if !id.starts_with("app:")
            || !fixed_path(program)
            || !program
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        directory_identity(program.parent().ok_or_else(stale)?)?;
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(program)?;
        let info = file_info(&file)?;
        if info.dwFileAttributes & (0x400 | 0x10) != 0 || identity_from_info(info, false)? != id {
            return Err(stale());
        }
        let changed = ticks(info.ftCreationTime).max(ticks(info.ftLastWriteTime));
        Ok(Self {
            path: program,
            _file: file,
            changed,
        })
    }
    fn matching_process(&self, pid: u32) -> Option<ProcessStamp> {
        let stamp = ProcessStamp::query(pid)?;
        // Never associate a process that predates the current program file.
        (stamp.born >= self.changed
            && image(pid)?
                .as_os_str()
                .eq_ignore_ascii_case(self.path.as_os_str()))
        .then_some(stamp)
    }
}
/// Keep the checked executable open without write/delete sharing until the
/// system has accepted this launch, including when the command has a custom cwd.
pub fn spawn_program(
    mut command: Command,
    id: &str,
    state: ShowState,
) -> io::Result<Option<ProcessStamp>> {
    let program = command.get_program().to_owned();
    let _verified = Program::check(Path::new(&program), id)?;
    let child = command.spawn()?;
    let stamp = ProcessStamp::of_child(&child);
    if let Some(process) = stamp {
        process.request_state(state);
    }
    Ok(stamp)
}

pub fn list(program: &Path, id: &str) -> io::Result<Vec<ProgramWindow>> {
    let program = Program::check(program, id)?;
    let mut processes = BTreeMap::new();
    let mut windows = vec![];
    let mut displays = None;
    for (handle, pid, thread) in handles(None)? {
        let Some(process) = *processes
            .entry(pid)
            .or_insert_with(|| program.matching_process(pid))
        else {
            continue;
        };
        let hwnd = handle.get() as HWND;
        if !displayed(hwnd)
            || owner(hwnd) != Some((pid, thread))
            || ProcessStamp::query(pid) != Some(process)
        {
            continue;
        }
        // SAFETY: IsIconic reads status only. This HWND was just checked against its owner.
        let minimized = unsafe { IsIconic(hwnd) != 0 };
        windows.push(ProgramWindow {
            key: WindowKey {
                handle,
                thread,
                process,
            },
            title: title(hwnd)?,
            screen: screen(hwnd, displays.get_or_insert_with(monitors)),
            minimized,
        });
    }
    Ok(windows)
}
impl ProgramWindow {
    fn checked(&self, program: &Program<'_>) -> io::Result<HWND> {
        let key = self.key;
        let hwnd = key.handle.get() as HWND;
        if owner(hwnd) != Some((key.process.pid, key.thread))
            || !displayed(hwnd)
            || program.matching_process(key.process.pid) != Some(key.process)
            || ProcessStamp::query(key.process.pid) != Some(key.process)
            || title(hwnd)? != self.title
        {
            return Err(stale());
        }
        Ok(hwnd)
    }
    pub fn show_as(&self, path: &Path, id: &str, state: ShowState) -> io::Result<()> {
        let program = Program::check(path, id)?;
        let hwnd = self.checked(&program)?;
        // SAFETY: checked the currently selected window, owner, process and title.
        if unsafe { ShowWindowAsync(hwnd, state.flag()) } == 0 {
            return Err(stale());
        }
        Ok(())
    }
    pub fn set_topmost(&self, path: &Path, id: &str, on: bool) -> io::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SetWindowPos,
        };
        let program = Program::check(path, id)?;
        let hwnd = self.checked(&program)?;
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: Revalidated this specific window's owner, process, title and program.
        // Change only the z-order, without activation or waiting for the owner thread.
        if unsafe {
            SetWindowPos(
                hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    pub fn arrange(&self, path: &Path, id: &str, display: u32, right: bool) -> io::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        };
        let program = Program::check(path, id)?;
        let hwnd = self.checked(&program)?;
        let screens = monitors();
        let monitor = screens
            .get(display.saturating_sub(1) as usize)
            .or_else(|| screens.first())
            .ok_or_else(stale)?
            .3;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: checked process identity and current monitor handles. Never force focus.
        unsafe {
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return Err(stale());
            }
            let r = info.rcWork;
            let w = (r.right - r.left) / 2;
            ShowWindowAsync(hwnd, SW_RESTORE);
            if SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                r.left + if right { w } else { 0 },
                r.top,
                w,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
    pub fn activate(&self, program: &Path, id: &str) -> io::Result<()> {
        let program = Program::check(program, id)?;
        let hwnd = self.checked(&program)?;
        // SAFETY: only request a normal foreground change. Windows may reject it.
        unsafe {
            if IsIconic(hwnd) != 0 && ShowWindowAsync(hwnd, SW_RESTORE) == 0 {
                return Err(io::Error::last_os_error());
            }
            if SetForegroundWindow(hwnd) == 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        Ok(())
    }
    pub fn request_close(&self, program: &Path, id: &str) -> io::Result<()> {
        let program = Program::check(program, id)?;
        let hwnd = self.checked(&program)?;
        // SAFETY: WM_CLOSE has no pointer arguments. The owner retains its normal save/cancel UI.
        if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl ProcessStamp {
    /// Command preserves the caller's environment. Adjust only a new top-level
    /// window belonging to this exact child, never a single-instance peer.
    fn request_state(self, state: ShowState) {
        if state == ShowState::Default {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("flowgo-window".into())
            .spawn(move || {
                for _ in 0..40 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if Self::query(self.pid) != Some(self) {
                        break;
                    }
                    let Ok(windows) = handles(Some(self.pid)) else {
                        break;
                    };
                    for (handle, pid, thread) in windows {
                        let hwnd = handle.get() as HWND;
                        if displayed(hwnd)
                            && owner(hwnd) == Some((pid, thread))
                            && Self::query(pid) == Some(self)
                        {
                            // SAFETY: validated child window. This is only a display request.
                            unsafe {
                                ShowWindowAsync(hwnd, state.flag());
                            }
                            return;
                        }
                    }
                }
            });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_changed_program_and_never_lists_own_windows() -> io::Result<()> {
        let exe = std::env::current_exe()?;
        let id = super::super::file_identity(&exe)?;
        assert!(list(&exe, "app:other").is_err());
        assert!(spawn_program(Command::new(&exe), "app:other", ShowState::Default).is_err());
        assert!(list(Path::new("file.exe"), &id).is_err());
        assert!(
            list(&exe, &id)?
                .iter()
                .all(|w| w.key.process.pid != std::process::id())
        );
        let mut program = Program::check(&exe, &id)?;
        let pid = std::process::id();
        let stamp = ProcessStamp::query(pid).unwrap();
        assert!(program.matching_process(pid) == Some(stamp));
        program.changed = stamp.born + 1;
        assert!(program.matching_process(pid).is_none());
        Ok(())
    }
}
