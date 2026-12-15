//! Read one explicit selection without touching the clipboard or synthesizing keys.
use super::{WindowKey, fixed_path, foreground, image};
use crate::windows::pipe::same_logon;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows::Win32::{System::Com::*, UI::Accessibility::*};

pub fn selected_text(allowed: impl FnOnce(&Path) -> bool) -> Option<String> {
    let window = foreground()?;
    let pid = window.process.pid;
    let path = image(pid)?;
    if pid == std::process::id() || !fixed_path(&path) || !allowed(&path) {
        return None;
    }
    let process = same_logon(pid).ok()?;
    // A hung third-party provider must not block the desktop or accumulate workers.
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let guard = Guard;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("flowgo-selection".into())
        .spawn(move || {
            let _guard = guard;
            let _process = process;
            let _ = tx.send(read(window));
        })
        .ok()?;
    let text = rx.recv_timeout(Duration::from_millis(160)).ok()??;
    (foreground() == Some(window)).then_some(text)
}

fn read(window: WindowKey) -> Option<String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: this guard is constructed only after a successful initialization.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: COM interfaces remain on this MTA thread. Require a stable foreground
    // process, focus and password status before reading a bounded single selection.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _com = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let element = automation.GetFocusedElement().ok()?;
        let verified = || -> Option<bool> {
            Some(
                foreground() == Some(window)
                    && element.CurrentProcessId().ok()? as u32 == window.process.pid
                    && element.CurrentHasKeyboardFocus().ok()?.as_bool()
                    && !element.CurrentIsPassword().ok()?.as_bool()
                    && automation
                        .CompareElements(&element, &automation.GetFocusedElement().ok()?)
                        .ok()?
                        .as_bool(),
            )
        };
        if !verified()? {
            return None;
        }
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        if ranges.Length().ok()? != 1 || !verified()? {
            return None;
        }
        let text = ranges.GetElement(0).ok()?.GetText(4097).ok()?.to_string();
        (verified()?
            && !text.trim().is_empty()
            && text.encode_utf16().count() <= 4096
            && !text.contains('\0'))
        .then_some(text)
    }
}
