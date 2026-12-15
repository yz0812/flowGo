//! Resolve the actual user folders, including redirected locations, without creating them.
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
        FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Programs,
        FOLDERID_RoamingAppData, FOLDERID_Startup, FOLDERID_System, FOLDERID_Videos,
        KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
    },
};

pub enum KnownFolder {
    Pictures,
    Videos,
    Music,
    Startup,
    Profile,
    Desktop,
    Documents,
    Downloads,
    LocalAppData,
    RoamingAppData,
    System,
    Programs,
}

pub fn known_folder(folder: KnownFolder) -> Option<String> {
    let _apartment = super::shortcut::apartment().ok()?;
    let id = match folder {
        KnownFolder::Pictures => FOLDERID_Pictures,
        KnownFolder::Videos => FOLDERID_Videos,
        KnownFolder::Music => FOLDERID_Music,
        KnownFolder::Startup => FOLDERID_Startup,
        KnownFolder::Profile => FOLDERID_Profile,
        KnownFolder::Desktop => FOLDERID_Desktop,
        KnownFolder::Documents => FOLDERID_Documents,
        KnownFolder::Downloads => FOLDERID_Downloads,
        KnownFolder::LocalAppData => FOLDERID_LocalAppData,
        KnownFolder::Programs => FOLDERID_Programs,
        KnownFolder::System => FOLDERID_System,
        KnownFolder::RoamingAppData => FOLDERID_RoamingAppData,
    };
    // SAFETY: the successful call returns a COM-allocated, NUL-terminated path.
    // Copy the path and release its allocation even when conversion fails.
    unsafe {
        let path = SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None).ok()?;
        if path.is_null() {
            return None;
        }
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.as_ptr().cast()));
        text
    }
}
