//! Read the signing certificate from the same provider state that verified the file.
use super::{directory_identity, shell, version_info};
use std::{os::windows::io::AsRawHandle, path::Path};
use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, Security::WinTrust::*};

/// Pin the executable and parents while checking the expected file identity,
/// embedded Authenticode signature and product. Never fetch certificates online.
pub fn verified_product(path: &Path, expected: &str) -> Option<(Vec<u8>, String)> {
    let root = path.parent()?;
    let _parents = shell::pin_parents(root, &directory_identity(root).ok()?, path).ok()?;
    let file = shell::checked_data(path).ok()?;
    let info = shell::file_info(&file).ok()?;
    if shell::identity_from_info(info, false).ok()? != expected {
        return None;
    }
    let name = shell::wide(path.as_os_str()).ok()?;
    let mut input = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut input },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: the path, file and input are live through CLOSE, even on failure.
    // All borrowed provider pointers expire at CLOSE. Copy the leaf DER first.
    let cert = unsafe {
        let data = (&raw mut trust).cast();
        let status = WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, data);
        let read_signer = || {
            if status != 0 || trust.hWVTStateData.is_null() {
                return None;
            }
            let provider = WTHelperProvDataFromStateData(trust.hWVTStateData);
            provider.as_ref()?;
            let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
            if signer.as_ref()?.dwError != 0 {
                return None;
            }
            let leaf = WTHelperGetProvCertFromChain(signer, 0)
                .as_ref()?
                .pCert
                .as_ref()?;
            let len = leaf.cbCertEncoded as usize;
            if leaf.pbCertEncoded.is_null() || !(1..=65536).contains(&len) {
                return None;
            }
            Some(std::slice::from_raw_parts(leaf.pbCertEncoded, len).to_vec())
        };
        let result = read_signer();
        trust.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut trust).cast());
        result?
    };
    let product = version_info(path).product;
    (!product.is_empty()).then_some((cert, product))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::file_identity;

    #[test]
    fn rejects_unsigned_executable() {
        let path = std::env::current_exe().unwrap();
        assert!(verified_product(&path, &file_identity(&path).unwrap()).is_none());
    }

    #[test]
    #[ignore = "requires FLOWGO_SIGNED_EXE with a locally trusted embedded signature"]
    fn known_signed_executable() {
        let path = std::path::PathBuf::from(std::env::var_os("FLOWGO_SIGNED_EXE").unwrap());
        let id = file_identity(&path).unwrap();
        assert!(verified_product(&path, "app:other").is_none());
        let (cert, name) = verified_product(&path, &id).unwrap();
        assert!(!cert.is_empty() && !name.is_empty());
    }
}
