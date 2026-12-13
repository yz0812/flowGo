//! Read bounded version resources as data. Strings are supplied by the file itself.
use super::shell::wide;
use std::{path::Path, ptr::null_mut};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct VersionInfo {
    pub product: String,
    pub company: String,
    pub version: String,
}

fn query<'a>(data: &'a [u16], key: &str, bytes: bool) -> Option<&'a [u16]> {
    let key: Vec<_> = key.encode_utf16().chain([0]).collect();
    let mut ptr = null_mut();
    let mut len = 0;
    // SAFETY: data is a live version block and key is NUL-terminated. The returned
    // pointer is only used to compute a checked offset into the original allocation.
    if unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) } == 0 {
        return None;
    }
    let offset = (ptr as usize).checked_sub(data.as_ptr() as usize)?;
    if offset % 2 != 0 || (bytes && len % 4 != 0) {
        return None;
    }
    let words = if bytes { len / 2 } else { len };
    data.get(offset / 2..)?.get(..words as usize)
}

fn clean(value: &[u16]) -> String {
    let len = value.iter().position(|&ch| ch == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..len.min(256)])
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

pub fn version_info(path: &Path) -> VersionInfo {
    let mut info = VersionInfo::default();
    if !path.is_absolute() {
        return info;
    }
    let Ok(path) = wide(path.as_os_str()) else {
        return info;
    };
    // SAFETY: path is NUL-terminated. A missing resource has size zero.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
    if !(1..=1024 * 1024).contains(&size) {
        return info;
    }
    let mut data = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: exactly size bytes are offered to the API, the backing allocation covers them.
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return info;
    }
    let translations = query(&data, r"\VarFileInfo\Translation", true).unwrap_or(&[]);
    for pair in translations
        .as_chunks::<2>()
        .0
        .iter()
        .take(16)
        .chain(&[[0x0409, 0x04b0]])
    {
        let field = |key| {
            let sub = format!(r"\StringFileInfo\{:04x}{:04x}\{key}", pair[0], pair[1]);
            query(&data, &sub, false).map(clean).unwrap_or_default()
        };
        if info.product.is_empty() {
            info.product = field("ProductName");
        }
        if info.company.is_empty() {
            info.company = field("CompanyName");
        }
        if info.version.is_empty() {
            info.version = field("ProductVersion");
        }
        if info.version.is_empty() {
            info.version = field("FileVersion");
        }
        if !info.product.is_empty() && !info.company.is_empty() && !info.version.is_empty() {
            break;
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_resource_and_missing_version() {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let info = version_info(&system.join(r"System32\kernel32.dll"));
        assert!(!info.version.is_empty() && !info.product.is_empty() && !info.company.is_empty());
        assert_eq!(
            version_info(&system.join("flowgo-absent-fixture.exe")),
            VersionInfo::default()
        );
        assert_eq!(
            version_info(Path::new("relative.exe")),
            VersionInfo::default()
        );
        assert_eq!(clean(&[65, 0x202e, 10, 66, 0, 67]), "AB");
    }
}
