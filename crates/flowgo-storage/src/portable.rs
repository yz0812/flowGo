//! Compare the selected directory and the previewed bytes again on confirmation.
use super::*;
use flowgo_core::portable::DisplayProfile;
use flowgo_platform::windows::{DisplayDirectory, directory_identity};
use sha2::{Digest, Sha256};

/// Only the portable executable uses this namespace. No identifier from a
/// removable document can select another profile or the installed app's lock.
pub fn private_root(base: &Path, program: &Path) -> io::Result<PathBuf> {
    if !program
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("flowgo-portable.exe"))
    {
        return Ok(base.join("flowGo"));
    }
    let folder = program.parent().ok_or_else(invalid)?;
    let medium = DisplayDirectory::open(folder)?;
    let mut key = Sha256::new();
    key.update(medium.identity());
    key.update([0]);
    key.update(folder.to_str().ok_or_else(invalid)?);
    let common = base.join("flowGo");
    let container = common.join("portable");
    directory_identity(base)?;
    let root = container.join(format!("{:x}", key.finalize()));
    for dir in [&common, &container, &root] {
        match fs::create_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            r => r?,
        }
        directory_identity(dir)?;
    }
    Ok(root)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    display: DisplayProfile,
}

pub struct DisplayReview {
    path: PathBuf,
    id: String,
    bytes: Option<Vec<u8>>,
    profile: Option<DisplayProfile>,
}

fn profile_bytes(dir: &DisplayDirectory) -> io::Result<Option<Vec<u8>>> {
    match dir.read_profile() {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl DisplayReview {
    pub fn inspect(path: &Path) -> io::Result<Self> {
        let dir = DisplayDirectory::open(path)?;
        if path.join("flowgo-release.json").try_exists()? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let bytes = profile_bytes(&dir)?;
        let profile = match &bytes {
            None => None,
            Some(bytes) => {
                let doc: Document = serde_json::from_slice(bytes).map_err(|_| invalid())?;
                if doc.version != 1 {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                Some(doc.display)
            }
        };
        // Only the random probe is removed. Do not change an existing profile.
        let probe = path.join(format!(".flowgo-probe-{}.tmp", Uuid::new_v4().simple()));
        let mut file = File::create_new(&probe)?;
        let result = file.write_all(b"flowGo").and_then(|_| file.sync_all());
        drop(file);
        fs::remove_file(probe)?;
        result?;
        Ok(Self {
            path: path.into(),
            id: dir.identity().to_owned(),
            bytes,
            profile,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn display(&self) -> Option<DisplayProfile> {
        self.profile
    }

    fn verify(&self) -> io::Result<DisplayDirectory> {
        let dir = DisplayDirectory::open(&self.path)?;
        if dir.identity() != self.id
            || profile_bytes(&dir)? != self.bytes
            || self.path.join("flowgo-release.json").try_exists()?
        {
            return Err(invalid());
        }
        Ok(dir)
    }
    pub fn load(&self) -> io::Result<DisplayProfile> {
        self.verify()?;
        self.profile.ok_or_else(invalid)
    }

    pub fn save(&self, p: DisplayProfile) -> io::Result<()> {
        self.save_if(p, || true)
    }

    pub fn save_if(&self, p: DisplayProfile, current: impl FnOnce() -> bool) -> io::Result<()> {
        let dir = self.verify()?;
        let path = dir.profile();
        let bytes = serde_json::to_vec_pretty(&Document {
            version: 1,
            display: p,
        })?;
        atomic_write_with(
            &path,
            |f| f.write_all(&bytes),
            || self.verify().is_ok() && current(),
        )?;
        if dir.read_profile()? != bytes {
            return Err(invalid());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
