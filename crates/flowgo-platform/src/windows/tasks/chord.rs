//! One explicitly confirmed chord. Neither a queue nor a background macro.
//! Keep the original UIA element in its apartment and recheck on foreground return.
use super::{ProcessStamp, WindowKey, displayed, fixed_path, foreground, image, owner, stale};
use crate::windows::pipe::same_logon;
use std::{
    io,
    num::NonZeroIsize,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{System::Com::*, UI::Accessibility::*};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: u16,
}

impl Chord {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 48 || raw.chars().any(char::is_control) {
            return None;
        }
        let text = raw.to_ascii_uppercase();
        let mut parts = text.split('+').map(str::trim);
        let name = parts.next_back()?;
        let key = match name {
            "HOME" => VK_HOME,
            "END" => VK_END,
            "LEFT" => VK_LEFT,
            "RIGHT" => VK_RIGHT,
            "UP" => VK_UP,
            "DOWN" => VK_DOWN,
            "PAGEUP" => VK_PRIOR,
            "PAGEDOWN" => VK_NEXT,
            "INSERT" => VK_INSERT,
            "DELETE" => VK_DELETE,
            "BACKSPACE" => VK_BACK,
            "TAB" => VK_TAB,
            "SPACE" => VK_SPACE,
            _ if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() => {
                u16::from(name.as_bytes()[0])
            }
            _ => {
                let n = name.strip_prefix('F')?;
                if n.starts_with('0') || !n.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let n = n.parse::<u16>().ok()?;
                if !(1..=24).contains(&n) {
                    return None;
                }
                VK_F1 + n - 1
            }
        };
        let mut chord = Self {
            ctrl: false,
            alt: false,
            shift: false,
            key,
        };
        for modifier in parts {
            let flag = match modifier {
                "CTRL" => &mut chord.ctrl,
                "ALT" => &mut chord.alt,
                "SHIFT" => &mut chord.shift,
                _ => return None,
            };
            if std::mem::replace(flag, true) {
                return None;
            }
        }
        // No bare text, system switcher, window close or secure attention chords.
        if (!chord.ctrl
            && !chord.alt
            && !(VK_F1..=VK_F24).contains(&key)
            && !(chord.shift
                && matches!(
                    key,
                    VK_HOME
                        | VK_END
                        | VK_LEFT
                        | VK_RIGHT
                        | VK_UP
                        | VK_DOWN
                        | VK_PRIOR
                        | VK_NEXT
                        | VK_TAB
                )))
            || (chord.alt && matches!(key, VK_TAB | VK_F4 | VK_SPACE | VK_DELETE))
            || (chord.ctrl && key == VK_F4)
        {
            return None;
        }
        Some(chord)
    }

    fn events(self) -> Vec<INPUT> {
        let mut keys = Vec::with_capacity(4);
        if self.ctrl {
            keys.push(VK_CONTROL);
        }
        if self.alt {
            keys.push(VK_MENU);
        }
        if self.shift {
            keys.push(VK_SHIFT);
        }
        keys.push(self.key);
        keys.iter()
            .map(|k| (*k, 0))
            .chain(keys.iter().rev().map(|k| (*k, KEYEVENTF_KEYUP)))
            .map(|(key, flags)| {
                let extended = matches!(
                    key,
                    VK_HOME
                        | VK_END
                        | VK_LEFT
                        | VK_RIGHT
                        | VK_UP
                        | VK_DOWN
                        | VK_PRIOR
                        | VK_NEXT
                        | VK_INSERT
                        | VK_DELETE
                );
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: key,
                            dwFlags: flags | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 },
                            ..Default::default()
                        },
                    },
                }
            })
            .collect()
    }
}

fn focus(window: WindowKey) -> Option<NonZeroIsize> {
    if foreground() != Some(window) {
        return None;
    }
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let mut pid = 0;
    // SAFETY: all handles are borrowed, output buffers are local to this call.
    unsafe {
        if GetGUIThreadInfo(window.thread, &mut info) == 0
            || info.flags & !GUI_CARETBLINKING != 0
            || info.hwndActive != window.handle.get() as HWND
            || info.hwndFocus.is_null()
            || !info.hwndCapture.is_null()
            || GetWindowThreadProcessId(info.hwndFocus, &mut pid) != window.thread
            || pid != window.process.pid
            || IsWindowEnabled(info.hwndFocus) == 0
            || IsWindowVisible(info.hwndFocus) == 0
        {
            return None;
        }
    }
    NonZeroIsize::new(info.hwndFocus as isize)
}

pub struct ChordTarget {
    window: WindowKey,
    focused: NonZeroIsize,
    program: PathBuf,
    expires: Instant,
    verify: mpsc::SyncSender<()>,
    verified: mpsc::Receiver<()>,
}

const LIFETIME: Duration = Duration::from_secs(90);

fn remaining(deadline: Instant, now: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(now)
        .filter(|d| !d.is_zero())
}

const TIMEOUT: Duration = Duration::from_millis(220);
fn watch_element(
    window: WindowKey,
    expires: Instant,
    ready: mpsc::SyncSender<()>,
    request: mpsc::Receiver<()>,
    result: mpsc::SyncSender<()>,
) -> Option<()> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: the guard exists only for a successfully initialized apartment.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: all automation objects are owned by this thread. Never read text.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let original = automation.GetFocusedElement().ok()?;
        let valid = || -> Option<bool> {
            let current = automation.GetFocusedElement().ok()?;
            Some(
                foreground() == Some(window)
                    && current.CurrentProcessId().ok()? as u32 == window.process.pid
                    && current.CurrentIsEnabled().ok()?.as_bool()
                    && current.CurrentHasKeyboardFocus().ok()?.as_bool()
                    && !current.CurrentIsPassword().ok()?.as_bool()
                    && automation
                        .CompareElements(&original, &current)
                        .ok()?
                        .as_bool(),
            )
        };
        if !valid()? {
            return None;
        }
        ready.send(()).ok()?;
        // Acknowledge that the original apartment is still alive before activation.
        request
            .recv_timeout(remaining(expires, Instant::now())?)
            .ok()?;
        result.send(()).ok()?;
        request
            .recv_timeout(remaining(expires, Instant::now())?.min(TIMEOUT))
            .ok()?;
        if !valid()? {
            return None;
        }
        result.send(()).ok()
    }
}

impl ChordTarget {
    pub fn remember(allowed: impl Fn(&Path) -> bool) -> Option<Self> {
        let window = foreground()?;
        let focused = focus(window)?;
        let program = image(window.process.pid)?;
        let process = same_logon(window.process.pid).ok()?;
        if !fixed_path(&program)
            || !allowed(&program)
            || ProcessStamp::from_handle(process.as_raw_handle())? != window.process
        {
            return None;
        }
        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                ACTIVE.fetch_sub(1, Ordering::AcqRel);
            }
        }
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .ok()?;
        let permit = Permit;
        let expires = Instant::now() + LIFETIME;
        let (ready, started) = mpsc::sync_channel(1);
        let (verify, request) = mpsc::sync_channel(1);
        let (result, verified) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("flowgo-chord-owner".into())
            .spawn(move || {
                let _permit = permit;
                let _process = process;
                let _ = watch_element(window, expires, ready, request, result);
            })
            .ok()?;
        started.recv_timeout(TIMEOUT).ok()?;
        (focus(window) == Some(focused)).then_some(Self {
            window,
            focused,
            program,
            expires,
            verify,
            verified,
        })
    }
    pub fn expired(&self) -> bool {
        remaining(self.expires, Instant::now()).is_none()
    }
    fn check_worker(&self) -> io::Result<()> {
        let left = remaining(self.expires, Instant::now()).ok_or_else(stale)?;
        self.verify.try_send(()).map_err(|_| stale())?;
        self.verified
            .recv_timeout(TIMEOUT.min(left))
            .map_err(|_| stale())
    }
    pub fn program(&self) -> &Path {
        &self.program
    }
    pub fn send(
        self,
        launcher: NonZeroIsize,
        chord: Chord,
        allowed: impl Fn(&Path) -> bool,
    ) -> io::Result<()> {
        let key = self.window;
        let target = key.handle.get() as HWND;
        let program = image(key.process.pid).ok_or_else(stale)?;
        let process = same_logon(key.process.pid)?;
        if program != self.program
            || !allowed(&program)
            || ProcessStamp::from_handle(process.as_raw_handle()) != Some(key.process)
            || owner(target) != Some((key.process.pid, key.thread))
            || !displayed(target)
        {
            return Err(stale());
        }
        let events = chord.events();
        let idle = || {
            [
                VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON, VK_ESCAPE,
                chord.key,
            ]
            .iter()
            .all(|&k| {
                // SAFETY: query only the keys that could change or cancel this dispatch.
                unsafe { GetAsyncKeyState(i32::from(k)) >= 0 }
            })
        };
        self.check_worker()?;
        let mut pid = 0;
        let source = launcher.get() as HWND;
        // SAFETY: no focus forcing or retries. Only request ordinary activation
        // while the confirming flowGo window still owns the foreground.
        unsafe {
            if GetForegroundWindow() != source
                || GetWindowThreadProcessId(source, &mut pid) == 0
                || pid != std::process::id()
                || IsIconic(target) != 0
                || !idle()
                || self.expired()
                || SetForegroundWindow(target) == 0
            {
                return Err(stale());
            }
        }
        if focus(key) != Some(self.focused) {
            return Err(stale());
        }
        self.check_worker()?;
        if !idle() || focus(key) != Some(self.focused) {
            return Err(stale());
        }
        // SAFETY: a single bounded batch of keyboard events and their matching
        // releases. No worker can send late input after the confirmation expires.
        unsafe {
            if self.expired() || GetForegroundWindow() != target {
                return Err(stale());
            }
            let sent = SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<INPUT>() as i32,
            ) as usize;
            if sent != events.len() {
                // If only a prefix was accepted, release just its outstanding keys.
                let held = sent.min(events.len().saturating_sub(sent));
                if held > 0 {
                    let releases = &events[events.len() - held..];
                    SendInput(held as u32, releases.as_ptr(), size_of::<INPUT>() as i32);
                }
                return Err(io::Error::other("shortcut delivery incomplete"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_chord_is_balanced_and_navigation_uses_extended_keys() {
        for (label, keys) in [
            ("ctrl + Shift + k", vec![VK_CONTROL, VK_SHIFT, 0x4b]),
            ("F12", vec![VK_F12]),
            ("Alt+Left", vec![VK_MENU, VK_LEFT]),
        ] {
            let events = Chord::parse(label).unwrap().events();
            assert_eq!(events.len(), keys.len() * 2);
            for (i, k) in keys.into_iter().enumerate() {
                // SAFETY: every event was constructed above with its keyboard union field.
                let (down, up) = unsafe {
                    (
                        events[i].Anonymous.ki,
                        events[events.len() - 1 - i].Anonymous.ki,
                    )
                };
                assert_eq!((down.wVk, up.wVk), (k, k));
                assert_eq!(
                    down.dwFlags,
                    if k == VK_LEFT {
                        KEYEVENTF_EXTENDEDKEY
                    } else {
                        0
                    }
                );
                assert_eq!(up.dwFlags, down.dwFlags | KEYEVENTF_KEYUP);
            }
        }
    }
    #[test]
    fn deadline_is_exclusive_and_never_renews() {
        let now = Instant::now();
        let expires = now + LIFETIME;
        assert_eq!(remaining(expires, now), Some(Duration::from_secs(90)));
        assert_eq!(remaining(expires, expires), None);
        assert_eq!(remaining(expires, expires + TIMEOUT), None);
    }
    #[test]
    fn malformed_sequences_and_system_chords_are_rejected() {
        for raw in [
            "",
            "A",
            "Ctrl",
            "Shift+A",
            "Ctrl+A+B",
            "Ctrl++F",
            "ctrl+Ctrl+F",
            "Ctrl+F25",
            "F01",
            "Ctrl+X\nCtrl+V",
            "Alt+Tab",
            "Alt+F4",
            "Ctrl+Alt+Delete",
            "Win+R",
            "Shift+Delete",
        ] {
            assert!(Chord::parse(raw).is_none(), "{raw}");
        }
    }
}
