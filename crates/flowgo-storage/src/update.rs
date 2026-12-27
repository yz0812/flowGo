//! Embedded and legacy detached manifests. An untrusted directory supplies neither a
//! publisher key nor the executable path. Keep the checked file open through
//! the decision to start the installer.
use super::*;
use flowgo_core::update::Verification;
use flowgo_platform::windows::{ScopedFile, directory_identity, verify_manifest_signature};
use sha2::{Digest, Sha256};
use std::io::{Seek, SeekFrom};

// A release build must explicitly pin its publisher here. The isolated
// installer test supplies an ephemeral key to its own helper instead.
const fn modulus(raw: &str) -> [u8; 384] {
    let bytes = raw.as_bytes();
    assert!(bytes.len() == 768, "expected 3072-bit RSA public modulus");
    let mut out = [0u8; 384];
    let mut n = 0;
    while n < 768 {
        let b = bytes[n];
        let digit = match b {
            b'0'..=b'9' => b - b'0',
            b'A'..=b'F' => b - b'A' + 10,
            b'a'..=b'f' => b - b'a' + 10,
            _ => panic!("expected hexadecimal public modulus"),
        };
        out[n / 2] = out[n / 2] * 16 + digit;
        n += 1;
    }
    assert!(
        out[0] & 128 != 0 && out[383] & 1 != 0,
        "invalid RSA modulus"
    );
    out
}
const KEY: Option<[u8; 384]> = match option_env!("FLOWGO_RELEASE_MODULUS") {
    Some(raw) => Some(modulus(raw)),
    None => None,
};
pub const PUBLISHER: Option<&[u8; 384]> = KEY.as_ref();
const MAX_INSTALLER: u64 = 40_000_000;
const MAX_MANIFEST: u64 = 8192;
const PREFIX: &[u8] = b"flowGo.windows.installer.v1\0";
const EMBEDDED_PREFIX: &[u8] = b"flowGo.windows.embedded.v1\0";
const MAGIC: &[u8; 8] = b"FGOSIG01";

/// Download hint only. The marker does not authenticate the image or manifest.
pub fn has_embedded_marker(image: &[u8]) -> bool {
    image.ends_with(MAGIC)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    product: String,
    platform: String,
    channel: String,
    version: [u32; 3],
    bytes: u64,
    sha256: String,
    program: String,
    notices: String,
    changes: String,
    permissions: String,
}

fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= 180
        && !value.chars().any(|c| {
            c.is_control()
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200e}'|'\u{200f}')
        })
}

impl Manifest {
    fn valid(&self) -> bool {
        self.schema == 1
            && self.product == "flowGo"
            && matches!(self.channel.as_str(), "stable" | "preview")
            && self.platform.len() <= 48
            && self.bytes > 0
            && self.bytes <= MAX_INSTALLER
            && hex(&self.sha256)
            && hex(&self.program)
            && hex(&self.notices)
            && text(&self.changes)
            && text(&self.permissions)
    }
}

fn small(parent: &Path, id: &str, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = ScopedFile::open(parent, id, path)?;
    let size = file.metadata()?.len();
    if size == 0 || size > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(invalid());
    }
    Ok(bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Preview,
}

pub fn release_channel() -> Channel {
    if option_env!("FLOWGO_RELEASE_CHANNEL") == Some("preview") {
        Channel::Preview
    } else {
        Channel::Stable
    }
}

/// A signed online notice is never sufficient to install an executable.
/// The ordinary offline path repeats verification and hashes the actual file.
pub fn signed_notice(
    bytes: &[u8],
    signature: &[u8],
    channel: Channel,
    publisher: &[u8; 384],
) -> io::Result<Verification> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_MANIFEST {
        return Err(invalid());
    }
    let sig: &[u8; 384] = signature.try_into().map_err(|_| invalid())?;
    let stamp = Sha256::new()
        .chain_update(PREFIX)
        .chain_update(bytes)
        .finalize()
        .into();
    if !verify_manifest_signature(publisher, &stamp, sig) {
        return Err(invalid());
    }
    let info: Manifest = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if !info.valid()
        || info.platform != "x86_64-pc-windows-msvc"
        || info.channel
            != match channel {
                Channel::Stable => "stable",
                Channel::Preview => "preview",
            }
    {
        return Err(invalid());
    }
    Ok(Verification {
        version: info.version,
        size: info.bytes,
        trusted: true,
        compatible: true,
        intact: false,
        notes: Some((info.changes, info.permissions)),
    })
}

pub struct Checked {
    _file: ScopedFile,
    report: Verification,
    stamp: [u8; 32],
    manifest: Manifest,
}

impl Checked {
    pub fn report(&self) -> &Verification {
        &self.report
    }

    pub fn stamp(&self) -> [u8; 32] {
        self.stamp
    }

    pub fn matches_payload(&self, version: [u32; 3], program: &str, notices: &str) -> bool {
        self.report.accepted()
            && self.manifest.version == version
            && self.manifest.program == program
            && self.manifest.notices == notices
    }
}

struct Proof {
    bytes: Vec<u8>,
    signature: Option<[u8; 384]>,
    prefix: &'static [u8],
    covered: u64,
}

// NSIS image | manifest | RSA signature | manifest length (u32 LE) | magic.
// Derive the exact signed image boundary from EOF, never from the manifest.
fn embedded(file: &mut ScopedFile, size: u64) -> io::Result<Option<Proof>> {
    const FOOTER: u64 = 4 + MAGIC.len() as u64;
    if size < FOOTER {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(size - FOOTER))?;
    let mut length = [0; 4];
    let mut magic = [0; MAGIC.len()];
    file.read_exact(&mut length)?;
    file.read_exact(&mut magic)?;
    if !has_embedded_marker(&magic) {
        return Ok(None);
    }
    let length = u64::from(u32::from_le_bytes(length));
    let mut signature = [0; 384];
    let trailer = FOOTER + signature.len() as u64 + length;
    if !(1..=MAX_MANIFEST).contains(&length) || size <= trailer {
        return Err(invalid());
    }
    let covered = size - trailer;
    file.seek(SeekFrom::Start(covered))?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes)?;
    file.read_exact(&mut signature)?;
    Ok(Some(Proof {
        bytes,
        signature: Some(signature),
        prefix: EMBEDDED_PREFIX,
        covered,
    }))
}

/// The app also accepts older releases with adjacent full-file signatures.
/// No URL, key, relative path, executable or arguments come from the manifest.
pub fn check(
    installer: &Path,
    current: [u32; 3],
    channel: Channel,
    publisher: Option<&[u8; 384]>,
    active: impl Fn() -> bool,
) -> io::Result<Checked> {
    check_version(installer, current, channel, publisher, active, false)
}

/// The new installer always requires its own embedded proof, even for reinstallation.
pub fn check_install(
    installer: &Path,
    current: [u32; 3],
    channel: Channel,
    publisher: Option<&[u8; 384]>,
) -> io::Result<Checked> {
    check_version(installer, current, channel, publisher, || true, true)
}

fn check_version(
    installer: &Path,
    current: [u32; 3],
    channel: Channel,
    publisher: Option<&[u8; 384]>,
    active: impl Fn() -> bool,
    installing: bool,
) -> io::Result<Checked> {
    if installer
        .extension()
        .is_none_or(|ext| !ext.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid());
    }
    let parent = installer.parent().ok_or_else(invalid)?;
    let id = directory_identity(parent)?;
    let mut file = ScopedFile::open(parent, &id, installer)?;
    let size = file.metadata()?.len();
    if size == 0 || size > MAX_INSTALLER {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let proof = match embedded(&mut file, size)? {
        Some(proof) => proof,
        None if installing => return Err(invalid()),
        None => Proof {
            bytes: small(
                parent,
                &id,
                &installer.with_added_extension("json"),
                MAX_MANIFEST,
            )?,
            signature: small(parent, &id, &installer.with_added_extension("sig"), 384)
                .ok()
                .and_then(|s| s.try_into().ok()),
            prefix: PREFIX,
            covered: size,
        },
    };
    let manifest: Manifest = serde_json::from_slice(&proof.bytes).map_err(|_| invalid())?;
    if !manifest.valid() {
        return Err(invalid());
    }
    let stamp: [u8; 32] = Sha256::new()
        .chain_update(proof.prefix)
        .chain_update(&proof.bytes)
        .finalize()
        .into();
    let trusted = publisher
        .zip(proof.signature.as_ref())
        .is_some_and(|(key, sig)| verify_manifest_signature(key, &stamp, sig));
    let compatible = (manifest.version > current || installing && manifest.version == current)
        && manifest.platform == "x86_64-pc-windows-msvc"
        && match channel {
            Channel::Stable => manifest.channel == "stable",
            Channel::Preview => manifest.channel == "preview",
        };
    let mut buffer = vec![0; 64 * 1024];
    let mut hash = Sha256::new();
    file.rewind()?;
    let mut remaining = proof.covered;
    while remaining > 0 {
        if !active() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let limit = remaining.min(buffer.len() as u64) as usize;
        let n = file.read(&mut buffer[..limit])?;
        if n == 0 {
            return Err(invalid());
        }
        remaining -= n as u64;
        hash.update(&buffer[..n]);
    }
    let intact =
        proof.covered == manifest.bytes && format!("{:x}", hash.finalize()) == manifest.sha256;
    let report = Verification {
        version: manifest.version,
        size,
        trusted,
        compatible,
        intact,
        notes: trusted.then(|| (manifest.changes.clone(), manifest.permissions.clone())),
    };
    Ok(Checked {
        _file: file,
        report,
        stamp,
        manifest,
    })
}

#[cfg(test)]
mod tests;
