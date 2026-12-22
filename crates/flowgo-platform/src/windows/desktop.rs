//! Native operations are scoped to the caller's desktop and process. Global hotkeys use
//! `RegisterHotKey` by default and only install a targeted `WH_KEYBOARD_LL` override hook
//! when explicitly enabled for a conflicting hotkey; no keystrokes are retained or logged.
use std::{
    cell::RefCell, io, mem::size_of, num::NonZeroIsize, ptr::null, ptr::null_mut, rc::Rc,
    sync::mpsc, thread, time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        MonitorFromWindow,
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
        WindowsAndMessaging::{
            CallNextHookEx, GetCursorPos, GetMessageW, GetWindowRect, GetWindowThreadProcessId,
            HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_INJECTED, MSG, PM_NOREMOVE,
            PeekMessageW, PostThreadMessageW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
            SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_HOTKEY, WM_KEYDOWN,
            WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

struct OverrideHook {
    hook: HHOOK,
    modifiers: u32,
    key: u32,
    pressed: bool,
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
#[derive(Debug, Clone, Copy)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
}

impl WorkArea {
    /// Query from the per-monitor-aware UI thread, not the key listener.
    pub fn at_cursor() -> io::Result<Self> {
        let (x, y) = cursor_position()?;
        // SAFETY: passes a plain value; the returned handle is borrowed.
        Self::of(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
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
