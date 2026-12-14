//! Read-only accessibility preferences. Colors are returned as 0xRRGGBB.
use std::io;
use windows_sys::Win32::{
    Graphics::Gdi::{
        COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        GetSysColor,
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
        },
    },
};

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
