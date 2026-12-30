//! Read-only accessibility preferences. Colors are returned as 0xRRGGBB.
use std::{fs, io, path::PathBuf, time::UNIX_EPOCH};
use windows_sys::Win32::{
    Graphics::Gdi::{
        COLOR_DESKTOP, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
        COLOR_WINDOWTEXT, GetSysColor,
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SPI_GETDESKWALLPAPER, SPI_GETHIGHCONTRAST,
            SystemParametersInfoW,
        },
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WallpaperKey {
    pub path: PathBuf,
    pub len: u64,
    pub modified_secs: u64,
    pub desktop_color: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopWallpaper {
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Solid(u32),
}

pub fn desktop_wallpaper_key() -> WallpaperKey {
    let mut buf = vec![0u16; 512];
    // SAFETY: writable stack/heap buffer with matching element count; read-only query.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            buf.as_mut_ptr().cast(),
            0,
        )
    } != 0;
    let mut path = if ok {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            PathBuf::new()
        } else {
            PathBuf::from(trimmed)
        }
    } else {
        PathBuf::new()
    };
    // Fall back to Windows' transcoded cache only when a wallpaper path was configured
    // but the original file is missing, so intentional solid backgrounds stay solid.
    if !path.as_os_str().is_empty()
        && !path.is_file()
        && let Some(appdata) = std::env::var_os("APPDATA")
    {
        let transcoded = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Themes")
            .join("TranscodedWallpaper");
        if transcoded.is_file() {
            path = transcoded;
        }
    }
    let (len, modified_secs) = if !path.as_os_str().is_empty()
        && let Ok(meta) = fs::metadata(&path)
        && meta.is_file()
    {
        let modified_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        (meta.len(), modified_secs)
    } else {
        (0, 0)
    };
    // SAFETY: thread-independent read-only system color query.
    let desktop_color = rgb(unsafe { GetSysColor(COLOR_DESKTOP) });
    WallpaperKey {
        path,
        len,
        modified_secs,
        desktop_color,
    }
}

pub fn read_desktop_wallpaper() -> (WallpaperKey, Option<DesktopWallpaper>) {
    let key = desktop_wallpaper_key();
    if key.path.as_os_str().is_empty() || key.len == 0 {
        return (key.clone(), Some(DesktopWallpaper::Solid(key.desktop_color)));
    }
    let image = decode_wallpaper_file(&key.path, 960).ok();
    let result = image.or(Some(DesktopWallpaper::Solid(key.desktop_color)));
    (key, result)
}

fn decode_wallpaper_file(path: &std::path::Path, max_edge: u32) -> io::Result<DesktopWallpaper> {
    use windows::{
        Graphics::Imaging::{
            BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
            BitmapTransform, ColorManagementMode, ExifOrientationMode,
        },
        Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    };
    const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
    let meta = fs::metadata(path)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let bytes = fs::read(path)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: constructed only after a matching RoInitialize call on this thread.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: worker thread apartment wraps all WinRT imaging objects created below.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| io::ErrorKind::Unsupported)?;
    let _apartment = Apartment;

    let decode = || -> windows::core::Result<DesktopWallpaper> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;

        let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
        let src_w = decoder.PixelWidth()?;
        let src_h = decoder.PixelHeight()?;
        if src_w == 0 || src_h == 0 || src_w > 16_384 || src_h > 16_384 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(-1)));
        }
        let oriented_w = decoder.OrientedPixelWidth()?;
        let oriented_h = decoder.OrientedPixelHeight()?;
        let swapped = oriented_w != src_w && oriented_w == src_h;
        let long = src_w.max(src_h);
        let (dst_w, dst_h) = if long > max_edge {
            let scale = f64::from(max_edge) / f64::from(long);
            (
                (f64::from(src_w) * scale).round().max(1.) as u32,
                (f64::from(src_h) * scale).round().max(1.) as u32,
            )
        } else {
            (src_w, src_h)
        };
        let transform = BitmapTransform::new()?;
        transform.SetScaledWidth(dst_w)?;
        transform.SetScaledHeight(dst_h)?;
        transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;

        let provider = decoder
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Straight,
                &transform,
                ExifOrientationMode::RespectExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?
            .join()?;
        let rgba = provider.DetachPixelData()?.to_vec();
        let (out_w, out_h) = if swapped {
            (dst_h, dst_w)
        } else {
            (dst_w, dst_h)
        };
        let _ = oriented_h;
        let expected = (out_w as usize)
            .checked_mul(out_h as usize)
            .and_then(|n| n.checked_mul(4));
        if expected != Some(rgba.len()) {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(-1)));
        }
        Ok(DesktopWallpaper::Image {
            width: out_w,
            height: out_h,
            rgba,
        })
    };
    decode().map_err(|_| io::ErrorKind::InvalidData.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemColors {
    pub background: u32,
    pub text: u32,
    pub highlight: u32,
    pub selected_text: u32,
    pub link: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VisualSettings {
    pub contrast: Option<SystemColors>,
    pub reduce_motion: bool,
    pub accent: Option<u32>,
}

fn windows_accent() -> Option<u32> {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let color = UISettings::new()
        .ok()?
        .GetColorValue(UIColorType::Accent)
        .ok()?;
    Some(u32::from_be_bytes([0, color.R, color.G, color.B]))
}

fn is_english(lang_id: u16) -> bool {
    // The low ten bits are the primary language, independent of region.
    const LANG_ENGLISH: u16 = 0x09;
    lang_id & 0x03ff == LANG_ENGLISH
}

/// Only change the current process's launcher. Reset glass margins on
/// disable or unsupported systems so that opaque fallback stays readable.
pub fn set_system_backdrop(id: std::num::NonZeroIsize, choice: u8) -> bool {
    use windows_sys::Win32::{
        Foundation::HWND,
        Graphics::Dwm::*,
        UI::{Controls::MARGINS, WindowsAndMessaging::GetWindowThreadProcessId},
    };
    let hwnd = id.get() as HWND;
    let mut pid = 0;
    let kind = match choice {
        3 => DWMSBT_MAINWINDOW,
        4 => DWMSBT_TRANSIENTWINDOW,
        _ => DWMSBT_NONE,
    };
    // SAFETY: validate the handle owner and keep the typed value and margins
    // on the stack for the duration of the synchronous DWM calls.
    unsafe {
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid != std::process::id() {
            return false;
        }
        let set = |v: i32| {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                (&raw const v).cast(),
                size_of::<i32>() as u32,
            ) >= 0
        };
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        if kind != DWMSBT_NONE && set(kind) && DwmExtendFrameIntoClientArea(hwnd, &margins) >= 0 {
            return true;
        }
        set(DWMSBT_NONE);
        DwmExtendFrameIntoClientArea(hwnd, &MARGINS::default());
        false
    }
}

pub fn english_ui() -> bool {
    // SAFETY: read-only thread-independent query with no pointer arguments.
    is_english(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() })
}

#[test]
fn ui_language_uses_english_regions_and_falls_back_to_chinese() {
    for id in [0x0409, 0x0809, 0x0c09] {
        assert!(is_english(id));
    }
    for id in [0, 0x0804, 0x0404, 0x0411, 0x040c] {
        assert!(!is_english(id));
    }
}

fn rgb(bgr: u32) -> u32 {
    let [r, g, b, _] = bgr.to_le_bytes();
    u32::from_be_bytes([0, r, g, b])
}

impl VisualSettings {
    pub fn read() -> io::Result<Self> {
        let mut state = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let mut animate = 1i32;
        // SAFETY: both queries use writable storage of the required size. No scheme
        // string is accessed and no setting or broadcast is requested.
        unsafe {
            if SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                state.cbSize,
                (&raw mut state).cast(),
                0,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let reduce_motion =
                SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animate).cast(), 0)
                    != 0
                    && animate == 0;
            let contrast = (state.dwFlags & HCF_HIGHCONTRASTON != 0).then(|| SystemColors {
                background: rgb(GetSysColor(COLOR_WINDOW)),
                text: rgb(GetSysColor(COLOR_WINDOWTEXT)),
                highlight: rgb(GetSysColor(COLOR_HIGHLIGHT)),
                selected_text: rgb(GetSysColor(COLOR_HIGHLIGHTTEXT)),
                link: rgb(GetSysColor(COLOR_HOTLIGHT)),
            });
            Ok(Self {
                contrast,
                reduce_motion,
                accent: windows_accent(),
            })
        }
    }
}

#[test]
fn colorref_and_read_only_accessibility_query() {
    assert_eq!(rgb(0x00332211), 0x112233);
    if let Some(colors) = VisualSettings::read().unwrap().contrast {
        assert!(colors.highlight <= 0x00ff_ffff && colors.selected_text <= 0x00ff_ffff);
    }
}

#[test]
fn desktop_wallpaper_query_returns_valid_image_or_solid_color() {
    let (key, wallpaper) = read_desktop_wallpaper();
    assert_eq!(key.path, desktop_wallpaper_key().path);
    assert!(key.desktop_color <= 0x00ff_ffff);
    match wallpaper {
        Some(DesktopWallpaper::Image {
            width,
            height,
            rgba,
        }) => {
            assert!(width > 0 && height > 0 && width <= 960 && height <= 960);
            assert_eq!(rgba.len(), width as usize * height as usize * 4);
        }
        Some(DesktopWallpaper::Solid(rgb)) => assert!(rgb <= 0x00ff_ffff),
        None => panic!("expected image or solid desktop color fallback"),
    }
}
