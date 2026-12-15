//! Optional gestures use only button states. No keystrokes are returned or suppressed.
use std::{
    io,
    mem::size_of,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::*,
    UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging::*},
};

pub fn cursor_position() -> Option<(i32, i32)> {
    point().map(|(p, _, _)| (p.x, p.y))
}
pub fn cursor_display() -> Option<String> {
    point().map(|(_, _, screen)| screen)
}
pub fn foreground_context() -> Option<(String, bool)> {
    let mut pid = 0;
    let mut rect = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: window and monitor are borrowed. Output buffers are stack values.
    unsafe {
        let w = GetForegroundWindow();
        if GetWindowThreadProcessId(w, &mut pid) == 0 {
            return None;
        }
        let path = super::running::image(pid)?;
        let ok = GetWindowRect(w, &mut rect) != 0
            && GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut info) != 0;
        let m = info.rcMonitor;
        Some((
            path.file_name()?.to_str()?.to_owned(),
            ok && rect.left <= m.left
                && rect.top <= m.top
                && rect.right >= m.right
                && rect.bottom >= m.bottom,
        ))
    }
}
fn blank(p: POINT) -> bool {
    use windows::{
        Win32::{System::Com::*, UI::Accessibility::*},
        core::Result,
    };
    let mut class = [0; 64];
    // SAFETY: only accept a desktop list in Explorer's shell. UIA verifies that
    // the hit is the list itself and not a list item or icon.
    unsafe {
        let window = WindowFromPoint(p);
        let mut pid = 0;
        let mut shell = 0;
        GetWindowThreadProcessId(window, &mut pid);
        GetWindowThreadProcessId(GetShellWindow(), &mut shell);
        if shell == 0 || shell != pid {
            return false;
        }
        let root = GetAncestor(window, GA_ROOT);
        let len = GetClassNameW(root, class.as_mut_ptr(), 64);
        if !matches!(
            String::from_utf16_lossy(&class[..len as usize]).as_str(),
            "Progman" | "WorkerW"
        ) {
            return false;
        }
        (|| -> Result<bool> {
            let u: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let element =
                u.ElementFromPoint(windows::Win32::Foundation::POINT { x: p.x, y: p.y })?;
            Ok(element.CurrentControlType()? == UIA_ListControlTypeId
                && element.CurrentProcessId()? as u32 == pid)
        })()
        .unwrap_or(false)
    }
}
fn point() -> Option<(POINT, u8, String)> {
    let mut p = POINT::default();
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: all output storage is valid for the duration of the synchronous calls.
    unsafe {
        if GetCursorPos(&mut p) == 0
            || GetMonitorInfoW(
                MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST),
                &mut info.monitorInfo,
            ) == 0
        {
            return None;
        }
        let m = info.monitorInfo.rcMonitor;
        let screen = String::from_utf16_lossy(
            &info.szDevice[..info.szDevice.iter().position(|&v| v == 0).unwrap_or(32)],
        );
        let outside = |x, y| MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_null();
        let x = (p.x == m.left && outside(p.x - 1, p.y))
            || (p.x == m.right - 1 && outside(p.x + 1, p.y));
        let y = (p.y == m.top && outside(p.x, p.y - 1))
            || (p.y == m.bottom - 1 && outside(p.x, p.y + 1));
        let zone = match (x, y) {
            (false, false) => 0,
            (true, false) => {
                if p.x == m.left {
                    1
                } else {
                    2
                }
            }
            (false, true) => {
                if p.y == m.top {
                    3
                } else {
                    4
                }
            }
            (true, true) => 5 + u8::from(p.x != m.left) + 2 * u8::from(p.y != m.top),
        };
        Some((p, zone, screen))
    }
}
fn down(key: i32) -> bool {
    // SAFETY: high bit indicates current physical state. Nothing is injected.
    unsafe { GetAsyncKeyState(key) < 0 }
}
pub struct Gestures(mpsc::Sender<()>);
impl Drop for Gestures {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}
impl Gestures {
    pub fn start(
        mask: [bool; 9],
        ms: u64,
        regions: std::collections::BTreeMap<String, u8>,
        dwell: u64,
        fire: impl Fn(usize, Option<(&str, u8)>) + Send + 'static,
    ) -> io::Result<Self> {
        let (stop, rx) = mpsc::channel();
        let delay = Duration::from_millis(ms.clamp(160, 1000));
        let dwell = if dwell == 0 {
            delay
        } else {
            Duration::from_millis(dwell.clamp(150, 2000))
        };
        thread::Builder::new()
            .name("flowgo-gestures".into())
            .spawn(move || {
                let _com = super::shortcut::apartment().ok();
                let mut held = [false; 7];
                let mut taps = [None; 3];
                let mut solo = None;
                let mut right = None;
                let mut click: Option<(Instant, POINT)> = None;
                let mut zone = (0, Instant::now(), false, String::new());
                let mut last = None;
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    rx.recv_timeout(Duration::from_millis(24))
                {
                    let now = Instant::now();
                    let mut send = |i, location: Option<(&str, u8)>| {
                        if last.is_none_or(|t| now.duration_since(t) >= delay) {
                            fire(i, location);
                            last = Some(now)
                        }
                    };
                    let state = [17, 16, 18, 4, 2, 5, 1].map(down);
                    if mask[..3].contains(&true) {
                        let modifiers = state[..3].iter().filter(|&&x| x).count();
                        if (modifiers > 0 || taps.iter().any(Option::is_some))
                            && (modifiers > 1
                                || (1..=254).any(|k| !matches!(k,16..=18|160..=165) && down(k)))
                        {
                            solo = None;
                            taps.fill(None);
                        } else {
                            for i in 0..3 {
                                if !mask[i] {
                                    continue;
                                }
                                if taps[i].is_some_and(|t| now.duration_since(t) > delay) {
                                    taps[i] = None
                                }
                                if state[i] && !held[i] {
                                    solo = Some(i);
                                    for (j, t) in taps.iter_mut().enumerate() {
                                        if j != i {
                                            *t = None
                                        }
                                    }
                                }
                                if !state[i] && held[i] && solo.take() == Some(i) {
                                    if taps[i].take().is_some() {
                                        send(i, None)
                                    } else {
                                        taps[i] = Some(now)
                                    }
                                }
                            }
                        }
                    }
                    for i in [3, 5] {
                        if mask[i] && state[i] && !held[i] {
                            send(i, None)
                        }
                    }
                    if mask[4..].contains(&true)
                        && let Some((p, z, display)) = point()
                    {
                        let close = |q: POINT| p.x.abs_diff(q.x) <= 4 && p.y.abs_diff(q.y) <= 4;
                        if mask[4] && state[4] && !held[4] {
                            right = Some((now, p))
                        }
                        if let Some((since, start)) = right {
                            if !state[4] || !close(start) {
                                right = None
                            } else if now.duration_since(since) >= delay {
                                send(4, None);
                                right = None
                            }
                        }
                        if z != zone.0 || display != zone.3 {
                            zone = (z, now, false, display)
                        }
                        let slot = if z > 4 { 7 } else { 6 };
                        if z > 0
                            && mask[slot]
                            && regions.get(&zone.3).is_none_or(|v| v & (1 << (z - 1)) != 0)
                            && !zone.2
                            && now.duration_since(zone.1) >= dwell
                        {
                            zone.2 = true;
                            if !state[3..].contains(&true) {
                                send(slot, Some((&zone.3, z - 1)))
                            }
                        }
                        if mask[8] && state[6] && !held[6] {
                            if !blank(p) {
                                click = None
                            } else if click
                                .is_some_and(|(t, q)| close(q) && now.duration_since(t) <= delay)
                            {
                                send(8, None);
                                click = None
                            } else {
                                click = Some((now, p))
                            }
                        }
                    }
                    held = state;
                }
            })?;
        Ok(Self(stop))
    }
}
