//! The App Paths default value may identify an exe. Nothing else in a
//! registration is a launch instruction. Never read uninstall commands.
use super::fixed_path;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY,
            KEY_WOW64_64KEY, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
            RegOpenKeyExW,
        },
    },
    core::w,
};

#[derive(Default)]
pub struct Registrations {
    pub programs: BTreeSet<PathBuf>,
    pub errors: usize,
    pub limited: bool,
}

fn executable(name: &str, value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let value = if let Some(inner) = value.strip_prefix('"') {
        inner.strip_suffix('"')?
    } else {
        value
    };
    let path = PathBuf::from(value);
    if !fixed_path(&path)
        || !path.extension()?.eq_ignore_ascii_case("exe")
        || !path.file_name()?.to_str()?.eq_ignore_ascii_case(name)
    {
        return None;
    }
    Some(path)
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: successful RegOpenKeyExW returns a key owned by this guard.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

/// Read only distribution display names. Never invoke wsl.exe or inspect guest files.
pub fn distributions() -> Vec<String> {
    let mut names = Vec::new();
    let mut h = null_mut();
    // SAFETY: fixed user hive and read-only path. Each output has an explicit capacity.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss"),
            0,
            KEY_READ,
            &mut h,
        ) != ERROR_SUCCESS
        {
            return names;
        }
        let key = Key(h);
        for i in 0..128 {
            let mut sub = [0u16; 256];
            let mut len = 255;
            if RegEnumKeyExW(
                key.0,
                i,
                sub.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            ) != ERROR_SUCCESS
            {
                break;
            }
            let mut data = [0u16; 256];
            let mut bytes = 512;
            if RegGetValueW(
                key.0,
                sub.as_ptr(),
                w!("DistributionName"),
                RRF_RT_REG_SZ,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut bytes,
            ) == ERROR_SUCCESS
                && bytes >= 2
            {
                names.push(String::from_utf16_lossy(&data[..bytes as usize / 2 - 1]));
            }
        }
    }
    names
}
pub fn registered_programs(current: impl Fn() -> bool) -> Registrations {
    let mut result = Registrations::default();
    let mut data = vec![0u16; 32768];
    for (hive, view) in [
        (HKEY_CURRENT_USER, 0),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
    ] {
        let mut key = null_mut();
        // SAFETY: fixed key, read-only access, valid output handle slot.
        let status = unsafe {
            RegOpenKeyExW(
                hive,
                w!(r"Software\Microsoft\Windows\CurrentVersion\App Paths"),
                0,
                KEY_READ | view,
                &mut key,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            continue;
        }
        if status != ERROR_SUCCESS {
            result.errors += 1;
            continue;
        }
        let key = Key(key);
        for index in 0..=1024 {
            if !current() {
                return result;
            }
            let mut name = [0_u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: len is a character count. All unused outputs are optional.
            let status = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut len,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if index >= 1024 {
                result.limited = true;
                break;
            }
            if status != ERROR_SUCCESS || len as usize >= name.len() {
                result.errors += 1;
                break;
            }
            name[len as usize] = 0;
            let Ok(label) = String::from_utf16(&name[..len as usize]) else {
                continue;
            };
            if !label.to_ascii_lowercase().ends_with(".exe") || label.contains(['\\', '/', '\0']) {
                continue;
            }
            let mut bytes = (data.len() * 2) as u32;
            // SAFETY: name has a terminator and data has exactly bytes writable bytes.
            // REG_SZ only. Do not expand environment values from a registration.
            let status = unsafe {
                RegGetValueW(
                    key.0,
                    name.as_ptr(),
                    null(),
                    RRF_RT_REG_SZ,
                    null_mut(),
                    data.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if status != ERROR_SUCCESS || bytes < 2 || !bytes.is_multiple_of(2) {
                continue;
            }
            if let Some(raw) = data
                .get(..bytes as usize / 2)
                .and_then(|s| s.strip_suffix(&[0]))
                && let Ok(value) = String::from_utf16(raw)
                && let Some(path) = executable(&label, &value)
            {
                result.programs.insert(path);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_is_one_matching_local_path_and_never_a_command_line() {
        let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let expected = root.join(r"Example Tools\demo.exe");
        let path = expected.to_string_lossy();
        assert_eq!(
            executable("Demo.exe", &format!("\"{path}\"")).as_ref(),
            Some(&expected)
        );
        for input in [
            format!("\"{path}\" /remove"),
            format!("{path} --flag"),
            format!("{path}\0.exe"),
            r"\\host\share\demo.exe".into(),
            "demo.exe".into(),
            root.join("other.exe").display().to_string(),
            root.join(r"..\demo.exe").display().to_string(),
        ] {
            assert!(executable("demo.exe", &input).is_none());
        }
    }
}
