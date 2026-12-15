//! Plain-text insertion into the exact Edit or RichEdit that owned focus at wake.
//! No simulated keys, temporary clipboard writes or attempts to force focus.
use super::{ProcessStamp, WindowKey, displayed, fixed_path, foreground, image, owner, stale};
use crate::windows::pipe::same_logon;
use std::{io, num::NonZeroIsize, os::windows::io::AsRawHandle, path::Path};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Controls::EM_REPLACESEL, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PasteTarget {
    window: WindowKey,
    edit: NonZeroIsize,
    selection: usize,
}

impl PasteTarget {
    fn check(key: WindowKey, allowed: impl Fn(&Path) -> bool) -> Option<Self> {
        let pid = key.process.pid;
        let process = same_logon(pid).ok()?;
        let path = image(pid)?;
        let parent = key.handle.get() as HWND;
        if !fixed_path(&path)
            || !allowed(&path)
            || owner(parent) != Some((pid, key.thread))
            || ProcessStamp::from_handle(process.as_raw_handle())? != key.process
            || !displayed(parent)
        {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut class = [0u16; 32];
        let mut edit_pid = 0;
        // SAFETY: each output is caller-owned and bounded. No control text is queried.
        unsafe {
            if GetGUIThreadInfo(key.thread, &mut info) == 0
                || info.hwndActive != parent
                || info.flags & !GUI_CARETBLINKING != 0
                || info.hwndFocus.is_null()
                || IsChild(parent, info.hwndFocus) == 0
                || GetWindowThreadProcessId(info.hwndFocus, &mut edit_pid) != key.thread
                || edit_pid != pid
                || IsWindowVisible(info.hwndFocus) == 0
                || IsWindowEnabled(info.hwndFocus) == 0
                || IsIconic(parent) != 0
                || GetWindowLongW(info.hwndFocus, GWL_STYLE) & (ES_PASSWORD | ES_READONLY) != 0
            {
                return None;
            }
            let n = GetClassNameW(info.hwndFocus, class.as_mut_ptr(), class.len() as i32);
            let class = String::from_utf16(&class[..n as usize])
                .ok()?
                .to_ascii_lowercase();
            if !matches!(
                class.as_str(),
                "edit" | "richedit20w" | "richedit50w" | "richeditd2dpt" | "richeditd2d"
            ) {
                return None;
            }
        }
        let mut selection = 0;
        // SAFETY: EM_GETSEL with null pointers returns offsets only, never text.
        if unsafe {
            SendMessageTimeoutW(
                info.hwndFocus,
                windows_sys::Win32::UI::Controls::EM_GETSEL,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                100,
                &mut selection,
            )
        } == 0
            || selection as u32 == u32::MAX
        {
            return None;
        }
        Some(Self {
            selection,
            window: key,
            edit: NonZeroIsize::new(info.hwndFocus as isize)?,
        })
    }
    pub fn remember(allowed: impl Fn(&Path) -> bool) -> Option<Self> {
        let key = foreground()?;
        let target = Self::check(key, allowed)?;
        (foreground() == Some(key)).then_some(target)
    }
    pub fn insert(
        &self,
        launcher: NonZeroIsize,
        text: &str,
        allowed: impl Fn(&Path) -> bool,
    ) -> io::Result<()> {
        if text.is_empty() || text.len() > 65536 || text.contains('\0') {
            return Err(stale());
        }
        let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
        self.send(launcher, allowed, EM_REPLACESEL, 1, data.as_ptr() as isize)
    }
    /// Only dispatch standard editor operations to the original validated control.
    pub fn edit_shortcut(
        &self,
        launcher: NonZeroIsize,
        shortcut: &str,
        allowed: impl Fn(&Path) -> bool,
    ) -> io::Result<()> {
        use windows_sys::Win32::UI::Controls::EM_SETSEL;
        let (message, end) = match shortcut {
            "Ctrl+A" => (EM_SETSEL, -1),
            "Ctrl+Home" => (EM_SETSEL, 0),
            "Ctrl+C" => (WM_COPY, 0),
            _ => return Err(stale()),
        };
        self.send(launcher, allowed, message, 0, end)
    }
    fn send(
        &self,
        launcher: NonZeroIsize,
        allowed: impl Fn(&Path) -> bool,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> io::Result<()> {
        if Self::check(self.window, allowed) != Some(*self) {
            return Err(stale());
        }
        // SAFETY: only the verified control receives a synchronous system message
        // (below WM_USER) with bounded parameters. No focus change or submit.
        unsafe {
            let hwnd = launcher.get() as HWND;
            let mut pid = 0;
            if GetForegroundWindow() != hwnd
                || GetWindowThreadProcessId(hwnd, &mut pid) == 0
                || pid != std::process::id()
            {
                return Err(stale());
            }
            if SendMessageTimeoutW(
                self.edit.get() as HWND,
                message,
                wparam,
                lparam,
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                180,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}
