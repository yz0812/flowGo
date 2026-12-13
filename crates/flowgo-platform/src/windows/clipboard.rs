//! Short-lived, owner-checked clipboard access. Only the opt-in desktop worker
//! can request a read. WM_CLIPBOARDUPDATE itself never retrieves data.
mod codec;
use super::{Tray, directory_identity, fixed_path, pipe::same_logon, running::image};
use std::{
    io,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{GlobalFree, HWND},
        System::{
            DataExchange::*,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT},
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
    core::w,
};

#[derive(Clone, Copy, Default)]
pub struct Formats {
    pub text: bool,
    pub images: bool,
    pub files: bool,
}

pub enum Value {
    Text(String),
    Files(Vec<PathBuf>),
    Bitmap {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
    Png(Vec<u8>),
}

pub fn sequence() -> u32 {
    // SAFETY: a query of the current window station's clipboard revision only.
    unsafe { GetClipboardSequenceNumber() }
}
struct Open;
impl Open {
    fn acquire(hwnd: HWND) -> io::Result<Self> {
        // SAFETY: null for a reader, a live tray window for a writer.
        if unsafe { OpenClipboard(hwnd) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self)
    }
    fn block(&self, fmt: u32, limit: usize) -> Option<Vec<u8>> {
        // SAFETY: only global-memory formats are used. Copy the bounded block
        // while locked and before CloseClipboard; the OS retains ownership.
        unsafe {
            let h = GetClipboardData(fmt);
            if h.is_null() {
                return None;
            }
            let size = GlobalSize(h);
            if size == 0 || size > limit {
                return None;
            }
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec();
            GlobalUnlock(h);
            Some(data)
        }
    }
    fn permitted(&self) -> bool {
        // SAFETY: all registered names are static, nul-terminated strings.
        unsafe {
            for name in [
                w!("ExcludeClipboardContentFromMonitorProcessing"),
                w!("Clipboard Viewer Ignore"),
                w!("ClipboardHistoryDisabled"),
            ] {
                let fmt = RegisterClipboardFormatW(name);
                if fmt == 0 || available(fmt) {
                    return false;
                }
            }
            for name in [
                w!("CanIncludeInClipboardHistory"),
                w!("CanUploadToCloudClipboard"),
            ] {
                let fmt = RegisterClipboardFormatW(name);
                if fmt == 0
                    || available(fmt)
                        && self
                            .block(fmt, 64)
                            .is_none_or(|v| !v.starts_with(&1u32.to_le_bytes()))
                {
                    return false;
                }
            }
        }
        true
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: only constructed after success, dropped once on this thread.
        unsafe {
            CloseClipboard();
        }
    }
}
fn available(fmt: u32) -> bool {
    // SAFETY: format availability does not retrieve a payload.
    unsafe { IsClipboardFormatAvailable(fmt) != 0 }
}

pub fn read(
    revision: u32,
    formats: Formats,
    accepts: impl Fn(&Path) -> bool,
    current: impl Fn() -> bool,
) -> Option<Value> {
    let valid = || current() && revision != 0 && sequence() == revision;
    if !valid() || !(formats.text || formats.files || formats.images) {
        return None;
    }
    let mut pid = 0;
    // SAFETY: the owner is borrowed only for a process query and equality tests.
    let owner = unsafe { GetClipboardOwner() };
    if owner.is_null()
        || unsafe { GetWindowThreadProcessId(owner, &mut pid) } == 0
        || pid == std::process::id()
        || pid == 0
    {
        return None;
    }
    let _process = same_logon(pid).ok()?;
    let path = image(pid)?;
    if !fixed_path(&path) || !accepts(&path) || !valid() {
        return None;
    }
    directory_identity(path.parent()?).ok()?;
    let open = Open::acquire(null_mut()).ok()?;
    // SAFETY: compare the owner while the clipboard is held open; PNG is a static string.
    if unsafe { GetClipboardOwner() } != owner || !valid() || !open.permitted() {
        return None;
    }
    let png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let file = CF_HDROP as u32;
    let bitmap = CF_DIB as u32;
    let string = CF_UNICODETEXT as u32;
    let (fmt, limit) = if available(file) {
        formats.files.then_some((file, 512 * 1024))?
    } else if available(bitmap) {
        formats
            .images
            .then_some((bitmap, 64 * 1024 * 1024 + 4096))?
    } else if png != 0 && available(png) {
        formats.images.then_some((png, 16 * 1024 * 1024))?
    } else if formats.text && available(string) {
        (string, 132 * 1024)
    } else {
        return None;
    };
    if !valid() {
        return None;
    }
    let bytes = open.block(fmt, limit)?;
    drop(open);
    if !valid() {
        return None;
    }
    if fmt == file {
        Some(Value::Files(codec::files(&bytes)?))
    } else if fmt == bitmap {
        codec::bitmap(&bytes)
    } else if fmt == string {
        Some(Value::Text(codec::text(&bytes)?))
    } else {
        Some(Value::Png(bytes))
    }
}

impl Tray {
    fn write_clipboard(&self, fmt: u32, bytes: &[u8]) -> io::Result<()> {
        if self.endpoint == 0 || bytes.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _open = Open::acquire(self.endpoint as HWND)?;
        // SAFETY: allocate and fill an exact, movable block before replacing
        // contents. Only successful SetClipboardData transfers ownership.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let dst = GlobalLock(h);
            if !dst.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast::<u8>(), bytes.len());
                GlobalUnlock(h);
                if EmptyClipboard() != 0 && !SetClipboardData(fmt, h).is_null() {
                    return Ok(());
                }
            }
            let error = io::Error::last_os_error();
            GlobalFree(h);
            Err(error)
        }
    }
    pub fn copy_text(&self, value: &str) -> io::Result<()> {
        if value.contains('\0') || value.len() > 256 * 1024 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.write_clipboard(CF_UNICODETEXT as u32, &codec::encode_text(value))
    }
    pub fn copy_files(&self, paths: &[PathBuf]) -> io::Result<()> {
        let bytes = codec::encode_files(paths).ok_or(io::ErrorKind::InvalidInput)?;
        self.write_clipboard(CF_HDROP as u32, &bytes)
    }
    pub fn copy_bitmap(&self, width: u32, height: u32, pixels: &[u8]) -> io::Result<()> {
        let bytes =
            codec::encode_bitmap(width, height, pixels).ok_or(io::ErrorKind::InvalidInput)?;
        self.write_clipboard(CF_DIB as u32, &bytes)
    }
}
