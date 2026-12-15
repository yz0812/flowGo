//! Inspect both local and catalog envelopes off the UI thread. The signature
//! covers the original payload bytes, including unknown fields and whitespace.
//! A correct signature proves key possession, not trust in its owner.
use super::*;

const PREFIX: &[u8] = b"flowGo.windows.extension.v1\0";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Signed {
    payload: String,
    modulus: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Signed(Signed),
    Legacy(Package),
}

#[derive(Clone)]
pub(in crate::desktop::studio) struct Candidate {
    pub(super) package: Package,
    pub(super) signer: Option<String>,
    pub(super) origin: market::Origin,
    pub(super) rollback: bool,
}

fn invalid_signature() -> String {
    l(
        "扩展签名无效，已拒绝载入。请核对包来源和内容。",
        "Invalid extension signature. Check the package and source.",
    )
    .into()
}

fn decode(value: &str) -> R<[u8; 384]> {
    if value.len() != 768 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid_signature());
    }
    let mut data = [0; 384];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| invalid_signature())?;
    }
    Ok(data)
}

pub(super) fn verify(prefix: &[u8], payload: &str, modulus: &str, signature: &str) -> R<String> {
    let key = decode(modulus)?;
    let signature = decode(signature)?;
    let digest = Sha256::new()
        .chain_update(prefix)
        .chain_update(payload.as_bytes())
        .finalize()
        .into();
    if !windows::verify_manifest_signature(&key, &digest, &signature) {
        return Err(invalid_signature());
    }
    Ok(format!("{:x}", Sha256::digest(key)))
}

impl Signed {
    pub(super) fn inspect(self) -> R<Candidate> {
        let signer = verify(PREFIX, &self.payload, &self.modulus, &self.signature)?;
        let package = serde_json::from_str(&self.payload).map_err(|_| bad())?;
        Ok(Candidate {
            package,
            signer: Some(signer),
            rollback: false,
            origin: market::Origin::Local,
        })
    }
}

impl Entry {
    fn inspect(self) -> R<Candidate> {
        match self {
            Self::Legacy(package) => Ok(Candidate {
                package,
                signer: None,
                rollback: false,
                origin: market::Origin::Local,
            }),
            Self::Signed(s) => s.inspect(),
        }
    }
}

pub(super) fn inspect(bytes: &[u8]) -> R<Candidate> {
    serde_json::from_slice::<Entry>(bytes)
        .map_err(|_| bad())?
        .inspect()
}

pub(super) fn legacy_catalog(bytes: &[u8], t: &Ticket) -> R<Vec<Candidate>> {
    let entries: Vec<Entry> = serde_json::from_slice(bytes).map_err(|_| bad())?;
    if entries.len() > 128 {
        return Err(bad());
    }
    entries
        .into_iter()
        .map(|entry| {
            if !t.current() {
                return Err(bad());
            }
            let mut candidate = entry.inspect()?;
            candidate.package.validate_manifest()?;
            candidate.origin = market::Origin::Legacy;
            Ok(candidate)
        })
        .collect()
}

impl Candidate {
    pub(super) fn verify_pin(&self, installed: Option<&Installed>, typed: &str) -> R<()> {
        match (
            installed.and_then(|e| e.signer.as_deref()),
            self.signer.as_deref(),
        ) {
            (Some(trusted), incoming) if Some(trusted) != incoming => Err(l(
                "该扩展已绑定发布者。拒绝未签名或使用其他密钥的版本。",
                "This extension is pinned. Unsigned versions and different keys are rejected.",
            )
            .into()),
            (None, Some(fingerprint)) if !fingerprint.eq_ignore_ascii_case(typed.trim()) => Err(l(
                "请从独立可信渠道取得发布者的 64 位十六进制指纹，并核对输入。",
                "Enter the 64-digit hex publisher fingerprint from an independent trusted source.",
            )
            .into()),
            _ => Ok(()),
        }
    }
}
