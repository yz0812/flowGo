//! Observe only the launcher's own UI-thread window. No key values are retained.
use std::{cell::Cell, num::NonZeroIsize};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::{
            GetCurrentInputMessageSource, IMDT_KEYBOARD, IMO_HARDWARE, INPUT_MESSAGE_SOURCE,
            KeyboardAndMouse::{GetFocus, VK_PACKET, VK_PROCESSKEY},
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardFrame {
    #[default]
    Interrupted,
    Idle,
    Direct(usize),
}

impl KeyboardFrame {
    fn key(self, keyboard: bool, repeat: bool) -> Self {
        match self {
            Self::Interrupted => Self::Interrupted,
            _ if !keyboard || repeat => Self::Interrupted,
            Self::Idle => Self::Direct(1),
            Self::Direct(n) => Self::Direct(n.saturating_add(1)),
        }
    }
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    static FRAME: Cell<KeyboardFrame> = const { Cell::new(KeyboardFrame::Interrupted) };
}

unsafe extern "system" fn observe(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if WINDOW.get() == hwnd {
        match msg {
            WM_KEYDOWN => {
                let mut source = INPUT_MESSAGE_SOURCE::default();
                // SAFETY: called synchronously while dispatching the keyboard message.
                let direct = unsafe { GetCurrentInputMessageSource(&mut source) } != 0
                    && source.deviceType == IMDT_KEYBOARD
                    && source.originId == IMO_HARDWARE
                    && !matches!(w as u16, VK_PROCESSKEY | VK_PACKET)
                    && l & 0xff0000 != 0;
                FRAME.set(
                    FRAME
                        .get()
                        .key(direct, l & (1 << 30) != 0 || l & 0xffff != 1),
                );
            }
            WM_KILLFOCUS
            | WM_POWERBROADCAST
            | WM_CANCELMODE
            | WM_SHOWWINDOW
            | WM_SYSKEYDOWN
            | WM_DEADCHAR
            | WM_SYSDEADCHAR
            | WM_IME_STARTCOMPOSITION
            | WM_IME_COMPOSITION
            | WM_IME_ENDCOMPOSITION
            | WM_IME_CHAR
            | WM_IME_KEYDOWN
            | WM_PASTE
            | WM_CUT
            | WM_UNDO
            | WM_SETTEXT
            | WM_UNICHAR
            | WM_LBUTTONDOWN
            | WM_RBUTTONDOWN
            | WM_MBUTTONDOWN => FRAME.set(KeyboardFrame::Interrupted),
            WM_NCDESTROY => {
                FRAME.set(KeyboardFrame::Interrupted);
                WINDOW.set(std::ptr::null_mut());
                // SAFETY: remove this exact callback on its owning thread.
                unsafe { RemoveWindowSubclass(hwnd, Some(observe), id) };
            }
            _ => {}
        }
    }
    // SAFETY: no borrowed callback state survives reentry. All messages are forwarded.
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

fn active(hwnd: HWND) -> bool {
    // SAFETY: query-only operations on the current thread's non-owning handle.
    unsafe {
        hwnd == GetForegroundWindow()
            && hwnd == GetFocus()
            && IsWindowVisible(hwnd) != 0
            && IsIconic(hwnd) == 0
    }
}

pub fn keyboard_frame(handle: NonZeroIsize) -> KeyboardFrame {
    let hwnd = handle.get() as HWND;
    if WINDOW.get() != hwnd {
        // SAFETY: the subclass API only accepts a window of this thread. It owns
        // no pointers or allocations and removes itself at WM_NCDESTROY.
        if !WINDOW.get().is_null() || unsafe { SetWindowSubclass(hwnd, Some(observe), 1, 0) } == 0 {
            return KeyboardFrame::Interrupted;
        }
        WINDOW.set(hwnd);
        FRAME.set(KeyboardFrame::Interrupted);
    }
    let frame = FRAME.replace(KeyboardFrame::Idle);
    if active(hwnd) {
        frame
    } else {
        KeyboardFrame::Interrupted
    }
}

/// Recheck after discovery and window enumeration, immediately before dispatch.
pub fn keyboard_current(handle: NonZeroIsize) -> bool {
    let hwnd = handle.get() as HWND;
    WINDOW.get() == hwnd && active(hwnd) && FRAME.get() == KeyboardFrame::Idle
        // SAFETY: high word reports input still in the UI thread's queue.
        && unsafe { GetQueueStatus(QS_KEY | QS_MOUSEBUTTON) } >> 16 == 0
}

#[cfg(test)]
mod tests {
    use super::KeyboardFrame::*;
    #[test]
    fn only_uninterrupted_direct_key_downs_are_counted() {
        assert_eq!(Idle.key(true, false).key(true, false), Direct(2));
        for frame in [Idle.key(false, false), Idle.key(true, true), Interrupted] {
            assert_eq!(frame.key(true, false), Interrupted);
        }
    }
}
