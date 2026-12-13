//! Resolve packaged apps through the Windows AppsFolder. Activation is a
//! separate operation, with no command line, after a fresh identity check.
use super::shortcut::apartment;
use std::{collections::BTreeMap, io};
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::{
            AO_NONE, ApplicationActivationManager, BHID_EnumItems, FOLDERID_AppsFolder,
            IApplicationActivationManager, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
            SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY,
            SIGDN_PARENTRELATIVEPARSING,
        },
    },
    core::{HSTRING, PCWSTR},
};

pub fn valid_package_id(id: &str) -> bool {
    let Some((family, app)) = id.split_once('!') else {
        return false;
    };
    let Some((name, publisher)) = family.rsplit_once('_') else {
        return false;
    };
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    };
    id.len() <= 130
        && token(name)
        && publisher.len() == 13
        && publisher.bytes().all(|c| c.is_ascii_alphanumeric())
        && token(app)
}

fn name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: a successful call returns one COM-owned, NUL-terminated string.
    // Copy it before releasing it, including on UTF-16 conversion failure.
    unsafe {
        let value = item.GetDisplayName(kind).ok()?;
        if value.is_null() {
            return None;
        }
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.as_ptr().cast()));
        text
    }
}

pub fn packaged_apps(current: impl Fn() -> bool) -> io::Result<BTreeMap<String, String>> {
    let _guard = apartment()?;
    // SAFETY: fixed system folder, default user, interfaces live only on this thread.
    let entries: IEnumShellItems = unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .map_err(io::Error::other)?;
        folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(io::Error::other)?
    };
    let mut result = BTreeMap::new();
    for _ in 0..8192 {
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut item = [None];
        let mut fetched = 0;
        // SAFETY: one initialized output slot and a valid count, both scoped to this call.
        unsafe { entries.Next(&mut item, Some(&mut fetched)) }.map_err(io::Error::other)?;
        if fetched == 0 {
            return Ok(result);
        }
        if let Some(item) = item[0].as_ref()
            && let Some(id) = name(item, SIGDN_PARENTRELATIVEPARSING)
            && valid_package_id(&id)
            && let Some(title) = name(item, SIGDN_NORMALDISPLAY)
            && !title.trim().is_empty()
            && !title.chars().any(char::is_control)
        {
            result.insert(id, title.chars().take(256).collect());
        }
    }
    Err(io::ErrorKind::FileTooLarge.into())
}

fn resolve(id: &str) -> io::Result<()> {
    if !valid_package_id(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
    // SAFETY: the fixed namespace is followed by exactly one validated component.
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(&path, None) }.map_err(io::Error::other)?;
    if name(&item, SIGDN_PARENTRELATIVEPARSING).as_deref() != Some(id) {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(())
}

pub fn verify_package(id: &str) -> io::Result<()> {
    let _guard = apartment()?;
    resolve(id)
}

pub fn activate_package(id: &str) -> io::Result<()> {
    let _guard = apartment()?;
    resolve(id)?;
    // SAFETY: known activation manager class. The ID remains live for the
    // call, no arguments are passed and no command interpreter is involved.
    unsafe {
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_INPROC_SERVER)
                .map_err(io::Error::other)?;
        manager
            .ActivateApplication(&HSTRING::from(id), PCWSTR::null(), AO_NONE)
            .map_err(io::Error::other)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_ids_are_not_file_or_shell_commands() {
        let id = "Fixture.Test_abcdefghijklm!Entry";
        assert!(valid_package_id(id));
        for bad in [
            "demo.exe",
            "shell:AppsFolder",
            "a!b",
            "App_abcdefghijklm!one!two",
            &format!(r"{id}\path"),
            &format!("{id} --open"),
            &format!("{id}\0"),
        ] {
            assert!(!valid_package_id(bad));
        }
    }
}
