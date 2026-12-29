//! User-configurable global hotkeys and override preferences.
use crate::Shortcut;
use serde::{Deserialize, Serialize};

pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;

pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_F1: u16 = 0x70;
pub const VK_F2: u16 = 0x71;
pub const VK_F3: u16 = 0x72;
pub const VK_F4: u16 = 0x73;
pub const VK_F5: u16 = 0x74;
pub const VK_F6: u16 = 0x75;
pub const VK_F7: u16 = 0x76;
pub const VK_F8: u16 = 0x77;
pub const VK_F9: u16 = 0x78;
pub const VK_F10: u16 = 0x79;
pub const VK_F11: u16 = 0x7A;
pub const VK_F12: u16 = 0x7B;

const LETTERS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z",
];
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const F_KEYS: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeySlot {
    Launcher,
    Files,
    Clipboard,
}

impl HotkeySlot {
    pub const ALL: [Self; 3] = [Self::Launcher, Self::Files, Self::Clipboard];

    pub const fn index(self) -> usize {
        match self {
            Self::Launcher => 0,
            Self::Files => 1,
            Self::Clipboard => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct HotkeyChord {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    pub key: u16,
}

impl HotkeyChord {
    pub const fn new(ctrl: bool, alt: bool, shift: bool, key: u16) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            key,
        }
    }

    pub const fn win32_modifiers(self) -> u32 {
        (if self.alt { MOD_ALT } else { 0 })
            | (if self.ctrl { MOD_CONTROL } else { 0 })
            | (if self.shift { MOD_SHIFT } else { 0 })
    }

    pub fn key_name(key: u16) -> Option<&'static str> {
        match key {
            VK_SPACE => Some("Space"),
            VK_PRIOR => Some("PageUp"),
            VK_NEXT => Some("PageDown"),
            VK_END => Some("End"),
            VK_HOME => Some("Home"),
            VK_LEFT => Some("Left"),
            VK_UP => Some("Up"),
            VK_RIGHT => Some("Right"),
            VK_DOWN => Some("Down"),
            VK_INSERT => Some("Insert"),
            VK_DELETE => Some("Delete"),
            0x30..=0x39 => Some(DIGITS[usize::from(key - 0x30)]),
            0x41..=0x5A => Some(LETTERS[usize::from(key - 0x41)]),
            VK_F1..=VK_F12 => Some(F_KEYS[usize::from(key - VK_F1)]),
            _ => None,
        }
    }

    pub fn valid(self) -> bool {
        Self::key_name(self.key).is_some()
            && (self.ctrl || self.alt)
            && !(self.alt && !self.ctrl && !self.shift && self.key == VK_F4)
            && !(self.ctrl && !self.alt && !self.shift && self.key == VK_F4)
            && !(self.ctrl && self.alt && self.key == VK_DELETE)
    }

    pub fn label(self) -> String {
        let mut parts = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(Self::key_name(self.key).unwrap_or("?"));
        parts.join(" + ")
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct HotkeySettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launcher: Option<HotkeyChord>,
    #[serde(skip_serializing_if = "is_false")]
    pub launcher_override: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<HotkeyChord>,
    #[serde(skip_serializing_if = "is_false")]
    pub files_override: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<HotkeyChord>,
    #[serde(skip_serializing_if = "is_false")]
    pub clipboard_override: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub ignore_in_fullscreen: bool,
    /// Retired with the productivity hub. Accepted when reading old settings, never written.
    #[serde(default, skip_serializing)]
    pub studio: Option<HotkeyChord>,
    #[serde(default, skip_serializing)]
    pub studio_override: bool,
}

impl HotkeySettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn chord(&self, default_launcher: Shortcut, slot: HotkeySlot) -> Option<HotkeyChord> {
        match slot {
            HotkeySlot::Launcher => Some(self.launcher.unwrap_or_else(|| default_launcher.chord())),
            HotkeySlot::Files => self.files,
            HotkeySlot::Clipboard => self.clipboard,
        }
    }

    pub fn override_enabled(&self, slot: HotkeySlot) -> bool {
        match slot {
            HotkeySlot::Launcher => self.launcher_override,
            HotkeySlot::Files => self.files_override,
            HotkeySlot::Clipboard => self.clipboard_override,
        }
    }

    pub fn set_override(&mut self, slot: HotkeySlot, enabled: bool) {
        match slot {
            HotkeySlot::Launcher => self.launcher_override = enabled,
            HotkeySlot::Files => self.files_override = enabled && self.files.is_some(),
            HotkeySlot::Clipboard => self.clipboard_override = enabled && self.clipboard.is_some(),
        }
    }

    pub fn valid(&self, default_launcher: Shortcut) -> bool {
        if (self.files.is_none() && self.files_override)
            || (self.clipboard.is_none() && self.clipboard_override)
        {
            return false;
        }
        let mut seen = Vec::with_capacity(HotkeySlot::ALL.len());
        for slot in HotkeySlot::ALL {
            if let Some(chord) = self.chord(default_launcher, slot) {
                if !chord.valid() || seen.contains(&chord) {
                    return false;
                }
                seen.push(chord);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_validation_and_labels_cover_supported_combinations() {
        let alt_space = HotkeyChord::new(false, true, false, VK_SPACE);
        assert!(alt_space.valid());
        assert_eq!(alt_space.label(), "Alt + Space");
        assert_eq!(alt_space.win32_modifiers(), MOD_ALT);

        let combo = HotkeyChord::new(true, false, true, b'K'.into());
        assert!(combo.valid());
        assert_eq!(combo.label(), "Ctrl + Shift + K");
        assert_eq!(combo.win32_modifiers(), MOD_CONTROL | MOD_SHIFT);

        for invalid in [
            HotkeyChord::new(false, false, false, b'A'.into()),
            HotkeyChord::new(false, false, true, VK_F1),
            HotkeyChord::new(false, true, false, VK_F4),
            HotkeyChord::new(true, false, false, VK_F4),
            HotkeyChord::new(true, true, false, VK_DELETE),
            HotkeyChord::new(true, false, false, 0x09), // Tab
        ] {
            assert!(!invalid.valid(), "{invalid:?}");
        }
    }

    #[test]
    fn preset_round_trips_and_settings_reject_duplicates_or_orphan_overrides() {
        for preset in [
            Shortcut::AltSpace,
            Shortcut::CtrlSpace,
            Shortcut::CtrlShiftSpace,
            Shortcut::AltQ,
        ] {
            let chord = preset.chord();
            assert_eq!(Shortcut::from_chord(chord), Some(preset));
            assert_eq!(chord.label(), preset.label());
        }

        assert!(HotkeySettings::default().is_default());
        // Settings written before the productivity hub was removed still load.
        let old: HotkeySettings = serde_json::from_str(r#"{"studio_override":false}"#).unwrap();
        assert!(old.is_default());

        let mut settings = HotkeySettings {
            files: Some(Shortcut::AltSpace.chord()),
            ..Default::default()
        };
        assert!(!settings.valid(Shortcut::AltSpace));
        settings.files = Some(HotkeyChord::new(true, true, false, b'F'.into()));
        assert!(settings.valid(Shortcut::AltSpace));
        settings.clipboard_override = true;
        assert!(!settings.valid(Shortcut::AltSpace));
    }

    #[test]
    fn ignore_in_fullscreen_defaults_off_and_round_trips() {
        let mut settings = HotkeySettings::default();
        assert!(!settings.ignore_in_fullscreen);
        let serialized = serde_json::to_string(&settings).unwrap();
        assert!(!serialized.contains("ignore_in_fullscreen"));
        settings.ignore_in_fullscreen = true;
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(
            serde_json::from_str::<HotkeySettings>(&saved)
                .unwrap()
                .ignore_in_fullscreen
        );
    }
}
