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

fn resolve(id: &str) -> io::Result<IShellItem> {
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
    Ok(item)
}

pub(super) fn alias_icon(file: &std::fs::File) -> io::Result<super::Region> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Storage::FileSystem::MAXIMUM_REPARSE_DATA_BUFFER_SIZE,
        System::{IO::DeviceIoControl, Ioctl::FSCTL_GET_REPARSE_POINT},
    };
    let mut data = [0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize];
    let mut bytes = 0;
    // SAFETY: synchronous query on the pinned reparse point itself. The buffer
    // and byte count remain writable until DeviceIoControl returns.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            std::ptr::null(),
            0,
            data.as_mut_ptr().cast(),
            data.len() as u32,
            &mut bytes,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let id = alias_id(&data[..bytes as usize]).ok_or(io::ErrorKind::PermissionDenied)?;
    package_icon(&id)
}

fn alias_id(data: &[u8]) -> Option<String> {
    use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_APPEXECLINK;
    // REPARSE_DATA_BUFFER header, then v3 family, AUMID and target.
    // Only use the verified AppsFolder identity. Never follow the target path.
    let header = data.first_chunk::<8>()?;
    let payload = &data[8..];
    if header[..4] != IO_REPARSE_TAG_APPEXECLINK.to_le_bytes()
        || u16::from_le_bytes([header[4], header[5]]) as usize != payload.len()
    {
        return None;
    }
    let (words, rest) = payload.strip_prefix(&3u32.to_le_bytes())?.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let mut fields = words.split(|word| *word == [0, 0]);
    let mut next_string = || {
        let units = fields.next()?.iter().copied().map(u16::from_le_bytes);
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    let family = next_string()?;
    let id = next_string()?;
    let target = fields.next()?;
    if target.is_empty() || fields.next().is_none() {
        return None;
    }
    (valid_package_id(&id) && id.split_once('!')?.0 == family).then_some(id)
}

pub fn package_icon(id: &str) -> io::Result<super::Region> {
    use windows::{
        Win32::{
            Foundation::SIZE,
            UI::Shell::{IShellItemImageFactory, SIIGBF_ICONONLY},
        },
        core::Interface,
    };
    use windows_sys::Win32::Graphics::Gdi::*;
    let _guard = apartment()?;
    let factory: IShellItemImageFactory = resolve(id)?.cast().map_err(io::Error::other)?;
    // SAFETY: use only the verified AppsFolder identity. GetImage returns an owned
    // HBITMAP. Read a bounded top-down BGRA copy and release it before returning.
    unsafe {
        let bitmap = factory
            .GetImage(SIZE { cx: 256, cy: 256 }, SIIGBF_ICONONLY)
            .map_err(io::Error::other)?
            .0;
        let mut desc = BITMAP::default();
        if GetObjectW(
            bitmap,
            size_of::<BITMAP>() as i32,
            (&mut desc as *mut BITMAP).cast(),
        ) == 0
            || !(1..=512).contains(&desc.bmWidth)
            || !(1..=512).contains(&desc.bmHeight)
        {
            DeleteObject(bitmap);
            return Err(io::ErrorKind::InvalidData.into());
        }
        let (w, h) = (desc.bmWidth, desc.bmHeight);
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(std::ptr::null_mut());
        let ok = !dc.is_null()
            && GetDIBits(
                dc,
                bitmap,
                0,
                h as u32,
                rgba.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            ) == h;
        if !dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        DeleteObject(bitmap);
        if !ok || !rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            let a = u16::from(pixel[3]);
            for c in &mut pixel[..3] {
                *c = (u16::from(*c) * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            }
        }
        Ok(super::Region {
            width: w as u32,
            height: h as u32,
            rgba,
        })
    }
}

pub fn verify_package(id: &str) -> io::Result<()> {
    let _guard = apartment()?;
    resolve(id).map(drop)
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
    fn alias_requires_matching_package_and_valid_reparse_data() {
        use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_APPEXECLINK;
        let family = "Fixture.Test_abcdefghijklm";
        let id = format!("{family}!Editor");
        let record = |app: &str| {
            let mut data = IO_REPARSE_TAG_APPEXECLINK.to_le_bytes().to_vec();
            data.extend([0; 4]);
            data.extend(3u32.to_le_bytes());
            let strings = format!("{family}\0{app}\0ignored.exe\0");
            data.extend(strings.encode_utf16().flat_map(u16::to_le_bytes));
            let size = (data.len() - 8) as u16;
            data[4..6].copy_from_slice(&size.to_le_bytes());
            data
        };
        let mut data = record(&id);
        assert_eq!(alias_id(&data).as_ref(), Some(&id));
        assert!(alias_id(&record("Other_abcdefghijklm!Editor")).is_none());
        assert!(alias_id(&record(&format!("{id} --open"))).is_none());
        for len in 0..data.len() {
            assert!(alias_id(&data[..len]).is_none());
        }
        for offset in [0, 8, 12, data.len() - 1] {
            data[offset] ^= 1;
            assert!(alias_id(&data).is_none());
            data[offset] ^= 1;
        }
    }

    #[test]
    #[ignore = "requires enabled Windows Terminal, Paint and Snipping Tool aliases"]
    fn installed_alias_icons_match_apps_folder() {
        let root = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
            .join(r"Microsoft\WindowsApps");
        for (name, app) in [
            ("wt.exe", "WindowsTerminal"),
            ("mspaint.exe", "Paint"),
            ("SnippingTool.exe", "ScreenSketch"),
        ] {
            let actual = super::super::launcher_icon(&root.join(name))
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            let expected = package_icon(&format!("Microsoft.{app}_8wekyb3d8bbwe!App")).unwrap();
            assert!(actual.rgba == expected.rgba, "{name}");
        }
    }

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
