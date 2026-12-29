//! Native operations are scoped to the caller's desktop and process. Global hotkeys use
//! `RegisterHotKey` by default and only install a targeted `WH_KEYBOARD_LL` override hook
//! when explicitly enabled for a conflicting hotkey; no keystrokes are retained or logged.
use std::{
    cell::RefCell,
    io,
    mem::size_of,
    num::NonZeroIsize,
    ptr::{null, null_mut},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
            MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
            MonitorFromWindow,
        },
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        SystemInformation::GetTickCount,
        Threading::{GetCurrentProcess, GetCurrentThreadId},
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
            MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LCONTROL,
            VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
            VK_SHIFT, VK_SPACE,
        },
        Shell::{
            QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetClassNameW, GetCursorPos, GetDesktopWindow, GetForegroundWindow,
            GetMessageW, GetShellWindow, GetWindowRect, GetWindowThreadProcessId, HC_ACTION, HHOOK,
            IsIconic, IsWindowVisible, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_INJECTED,
            MONITORINFOF_PRIMARY, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
            SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, SetWindowsHookExW, UnhookWindowsHookEx,
            WH_KEYBOARD_LL, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

struct OverrideHook {
    hook: HHOOK,
    modifiers: u32,
    key: u32,
    pressed: bool,
    ignore_fullscreen: Arc<AtomicBool>,
    wake: Rc<dyn Fn()>,
}

thread_local! {
    static OVERRIDE_HOOK: RefCell<Option<OverrideHook>> = const { RefCell::new(None) };
}

fn is_modifier_vk(vk: u32) -> bool {
    matches!(
        vk as u16,
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

fn current_modifiers(flags: u32) -> u32 {
    let mut mods = 0u32;
    // SAFETY: read-only physical modifier state check; no keystrokes are stored or injected.
    unsafe {
        if GetAsyncKeyState(VK_MENU as i32) < 0 || (flags & LLKHF_ALTDOWN) != 0 {
            mods |= MOD_ALT;
        }
        if GetAsyncKeyState(VK_CONTROL as i32) < 0 {
            mods |= MOD_CONTROL;
        }
        if GetAsyncKeyState(VK_SHIFT as i32) < 0 {
            mods |= MOD_SHIFT;
        }
        if GetAsyncKeyState(VK_LWIN as i32) < 0 || GetAsyncKeyState(VK_RWIN as i32) < 0 {
            mods |= MOD_WIN;
        }
    }
    mods
}

unsafe extern "system" fn override_hook_proc(
    code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if code != HC_ACTION as i32 || l_param == 0 {
        // SAFETY: forward unhandled hook callbacks unchanged.
        return unsafe { CallNextHookEx(null_mut(), code, w_param, l_param) };
    }
    // SAFETY: Windows guarantees `l_param` points to a valid `KBDLLHOOKSTRUCT` for `HC_ACTION`.
    let kb = unsafe { &*(l_param as *const KBDLLHOOKSTRUCT) };
    if (kb.flags & LLKHF_INJECTED) != 0 {
        // SAFETY: forward injected input unchanged.
        return unsafe { CallNextHookEx(null_mut(), code, w_param, l_param) };
    }
    let msg = w_param as u32;
    if !matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP) {
        // SAFETY: forward non-key transition messages unchanged.
        return unsafe { CallNextHookEx(null_mut(), code, w_param, l_param) };
    }
    let mods = if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
        current_modifiers(kb.flags)
    } else {
        0
    };
    let (hook, suppress, wake) = OVERRIDE_HOOK.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else {
            return (null_mut(), false, None);
        };
        let hook = state.hook;
        if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
            if kb.vkCode == state.key && mods == state.modifiers {
                if !state.pressed
                    && state.ignore_fullscreen.load(Ordering::Relaxed)
                    && is_foreground_fullscreen()
                {
                    return (hook, false, None);
                }
                let fire = !state.pressed;
                state.pressed = true;
                return (hook, true, fire.then(|| state.wake.clone()));
            }
            if !is_modifier_vk(kb.vkCode) {
                state.pressed = false;
            }
        } else if kb.vkCode == state.key && state.pressed {
            state.pressed = false;
            return (hook, true, None);
        }
        (hook, false, None)
    });
    if let Some(wake) = wake {
        wake();
    }
    if suppress {
        return 1;
    }
    // SAFETY: `CallNextHookEx` completes the chain after releasing the thread-local borrow.
    unsafe { CallNextHookEx(hook, code, w_param, l_param) }
}

/// A registration and its blocking message pump. Receiving notifications never
/// requires a visible window; failed registration does not own the binding.
pub struct Hotkey {
    thread_id: u32,
    worker: Option<thread::JoinHandle<()>>,
}

impl Hotkey {
    pub fn alt_space(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        Self::register(MOD_ALT, VK_SPACE.into(), wake)
    }

    pub fn register(
        modifiers: u32,
        key: u32,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("launcher-hotkey".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: this thread creates and owns its queue; msg is writable for every call.
                unsafe {
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                    if RegisterHotKey(null_mut(), 1, modifiers | MOD_NOREPEAT, key) == 0 {
                        let _ = tx.send(Err(io::Error::last_os_error()));
                        return;
                    }
                    if tx.send(Ok(GetCurrentThreadId())).is_ok() {
                        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                            if msg.message == WM_HOTKEY && msg.wParam == 1 {
                                wake();
                            }
                        }
                    }
                    UnregisterHotKey(null_mut(), 1);
                }
            })?;
        match rx.recv().map_err(io::Error::other)? {
            Ok(thread_id) => Ok(Self {
                thread_id,
                worker: Some(worker),
            }),
            Err(e) => {
                let _ = worker.join();
                Err(e)
            }
        }
    }

    /// Targeted low-level override for a chord already registered by another app.
    pub fn register_override(
        modifiers: u32,
        key: u32,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        Self::register_override_with_fullscreen(
            modifiers,
            key,
            Arc::new(AtomicBool::new(false)),
            wake,
        )
    }

    /// Override hook that passes the chord through when a fullscreen app is foreground.
    pub fn register_override_with_fullscreen(
        modifiers: u32,
        key: u32,
        ignore_fullscreen: Arc<AtomicBool>,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("launcher-hotkey-override".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: this thread owns its queue, hook handle, and thread-local state.
                unsafe {
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                    let hook = SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(override_hook_proc),
                        GetModuleHandleW(null()),
                        0,
                    );
                    if hook.is_null() {
                        let _ = tx.send(Err(io::Error::last_os_error()));
                        return;
                    }
                    OVERRIDE_HOOK.replace(Some(OverrideHook {
                        hook,
                        modifiers,
                        key,
                        pressed: false,
                        ignore_fullscreen,
                        wake: Rc::new(wake),
                    }));
                    if tx.send(Ok(GetCurrentThreadId())).is_ok() {
                        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
                    }
                    OVERRIDE_HOOK.replace(None);
                    UnhookWindowsHookEx(hook);
                }
            })?;
        match rx.recv().map_err(io::Error::other)? {
            Ok(thread_id) => Ok(Self {
                thread_id,
                worker: Some(worker),
            }),
            Err(e) => {
                let _ = worker.join();
                Err(e)
            }
        }
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            // SAFETY: no pointers in the message. The queue exists before the id is published.
            if worker.is_finished()
                || unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } != 0
            {
                let _ = worker.join();
            }
        }
    }
}

/// Physical coordinates; origin may be negative. Work area already excludes the taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub device_name: String,
    pub primary: bool,
    pub work_area: WorkArea,
    pub width: i32,
    pub height: i32,
}

unsafe extern "system" fn enum_monitor_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> i32 {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        szDevice: [0; 32],
    };
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    // SAFETY: `EnumDisplayMonitors` is synchronous and `data` uniquely borrows the caller's Vec.
    unsafe {
        if GetMonitorInfoW(monitor, (&raw mut info.monitorInfo)) != 0 {
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) < 0
                || dpi_x == 0
                || dpi_y == 0
            {
                dpi_x = 96;
            }
            let len = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let device_name = String::from_utf16_lossy(&info.szDevice[..len]);
            let r = info.monitorInfo.rcWork;
            let full = info.monitorInfo.rcMonitor;
            let list = &mut *(data as *mut Vec<MonitorInfo>);
            list.push(MonitorInfo {
                device_name,
                primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
                work_area: WorkArea {
                    left: r.left,
                    top: r.top,
                    width: r.right - r.left,
                    height: r.bottom - r.top,
                    dpi: dpi_x,
                },
                width: full.right - full.left,
                height: full.bottom - full.top,
            });
        }
    }
    1
}

/// Enumerate connected displays sorted with the primary display first, then left-to-right.
pub fn monitors() -> Vec<MonitorInfo> {
    let mut list: Vec<MonitorInfo> = Vec::new();
    // SAFETY: `list` stays pinned on the stack for the synchronous enumeration.
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_monitor_proc),
            (&raw mut list) as LPARAM,
        );
    }
    list.sort_by(|a, b| {
        (!a.primary, a.work_area.left, a.work_area.top, &a.device_name).cmp(&(
            !b.primary,
            b.work_area.left,
            b.work_area.top,
            &b.device_name,
        ))
    });
    list
}

impl WorkArea {
    /// Query from the per-monitor-aware UI thread, not the key listener.
    pub fn at_cursor() -> io::Result<Self> {
        let (x, y) = cursor_position()?;
        // SAFETY: passes a plain value; the returned handle is borrowed.
        Self::of(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
    }

    /// Primary display work area.
    pub fn primary() -> io::Result<Self> {
        if let Some(m) = monitors().into_iter().find(|m| m.primary) {
            return Ok(m.work_area);
        }
        // SAFETY: passes a plain value; the returned handle is borrowed.
        Self::of(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
    }

    /// Display containing the current foreground window, excluding flowGo itself.
    pub fn at_foreground() -> io::Result<Self> {
        // SAFETY: read-only foreground window query.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut pid = 0u32;
        // SAFETY: `pid` is valid stack storage; `hwnd` is validated by Win32.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid == 0 || pid == std::process::id() {
            return Err(io::ErrorKind::NotFound.into());
        }
        // SAFETY: Win32 validates the opaque window handle.
        Self::of(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
    }

    /// Display matching a Windows device name (e.g. `\\.\DISPLAY1`).
    pub fn by_device(device_name: &str) -> Option<Self> {
        if device_name.is_empty() {
            return None;
        }
        monitors()
            .into_iter()
            .find(|m| m.device_name.eq_ignore_ascii_case(device_name))
            .map(|m| m.work_area)
    }

    /// Display whose work area contains the given physical point.
    pub fn at_point(x: i32, y: i32) -> Option<Self> {
        monitors().into_iter().find_map(|m| {
            let a = m.work_area;
            (x >= a.left && x < a.left + a.width && y >= a.top && y < a.top + a.height)
                .then_some(a)
        })
    }

    /// The display showing most of the window.
    pub fn of_window(id: NonZeroIsize) -> io::Result<Self> {
        // SAFETY: Win32 validates the opaque window handle.
        Self::of(unsafe { MonitorFromWindow(id.get() as HWND, MONITOR_DEFAULTTONEAREST) })
    }

    fn of(monitor: HMONITOR) -> io::Result<Self> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut x, mut y) = (0, 0);
        // SAFETY: all outputs are valid stack storage; monitor handle is borrowed.
        unsafe {
            if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
                return Err(io::Error::last_os_error());
            }
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) < 0 || x == 0 || y == 0
            {
                return Err(io::Error::other("显示器缩放不可用"));
            }
        }
        let r = info.rcWork;
        Ok(Self {
            left: r.left,
            top: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
            dpi: x,
        })
    }
}

/// Returns true when a third-party foreground window is running in fullscreen or
/// presentation mode. Never treats the desktop shell or flowGo itself as fullscreen.
pub fn is_foreground_fullscreen() -> bool {
    // SAFETY: read-only Win32 queries on the current session's foreground window.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if n > 0 {
            let name = String::from_utf16_lossy(&class[..n as usize]);
            if matches!(
                name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) == 0
            && cloaked != 0
        {
            return false;
        }
        let mut state = 0i32;
        if SHQueryUserNotificationState(&mut state) == 0
            && matches!(state, QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
        {
            return true;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut mi) == 0 {
            return false;
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(hwnd, &mut rect) == 0
        {
            return false;
        }
        let full = mi.rcMonitor;
        rect.left <= full.left
            && rect.top <= full.top
            && rect.right >= full.right
            && rect.bottom >= full.bottom
    }
}

/// Cursor position in physical desktop coordinates.
pub fn cursor_position() -> io::Result<(i32, i32)> {
    let mut pos = POINT::default();
    // SAFETY: the output is valid stack storage.
    if unsafe { GetCursorPos(&mut pos) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((pos.x, pos.y))
}

/// Physical left, top, width and height of a window.
pub fn window_bounds(id: NonZeroIsize) -> io::Result<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    // SAFETY: Win32 validates the opaque handle; the output is valid stack storage.
    if unsafe { GetWindowRect(id.get() as HWND, &mut r) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// Only reposition a window owned by the calling UI thread. The borrowed native
/// handle is never cached. Do not change activation or steal focus to position it.
pub fn place_window(id: NonZeroIsize, x: i32, y: i32, width: i32, height: i32) -> io::Result<()> {
    let hwnd = id.get() as HWND;
    // SAFETY: Win32 validates the opaque handle. No pointer is dereferenced by Rust.
    unsafe {
        if width <= 0
            || height <= 0
            || GetWindowThreadProcessId(hwnd, null_mut()) != GetCurrentThreadId()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "无效的本线程窗口或尺寸",
            ));
        }
        if SetWindowPos(
            hwnd,
            null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Returns (working set, private committed bytes). The former includes shared pages.
pub fn process_memory() -> io::Result<(usize, usize)> {
    let mut data = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: extended struct begins with the base layout, size is the actual buffer length.
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut data).cast(), size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((data.WorkingSetSize, data.PrivateUsage))
}

/// Returns elapsed time since the last keyboard or mouse input in the current session.
pub fn idle_duration() -> Option<Duration> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: read-only Win32 query with properly sized output struct.
    if unsafe { GetLastInputInfo(&raw mut info) } == 0 {
        return None;
    }
    // SAFETY: read-only monotonic millisecond tick count; wrapping_sub handles 49.7-day wraparound.
    let elapsed_ms = unsafe { GetTickCount() }.wrapping_sub(info.dwTime);
    Some(Duration::from_millis(u64::from(elapsed_ms)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_CONTROL, MOD_SHIFT, VK_F20, VK_F24};

    #[test]
    fn conflict_keeps_first_registration_until_dropped() {
        let register = || Hotkey::register(MOD_ALT | MOD_CONTROL | MOD_SHIFT, VK_F24.into(), || {});
        let guard = register().unwrap();
        assert!(register().is_err());
        drop(guard);
        drop(register().unwrap());
    }

    #[test]
    fn override_hook_installs_and_unhooks_cleanly_while_hotkey_is_occupied() {
        let occupied = Hotkey::register(MOD_ALT | MOD_CONTROL | MOD_SHIFT, VK_F20.into(), || {})
            .expect("standard registration should succeed");
        assert!(Hotkey::register(MOD_ALT | MOD_CONTROL | MOD_SHIFT, VK_F20.into(), || {}).is_err());
        let override_hook =
            Hotkey::register_override(MOD_ALT | MOD_CONTROL | MOD_SHIFT, VK_F20.into(), || {})
                .expect("override hook should install while hotkey is occupied");
        drop(override_hook);
        drop(occupied);
    }
}
