//! Win32 notification area and a bounded, wake-only message for a second launch.
use std::{
    cell::RefCell,
    io,
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW,
            Threading::GetCurrentThreadId,
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
                NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const CALLBACK: u32 = WM_APP + 50;
const BALLOON: u32 = WM_APP + 51;
const SET_VISIBLE: u32 = WM_APP + 52;
const SHOW_MENU: u32 = WM_APP + 53;
const CLASS: *const u16 = w!("flowGo.Desktop.1");
const LIMIT: usize = 4096;
#[derive(Debug, PartialEq, Eq)]
pub enum DesktopEvent {
    Toggle,
    Wake,
    Clipboard,
    VisualSettings,
    WorkArea,
    Settings,
    Version,
    Show(String),
    Files(String),
    Pause(bool),
    Quit,
}

struct Handler {
    labels: fn(bool) -> [&'static str; 5],
    request_key: String,
    wake: Box<dyn Fn(DesktopEvent)>,
    restore: u32,
    paused: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    menu_open: Arc<AtomicBool>,
    icon_added: bool,
    balloon: Arc<Mutex<Option<(String, String)>>>,
}
thread_local! {static HANDLER:RefCell<Option<Handler>>=const{RefCell::new(None)};}

struct MenuGuard(Arc<AtomicBool>);
impl Drop for MenuGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct Tray {
    thread_id: u32,
    worker: Option<thread::JoinHandle<()>>,
    pub available: bool,
    pub endpoint: usize,
    listening: bool,
    paused: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    menu_open: Arc<AtomicBool>,
    balloon: Arc<Mutex<Option<(String, String)>>>,
}

fn write_utf16_trunc(dst: &mut [u16], text: &str) {
    if dst.is_empty() {
        return;
    }
    let limit = dst.len() - 1;
    let mut written = 0;
    let mut buf = [0u16; 2];
    for ch in text.chars() {
        let encoded = ch.encode_utf16(&mut buf);
        if written + encoded.len() > limit {
            break;
        }
        dst[written..written + encoded.len()].copy_from_slice(encoded);
        written += encoded.len();
    }
    dst[written] = 0;
}

fn show_info_balloon(hwnd: HWND, title: &str, body: &str) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    write_utf16_trunc(&mut data.szInfoTitle, title);
    write_utf16_trunc(&mut data.szInfo, body);
    // SAFETY: the non-owning window handle and initialized struct stay live for the call.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
}
fn notify(hwnd: HWND, op: u32) -> bool {
    // SAFETY: the non-owning window handle and shared icon remain alive for the whole call.
    unsafe {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: CALLBACK,
            hIcon: LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1)),
            ..Default::default()
        };
        for (dst, c) in data.szTip.iter_mut().zip("flowGo".encode_utf16()) {
            *dst = c;
        }
        Shell_NotifyIconW(op, &data) != 0
    }
}
fn post(event: DesktopEvent) {
    HANDLER.with_borrow(|handler| {
        if let Some(h) = handler {
            (h.wake)(event)
        }
    });
}
fn menu(hwnd: HWND) {
    let Some((labels, paused, menu_open)) = HANDLER.with_borrow(|s| {
        s.as_ref().map(|h| {
            let paused = h.paused.load(Ordering::Relaxed);
            ((h.labels)(paused), paused, h.menu_open.clone())
        })
    }) else {
        return;
    };
    menu_open.store(true, Ordering::Release);
    let _guard = MenuGuard(menu_open);
    // SAFETY: HWND belongs to this thread. TrackPopupMenu finishes before the owned menu is freed.
    let result = unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for (id, title) in [1, 5, 2, 3, 4].into_iter().zip(labels) {
            let label: Vec<u16> = title.encode_utf16().chain([0]).collect();
            AppendMenuW(menu, MF_STRING, id, label.as_ptr());
        }
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        picked
    };
    match result {
        1 => post(DesktopEvent::Wake),
        2 => post(DesktopEvent::Settings),
        // The desktop acknowledges only after releasing or reacquiring the binding.
        3 => post(DesktopEvent::Pause(!paused)),
        4 => post(DesktopEvent::Quit),
        5 => post(DesktopEvent::Files(String::new())),
        _ => (),
    }
}

fn decode(payload: &[u8], key: &str) -> Option<DesktopEvent> {
    if payload.len() > LIMIT || key.len() != 32 {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?.strip_prefix(key)?;
    if text == "settings" {
        return Some(DesktopEvent::Settings);
    }
    let (action, query) = text.split_once(' ')?;
    if query.chars().count() > 1024 || query.chars().any(char::is_control) {
        return None;
    }
    match action {
        "show" => Some(DesktopEvent::Show(query.to_owned())),
        "files" => Some(DesktopEvent::Files(query.to_owned())),
        _ => None,
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_DISPLAYCHANGE || (msg == WM_SETTINGCHANGE && w == SPI_SETWORKAREA as usize) {
        post(DesktopEvent::WorkArea);
    } else if matches!(
        msg,
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED
    ) {
        post(DesktopEvent::VisualSettings);
    }
    if msg == WM_CLIPBOARDUPDATE {
        post(DesktopEvent::Clipboard);
        return 0;
    }
    if msg == BALLOON {
        let payload = HANDLER.with_borrow(|s| s.as_ref().and_then(|h| h.balloon.lock().unwrap().take()));
        if let Some((title, body)) = payload {
            show_info_balloon(hwnd, &title, &body);
        }
        return 0;
    }
    if msg == SET_VISIBLE {
        HANDLER.with_borrow_mut(|s| {
            if let Some(h) = s.as_mut() {
                let desired = h.visible.load(Ordering::Relaxed);
                if desired && !h.icon_added {
                    h.icon_added = notify(hwnd, NIM_ADD);
                } else if !desired && h.icon_added {
                    notify(hwnd, NIM_DELETE);
                    h.icon_added = false;
                }
            }
        });
        return 0;
    }
    if msg == SHOW_MENU {
        menu(hwnd);
        return 0;
    }
    if msg == CALLBACK && w == 1 {
        match l as u32 {
            WM_LBUTTONUP => post(DesktopEvent::Toggle),
            WM_RBUTTONUP => menu(hwnd),
            NIN_BALLOONUSERCLICK => post(DesktopEvent::Version),
            _ => (),
        }
        return 0;
    }
    if msg == WM_COPYDATA && l != 0 {
        // SAFETY: WM_COPYDATA is marshalled by Windows; data is borrowed only while handling the message.
        let data = unsafe { &*(l as *const COPYDATASTRUCT) };
        if data.dwData != 1 || data.cbData as usize > LIMIT || data.lpData.is_null() {
            return 0;
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize) };
        if let Some(e) = HANDLER.with_borrow(|s| decode(bytes, &s.as_ref()?.request_key)) {
            post(e);
            return 1;
        }
        return 0;
    }
    if msg != 0 && HANDLER.with_borrow(|s| s.as_ref().is_some_and(|h| msg == h.restore)) {
        HANDLER.with_borrow_mut(|s| {
            if let Some(h) = s.as_mut() {
                h.icon_added = if h.visible.load(Ordering::Relaxed) {
                    notify(hwnd, NIM_ADD)
                } else {
                    false
                };
            }
        });
        return 0;
    }
    if msg == WM_CLOSE {
        return 0;
    }
    // SAFETY: dispatch all other messages unchanged.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

impl Tray {
    pub fn set_hotkey_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn set_visible(&self, visible: bool) {
        if self.visible.swap(visible, Ordering::Relaxed) != visible && self.endpoint != 0 {
            // SAFETY: endpoint is the live hidden tray HWND owned until Drop.
            unsafe {
                PostMessageW(self.endpoint as HWND, SET_VISIBLE, 0, 0);
            }
        }
    }

    pub fn show_menu(&self) -> bool {
        if self.endpoint == 0 {
            return false;
        }
        if self.menu_open.swap(true, Ordering::AcqRel) {
            return true;
        }
        // SAFETY: endpoint is the live hidden tray HWND owned until Drop.
        let posted = unsafe { PostMessageW(self.endpoint as HWND, SHOW_MENU, 0, 0) != 0 };
        if !posted {
            self.menu_open.store(false, Ordering::Release);
        }
        posted
    }

    pub fn menu_open(&self) -> bool {
        self.menu_open.load(Ordering::Acquire)
    }

    pub fn show_balloon(&self, title: &str, body: &str) -> bool {
        if !self.available || !self.visible.load(Ordering::Relaxed) || self.endpoint == 0 {
            return false;
        }
        *self.balloon.lock().unwrap() = Some((title.to_owned(), body.to_owned()));
        // SAFETY: endpoint is the live hidden tray HWND owned until Drop.
        unsafe { PostMessageW(self.endpoint as HWND, BALLOON, 0, 0) != 0 }
    }

    pub fn create(
        request_key: String,
        visible: bool,
        labels: fn(bool) -> [&'static str; 5],
        wake: impl Fn(DesktopEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let paused = Arc::new(AtomicBool::new(false));
        let menu_paused = paused.clone();
        let tray_visible = Arc::new(AtomicBool::new(visible));
        let thread_visible = tray_visible.clone();
        let menu_open = Arc::new(AtomicBool::new(false));
        let thread_menu_open = menu_open.clone();
        let balloon = Arc::new(Mutex::new(None));
        let thread_balloon = balloon.clone();
        let worker = thread::Builder::new()
            .name("flowgo-tray".into())
            .spawn(move || {
                // SAFETY: hidden window and callback state are owned, used and destroyed on this thread.
                unsafe {
                    let module = GetModuleHandleW(null());
                    let wc = WNDCLASSW {
                        hInstance: module,
                        lpszClassName: CLASS,
                        lpfnWndProc: Some(proc),
                        ..Default::default()
                    };
                    if RegisterClassW(&wc) == 0 {
                        let _ = tx.send(Err(io::Error::last_os_error()));
                        return;
                    }
                    let hwnd = CreateWindowExW(
                        0,
                        CLASS,
                        null(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        null_mut(),
                        null_mut(),
                        module,
                        null(),
                    );
                    if hwnd.is_null() {
                        let _ = tx.send(Err(io::Error::last_os_error()));
                        UnregisterClassW(CLASS, module);
                        return;
                    }
                    let restore = RegisterWindowMessageW(w!("TaskbarCreated"));
                    let (icon_added, available) = if visible {
                        let added = notify(hwnd, NIM_ADD);
                        (added, added)
                    } else {
                        (false, true)
                    };
                    HANDLER.replace(Some(Handler {
                        labels,
                        request_key,
                        wake: Box::new(wake),
                        restore,
                        paused: menu_paused,
                        visible: thread_visible,
                        menu_open: thread_menu_open,
                        icon_added,
                        balloon: thread_balloon,
                    }));
                    if tx
                        .send(Ok((GetCurrentThreadId(), hwnd as usize, available)))
                        .is_ok()
                    {
                        let mut msg = MSG::default();
                        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    let should_delete =
                        HANDLER.with_borrow(|s| s.as_ref().is_some_and(|h| h.icon_added));
                    if should_delete {
                        notify(hwnd, NIM_DELETE);
                    }
                    HANDLER.replace(None);
                    DestroyWindow(hwnd);
                    UnregisterClassW(CLASS, module);
                }
            })?;
        let (thread_id, endpoint, available) = rx.recv().map_err(io::Error::other)??;
        Ok(Self {
            thread_id,
            endpoint,
            listening: false,
            paused,
            visible: tray_visible,
            menu_open,
            balloon,
            available,
            worker: Some(worker),
        })
    }
}
impl Tray {
    pub fn listen_for_clipboard(&mut self, enable: bool) -> io::Result<()> {
        use windows_sys::Win32::System::DataExchange::{
            AddClipboardFormatListener, RemoveClipboardFormatListener,
        };
        if enable == self.listening {
            return Ok(());
        }
        // SAFETY: this tray owns the window until its thread exits in Drop.
        let success = unsafe {
            if enable {
                AddClipboardFormatListener(self.endpoint as HWND)
            } else {
                RemoveClipboardFormatListener(self.endpoint as HWND)
            }
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        self.listening = enable;
        Ok(())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.listen_for_clipboard(false);
        if let Some(worker) = self.worker.take() {
            // SAFETY: queue is ready before the thread id is sent.
            if worker.is_finished()
                || unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } != 0
            {
                let _ = worker.join();
            }
        }
    }
}

/// The unguessable key is passed through the current user's private data directory.
/// Only a prefill or the settings window may be requested, never an action.
pub fn forward(endpoint: usize, key: &str, event: &DesktopEvent) -> bool {
    let text = match event {
        DesktopEvent::Show(q) => format!("{key}show {q}"),
        DesktopEvent::Files(q) => format!("{key}files {q}"),
        DesktopEvent::Settings => format!("{key}settings"),
        _ => return false,
    };
    if endpoint == 0 || decode(text.as_bytes(), key).is_none() {
        return false;
    }
    let Some((pid, _peer)) = verified_receiver(endpoint as HWND) else {
        return false;
    };
    let data = COPYDATASTRUCT {
        dwData: 1,
        cbData: text.len() as u32,
        lpData: text.as_ptr() as *mut _,
    };
    let mut result = 0;
    // SAFETY: synchronous send; Windows copies the payload across process boundaries.
    unsafe {
        // Only the validated resident instance may inherit the caller's foreground
        // permission. Windows can decline. In that case still deliver the request.
        if pid != std::process::id() {
            AllowSetForegroundWindow(pid);
        }
        SendMessageTimeoutW(
            endpoint as HWND,
            WM_COPYDATA,
            0,
            (&raw const data) as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &mut result,
        ) != 0
            && result == 1
    }
}

fn verified_receiver(hwnd: HWND) -> Option<(u32, std::os::windows::io::OwnedHandle)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
    let mut pid = 0;
    let mut name = vec![0u16; 32768];
    let mut len = name.len() as u32;
    let mut class = [0u16; 64];
    let mut owner = 0;
    // SAFETY: both buffers are local and the process handle is held through delivery.
    unsafe {
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 {
            return None;
        }
        let peer = super::pipe::same_logon(pid).ok()?;
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if n <= 0
            || !class[..n as usize]
                .iter()
                .copied()
                .eq("flowGo.Desktop.1".encode_utf16())
            || QueryFullProcessImageNameW(peer.as_raw_handle(), 0, name.as_mut_ptr(), &mut len) == 0
            || !super::pipe::own_image(&name[..len as usize])
            || GetWindowThreadProcessId(hwnd, &mut owner) == 0
            || owner != pid
        {
            return None;
        }
        Some((pid, peer))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tray_roundtrip_and_shutdown() {
        let key = "b".repeat(32);
        let (tx, rx) = mpsc::channel();
        let tray = Tray::create(
            key.clone(),
            true,
            |_| ["test"; 5],
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap();
        let id = tray.endpoint;
        let event = DesktopEvent::Show("记事本".into());
        assert!(!forward(id, &"c".repeat(32), &event));
        assert!(forward(id, &key, &event));
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap(),
            event
        );
        drop(tray);
        assert!(!forward(id, &key, &event));

        let hidden_key = "d".repeat(32);
        let (tx, rx) = mpsc::channel();
        let tray = Tray::create(
            hidden_key.clone(),
            false,
            |_| ["test"; 5],
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap();
        assert!(tray.available);
        assert!(!tray.menu_open());
        assert!(!tray.show_balloon("title", "body"));
        let hidden_id = tray.endpoint;
        let settings_event = DesktopEvent::Settings;
        assert!(forward(hidden_id, &hidden_key, &settings_event));
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap(),
            settings_event
        );
        tray.set_visible(true);
        tray.set_visible(false);
        drop(tray);
        assert!(!forward(hidden_id, &hidden_key, &settings_event));
    }
    #[test]
    fn only_a_bounded_prefill_or_settings_is_accepted() {
        let key = "a".repeat(32);
        for text in ["quit", "start", "show a\nb", "settings foo"] {
            assert_eq!(decode(format!("{key}{text}").as_bytes(), &key), None);
        }
        assert_eq!(decode(b"show test", &key), None);
        assert_eq!(
            decode(format!("{key}files @demo ext:rs").as_bytes(), &key),
            Some(DesktopEvent::Files("@demo ext:rs".into()))
        );
        assert!(decode(format!("{key}files x\ny").as_bytes(), &key).is_none());
        assert_eq!(
            decode(format!("{key}show 中文").as_bytes(), &key),
            Some(DesktopEvent::Show("中文".into()))
        );
    }
    #[test]
    fn utf16_truncation_preserves_char_boundaries_and_nul() {
        let mut buf = [9u16; 4];
        write_utf16_trunc(&mut buf, "a😀b");
        assert_eq!(buf, [b'a' as u16, 0xD83D, 0xDE00, 0]);
        let mut tight = [9u16; 3];
        write_utf16_trunc(&mut tight, "a😀b");
        assert_eq!(tight, [b'a' as u16, 0, 9]);
        let mut zh = [9u16; 4];
        write_utf16_trunc(&mut zh, "新版本更新");
        assert_eq!(String::from_utf16(&zh[..3]).unwrap(), "新版本");
        assert_eq!(zh[3], 0);
    }
}
