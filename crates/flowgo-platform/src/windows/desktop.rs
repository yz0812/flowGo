//! Native operations are scoped to the caller's desktop and process. No keyboard hooks.
use std::{io, mem::size_of, num::NonZeroIsize, ptr::null_mut, sync::mpsc, thread};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetCurrentProcess, GetCurrentThreadId},
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SPACE,
        },
        WindowsAndMessaging::{
            GetCursorPos, GetMessageW, GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW,
            PostThreadMessageW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WM_HOTKEY, WM_QUIT,
        },
    },
};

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
        let mut pos = POINT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut x, mut y) = (0, 0);
        // SAFETY: all outputs are valid stack storage; monitor handle is borrowed.
        unsafe {
            if GetCursorPos(&mut pos) == 0 {
                return Err(io::Error::last_os_error());
            }
            let monitor = MonitorFromPoint(pos, MONITOR_DEFAULTTONEAREST);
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_CONTROL, MOD_SHIFT, VK_F24};

    #[test]
    fn conflict_keeps_first_registration_until_dropped() {
        let register = || Hotkey::register(MOD_ALT | MOD_CONTROL | MOD_SHIFT, VK_F24.into(), || {});
        let guard = register().unwrap();
        assert!(register().is_err());
        drop(guard);
        drop(register().unwrap());
    }
}
