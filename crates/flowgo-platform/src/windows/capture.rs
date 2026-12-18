//! Icon rasterization for launcher artwork. No clipboard or temporary images.
use std::{io, ptr::null_mut};
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

pub struct Region {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn pixels(screen: HDC, w: i32, h: i32, draw: impl FnOnce(HDC) -> bool) -> io::Result<Region> {
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    // SAFETY: the selected, top-down 32-bit DIB has exactly w*h*4 bytes.
    // Flush GDI before copying, deselect before releasing both owned objects.
    unsafe {
        let dc = CreateCompatibleDC(screen);
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut result = Err(io::Error::other("region capture failed"));
        if !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            if !old.is_null() {
                if !bits.is_null() && draw(dc) && GdiFlush() != 0 {
                    let mut rgba =
                        std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize)
                            .to_vec();
                    for pixel in rgba.as_chunks_mut::<4>().0 {
                        pixel.swap(0, 2);
                        pixel[3] = 255
                    }
                    result = Ok(Region {
                        width: w as u32,
                        height: h as u32,
                        rgba,
                    });
                }
                SelectObject(dc, old);
            }
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        result
    }
}

fn offline(attributes: u32) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    };
    attributes
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN)
        != 0
}

/// Read-only launcher artwork. Windows system binaries often have multiple
/// hard links. Keep the stricter single-link rule for user imports above.
pub fn launcher_icon(path: &std::path::Path) -> io::Result<Region> {
    use std::os::windows::fs::MetadataExt;
    // Windows accepts both separators, but the final path returned for
    // the pinned file always uses backslashes. Do not resolve links here.
    let normalized;
    let path = if let Some(name) = path.to_str().filter(|s| s.contains('/')) {
        normalized = name.replace('/', "\\");
        std::path::Path::new(&normalized)
    } else {
        path
    };
    if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("ico"))
    {
        return local_resource(path, 0);
    }
    if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
    {
        if !super::fixed_path(path) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let id = super::directory_identity(parent)?;
        let pin = super::ScopedFile::open(parent, &id, path)?;
        if offline(pin.metadata()?.file_attributes()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if let Ok((file, index)) = super::shortcut::icon_location(path)
            && let Ok(icon) = local_resource(&file, index)
        {
            return Ok(icon);
        }
        return executable_icon(&super::read_link(path)?.program);
    }
    executable_icon(path)
}

fn executable_icon(path: &std::path::Path) -> io::Result<Region> {
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    local_resource(path, 0)
}

fn local_resource(path: &std::path::Path, index: i32) -> io::Result<Region> {
    use std::{fs::File, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ,
    };
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    if !super::fixed_path(path)
        || !path.extension().is_some_and(|x| {
            ["exe", "dll", "ico"]
                .iter()
                .any(|ext| x.eq_ignore_ascii_case(ext))
        })
    {
        return Err(deny());
    }
    // Pin every ancestor, including mixed-case PATH components such as system32.
    let root = path
        .parent()
        .and_then(|p| p.ancestors().filter(|dir| dir.parent().is_some()).last())
        .ok_or_else(deny)?;
    let id = super::directory_identity(root)?;
    let _parents = super::shell::pin_parents(root, &id, path)?;
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let attributes = super::shell::file_info(&file)?.dwFileAttributes;
    if offline(attributes)
        || attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        || !super::shell::final_name(&file)?
            .as_os_str()
            .eq_ignore_ascii_case(path.as_os_str())
    {
        return Err(deny());
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        if index != 0
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(deny());
        }
        return super::packages::alias_icon(&file);
    }
    extract_icon(path, index, true)
}

fn extract_icon(path: &std::path::Path, index: i32, high_resolution: bool) -> io::Result<Region> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{ExtractIconExW, SHDefExtractIconW};
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: valid UTF-16 path and single HICON output. Shell extracts an
    // icon resource only. Transfer the extracted handle to draw_icon.
    unsafe {
        let mut icon = null_mut();
        // Request the largest standard icon resource before Windows reduces it
        // to the system large-icon metric. Keep the editor's 32px import unchanged.
        let large = high_resolution
            && SHDefExtractIconW(name.as_ptr(), index, 0, &mut icon, null_mut(), 256) == 0
            && !icon.is_null();
        let side = if large { 256 } else { 32 };
        let owned = large
            || (ExtractIconExW(name.as_ptr(), index, &mut icon, null_mut(), 1) == 1
                && !icon.is_null());
        if !owned {
            return Err(invalid());
        }
        draw_icon(icon, side)
    }
}

/// Look up a type using a synthetic name. Never open a search hit or load a thumbnail.
pub fn file_type_icon(extension: &str, directory: bool) -> io::Result<Region> {
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
        UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW},
    };
    let _guard = super::shortcut::apartment()?;
    let mut info = SHFILEINFOW::default();
    let mut name = String::from("item");
    if !directory
        && !extension.is_empty()
        && extension.len() <= 32
        && extension
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '+'))
    {
        name.push('.');
        name.push_str(extension);
    }
    let name = super::shell::wide(name.as_ref())?;
    let attributes = if directory {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    // SAFETY: the name and output struct live for this call. SHGFI_ICON transfers ownership.
    unsafe {
        if SHGetFileInfoW(
            name.as_ptr(),
            attributes,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON,
        ) == 0
            || info.hIcon.is_null()
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        draw_icon(info.hIcon, 32)
    }
}

// SAFETY: callers transfer one owned HICON, released even if drawing fails.
unsafe fn draw_icon(icon: HICON, side: i32) -> io::Result<Region> {
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            DestroyIcon(icon);
            return Err(io::Error::last_os_error());
        }
        let render = |fill| {
            pixels(screen, side, side, |dc| {
                PatBlt(dc, 0, 0, side, side, fill) != 0
                    && DrawIconEx(dc, 0, 0, icon, side, side, 0, null_mut(), DI_NORMAL) != 0
            })
        };
        let black = render(BLACKNESS);
        let white = render(WHITENESS);
        ReleaseDC(null_mut(), screen);
        DestroyIcon(icon);
        let mut image = black?;
        for (b, w) in image
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(white?.rgba.as_chunks::<4>().0)
        {
            let alpha = 255 - w[0].saturating_sub(b[0]);
            b[3] = alpha;
            if alpha != 0 {
                for c in &mut b[..3] {
                    *c = (u16::from(*c) * 255 / u16::from(alpha)).min(255) as u8;
                }
            }
        }
        Ok(image)
    }
}
