//! Use only a single, explicitly named flowGo generic credential at child creation.
//! No enumeration, writes, fallback to other targets or diagnostic output.
use std::{io, process::Command, ptr};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn target(reference: &str) -> io::Result<Vec<u16>> {
    if reference.is_empty()
        || reference.len() > 128
        || matches!(reference, "." | "..")
        || !reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(invalid());
    }
    Ok(format!("flowGo/{reference}")
        .encode_utf16()
        .chain([0])
        .collect())
}

struct Record(*mut CREDENTIALW);
impl Drop for Record {
    fn drop(&mut self) {
        // SAFETY: the non-null single allocation is owned by this guard.
        unsafe { CredFree(self.0.cast()) };
    }
}

#[cfg(test)]
fn set_text(child: &mut Command, variable: &str, bytes: &[u8]) -> io::Result<()> {
    child.env(variable, decode_text(bytes)?);
    Ok(())
}
fn decode_text(bytes: &[u8]) -> io::Result<String> {
    let (pairs, tail) = bytes.as_chunks::<2>();
    if pairs.is_empty() || !tail.is_empty() {
        return Err(invalid());
    }
    let units = pairs.iter().copied().map(u16::from_le_bytes);
    let mut text = String::with_capacity(bytes.len() * 2);
    for ch in char::decode_utf16(units) {
        let ch = ch.map_err(|_| invalid())?;
        if ch == '\0' {
            return Err(invalid());
        }
        text.push(ch);
    }
    Ok(text)
}

/// Passwords are interpreted as UTF-16LE, without a terminating NUL.
pub fn set_profile_credential(
    child: &mut Command,
    variable: &str,
    reference: &str,
) -> io::Result<()> {
    if variable.is_empty()
        || variable.len() > 128
        || variable.eq_ignore_ascii_case("PATH")
        || variable.as_bytes()[0].is_ascii_digit()
        || !variable
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid());
    }
    let text = credential(reference)?;
    child.env(variable, text);
    Ok(())
}
pub fn model_credential(reference: &str) -> io::Result<String> {
    credential(&format!("ai-{reference}"))
}
fn credential(reference: &str) -> io::Result<String> {
    let name = target(reference)?;
    let mut record = ptr::null_mut();
    // SAFETY: name is terminated and record is a writable output pointer.
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut record) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if record.is_null() {
        return Err(invalid());
    }
    let guard = Record(record);
    // SAFETY: record and blob are borrowed only until the guard frees the single buffer.
    let data = unsafe { &*guard.0 };
    if data.Type != CRED_TYPE_GENERIC
        || data.CredentialBlob.is_null()
        || data.CredentialBlobSize > CRED_MAX_CREDENTIAL_BLOB_SIZE
    {
        return Err(invalid());
    }
    // SAFETY: the API reports the blob length in bytes. No alignment is assumed.
    let bytes = unsafe {
        std::slice::from_raw_parts(data.CredentialBlob, data.CredentialBlobSize as usize)
    };
    decode_text(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_scoped_names_and_complete_utf16_text_are_accepted() {
        for key in ["", "..", "../other", "domain/name", "demo\\other", "demo\0"] {
            assert!(target(key).is_err());
        }
        assert_eq!(
            String::from_utf16(&target("demo-1").unwrap()).unwrap(),
            "flowGo/demo-1\0"
        );
        let mut child = Command::new("fixture");
        for bytes in [&[][..], &[1], &[0, 0], &[0, 216]] {
            assert!(set_text(&mut child, "DEMO", bytes).is_err());
        }
        let bytes = "合成样例"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        set_text(&mut child, "DEMO", &bytes).unwrap();
        assert_eq!(child.get_envs().next().unwrap().1.unwrap(), "合成样例");
    }
}
