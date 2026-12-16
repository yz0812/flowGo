//! Only the three fixed payload names are writable. An archive name is never
//! interpreted as a destination. All source files are read through scoped handles.
use super::*;
use flowgo_platform::windows::ScopedFile;
use sha2::{Digest, Sha256};

const FILES: [(&str, u64); 3] = [
    ("flowgo.exe", 32 << 20),
    ("THIRD-PARTY.txt", 4 << 20),
    ("Uninstall.exe", 12 << 20),
];
const MARKER: &str = "flowgo-release.json";

pub(super) fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: [u32; 3],
    files: [String; 3],
}

impl Release {
    pub fn label(&self) -> String {
        let [a, b, c] = self.version;
        format!("{a}.{b}.{c}")
    }

    pub(super) fn valid(&self) -> bool {
        self.files.iter().all(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    }
}

pub struct Bundle {
    pub(super) release: Release,
    bytes: [Vec<u8>; 3],
}

impl Bundle {
    /// The two expected hashes come from the outer installer. Its own origin
    /// must be checked by the distributor before this boundary. The uninstaller
    /// is generated locally by that installer, then included in future checks.
    pub fn from_installer(
        source: &Path,
        version: [u32; 3],
        program: &str,
        notices: &str,
    ) -> io::Result<Self> {
        let bytes = read_files(source)?;
        let files = bytes.each_ref().map(|file| digest(file));
        if program != files[0] || notices != files[1] {
            return Err(invalid());
        }
        Ok(Self {
            release: Release { version, files },
            bytes,
        })
    }
    pub fn release(&self) -> &Release {
        &self.release
    }

    pub(super) fn read(path: &Path) -> io::Result<Self> {
        let release = marker(path)?;
        let bytes = read_files(path)?;
        if bytes.each_ref().map(|file| digest(file)) != release.files {
            return Err(invalid());
        }
        Ok(Self { release, bytes })
    }

    pub(super) fn stage(&self, path: &Path) -> io::Result<()> {
        fs::create_dir(path)?;
        self.populate(path)
    }

    pub(super) fn populate(&self, path: &Path) -> io::Result<()> {
        let id = directory_identity(path)?;
        let _pin = PinnedDirectory::open(path, &id)?;
        for ((name, _), bytes) in FILES.iter().zip(&self.bytes) {
            write_new(&path.join(name), bytes)?;
        }
        write_new(&path.join(MARKER), &serde_json::to_vec(&self.release)?)?;
        if directory_identity(path)? != id || Self::read(path)?.release != self.release {
            return Err(invalid());
        }
        Ok(())
    }
}

fn read_files(path: &Path) -> io::Result<[Vec<u8>; 3]> {
    let id = directory_identity(path)?;
    let mut files = [const { Vec::new() }; 3];
    for ((name, cap), out) in FILES.iter().zip(&mut files) {
        *out = read_file(path, &id, name, *cap)?;
    }
    Ok(files)
}

fn read_file(path: &Path, id: &str, name: &str, cap: u64) -> io::Result<Vec<u8>> {
    let file = ScopedFile::open(path, id, &path.join(name))?;
    let size = file.metadata()?.len();
    if size == 0 || size > cap {
        return Err(invalid());
    }
    let mut out = Vec::with_capacity(size as usize);
    file.take(cap + 1).read_to_end(&mut out)?;
    if out.len() as u64 != size {
        return Err(invalid());
    }
    Ok(out)
}

fn check_names(path: &Path) -> io::Result<()> {
    directory_identity(path)?;
    for entry in fs::read_dir(path)? {
        let name = entry?.file_name();
        if name != MARKER && !FILES.iter().any(|(n, _)| name == *n) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    Ok(())
}

fn marker(path: &Path) -> io::Result<Release> {
    check_names(path)?;
    let release: Release =
        serde_json::from_slice(&read(&path.join(MARKER))?).map_err(|_| invalid())?;
    if !release.valid() {
        return Err(invalid());
    }
    Ok(release)
}

pub(super) fn installed(path: &Path) -> io::Result<Option<Release>> {
    if !exists(path)? {
        return Ok(None);
    }
    directory_identity(path)?;
    if fs::read_dir(path)?.next().is_none() {
        return Ok(None);
    }
    Ok(Some(Bundle::read(path)?.release))
}

/// Retry after interrupted cleanup only when every remaining file is recognized.
pub(super) fn discard(path: &Path, expected: &Release) -> io::Result<()> {
    if !exists(path)? {
        return Ok(());
    }
    check_names(path)?;
    let id = directory_identity(path)?;
    if exists(&path.join(MARKER))? && marker(path)? != *expected {
        return Err(invalid());
    }
    for ((name, cap), hash) in FILES.iter().zip(&expected.files) {
        if exists(&path.join(name))? && digest(&read_file(path, &id, name, *cap)?) != *hash {
            return Err(invalid());
        }
    }
    for (name, _) in FILES {
        remove(&path.join(name))?;
    }
    remove(&path.join(MARKER))?;
    fs::remove_dir(path)
}
