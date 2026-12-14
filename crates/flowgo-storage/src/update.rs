//! Local, detached release notes. An untrusted directory supplies neither a
//! publisher key nor the executable path. Keep the checked file open through
//! the decision to start the installer.
use super::*;
use flowgo_core::update::Verification;
use flowgo_platform::windows::{ScopedFile, directory_identity, verify_manifest_signature};
use sha2::{Digest, Sha256};

// A release build must explicitly pin its publisher here. The isolated
// installer test supplies an ephemeral key to its own helper instead.
pub const PUBLISHER: Option<&[u8; 384]> = None;
const MAX_INSTALLER: u64 = 40_000_000;
const PREFIX: &[u8] = b"flowGo.windows.installer.v1\0";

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

/// The companion files are named after the explicitly selected installer.
/// No URL, key, relative path, executable or arguments come from the manifest.
pub fn check(
    installer: &Path,
    current: [u32; 3],
    channel: Channel,
    publisher: Option<&[u8; 384]>,
    active: impl Fn() -> bool,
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
    let bytes = small(parent, &id, &installer.with_added_extension("json"), 8192)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !manifest.valid() {
        return Err(invalid());
    }
    let stamp: [u8; 32] = Sha256::new()
        .chain_update(PREFIX)
        .chain_update(&bytes)
        .finalize()
        .into();
    let trusted = publisher.is_some_and(|key| {
        small(parent, &id, &installer.with_added_extension("sig"), 384)
            .ok()
            .and_then(|s| <[u8; 384]>::try_from(s).ok())
            .is_some_and(|sig| verify_manifest_signature(key, &stamp, &sig))
    });
    let compatible = manifest.version > current
        && manifest.platform == "x86_64-pc-windows-msvc"
        && match channel {
            Channel::Stable => manifest.channel == "stable",
            Channel::Preview => manifest.channel == "preview",
        };
    let mut buffer = vec![0; 64 * 1024];
    let mut hash = Sha256::new();
    let mut remaining = size;
    while remaining > 0 {
        if !active() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = file.read(&mut buffer)?;
        if n == 0 || n as u64 > remaining {
            return Err(invalid());
        }
        remaining -= n as u64;
        hash.update(&buffer[..n]);
    }
    let intact = size == manifest.bytes && format!("{:x}", hash.finalize()) == manifest.sha256;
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
