//! Per-user DPAPI. Do not request interactive credentials or use machine scope.
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

fn transform(data: &[u8], context: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: bytes
                .len()
                .try_into()
                .map_err(|_| io::ErrorKind::InvalidInput)?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }
    let source = blob(data)?;
    let context = blob(context)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both input slices are borrowed for the synchronous operation. DPAPI
    // allocates the validated output, which is copied and freed with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &source,
                null(),
                &context,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                &context,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        if !protect {
            for i in 0..output.cbData as usize {
                std::ptr::write_volatile(output.pbData.add(i), 0);
            }
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

pub fn protect_local(data: &[u8], context: &[u8]) -> io::Result<Vec<u8>> {
    transform(data, context, true)
}
pub fn unprotect_local(data: &[u8], context: &[u8]) -> io::Result<Vec<u8>> {
    transform(data, context, false)
}

#[test]
fn local_roundtrip_requires_same_context_and_intact_bytes() {
    let data = b"sample content";
    let mut bytes = protect_local(data, b"context-A").unwrap();
    assert!(!bytes.windows(data.len()).any(|part| part == data));
    assert_eq!(unprotect_local(&bytes, b"context-A").unwrap(), data);
    assert!(unprotect_local(&bytes, b"context-B").is_err());
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(unprotect_local(&bytes, b"context-A").is_err());
}
