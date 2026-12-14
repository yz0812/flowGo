//! Verify a pre-hashed flowGo manifest using a configured RSA-3072 public
//! modulus, exponent 65537, SHA-256 and a 32-byte PSS salt.
use std::ptr::{null, null_mut};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_PAD_PSS, BCRYPT_PSS_PADDING_INFO, BCRYPT_RSA_ALGORITHM, BCRYPT_RSAPUBLIC_BLOB,
    BCRYPT_RSAPUBLIC_MAGIC, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptDestroyKey, BCryptImportKeyPair, BCryptOpenAlgorithmProvider, BCryptVerifySignature,
};

pub fn verify_manifest_signature(
    modulus: &[u8; 384],
    hash: &[u8; 32],
    signature: &[u8; 384],
) -> bool {
    if modulus[0] & 128 == 0 || modulus[383] & 1 == 0 {
        return false;
    }
    // BCRYPT_RSAKEY_BLOB consists of six ULONGs followed by the unsigned
    // big-endian exponent and modulus. The RSA private sizes must be zero.
    let mut blob = Vec::with_capacity(24 + 3 + 384);
    for value in [BCRYPT_RSAPUBLIC_MAGIC, 3072, 3, 384, 0, 0] {
        blob.extend_from_slice(&value.to_le_bytes());
    }
    blob.extend_from_slice(&[1, 0, 1]);
    blob.extend_from_slice(modulus);
    let mut algorithm = null_mut();
    let mut key = null_mut();
    let padding = BCRYPT_PSS_PADDING_INFO {
        pszAlgId: BCRYPT_SHA256_ALGORITHM,
        cbSalt: 32,
    };
    // SAFETY: only the system's RSA provider is opened. All input buffers and
    // padding remain valid throughout the synchronous calls. Handles are
    // destroyed in reverse order, only after successful initialization.
    unsafe {
        if BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_RSA_ALGORITHM, null(), 0) != 0 {
            return false;
        }
        let imported = BCryptImportKeyPair(
            algorithm,
            null_mut(),
            BCRYPT_RSAPUBLIC_BLOB,
            &mut key,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        ) == 0;
        let accepted = imported
            && BCryptVerifySignature(
                key,
                (&raw const padding).cast(),
                hash.as_ptr(),
                32,
                signature.as_ptr(),
                384,
                BCRYPT_PAD_PSS,
            ) == 0;
        if imported {
            BCryptDestroyKey(key);
        }
        BCryptCloseAlgorithmProvider(algorithm, 0);
        accepted
    }
}
