//! Single writer and replace-on-commit preferences in the current user's data directory.
#![forbid(unsafe_code)]
use flowgo_core::Preferences;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub struct Instance(File);
impl Instance {
    pub fn acquire(root: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(root)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("desktop.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    preferences: Preferences,
}

const MAX_BYTES: u64 = 4 * 1024 * 1024;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn parse(bytes: &[u8]) -> io::Result<Document> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let mut doc: Document = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    match doc.version {
        0 => doc.version = 1, // Pre-release settings without the new optional fields.
        1 => (),
        _ => return Err(io::ErrorKind::Unsupported.into()),
    }
    let p = &doc.preferences;
    if p.folders.iter().any(|x| !x.is_absolute())
        || p.history.len() > 200
        || p.favorites.iter().any(String::is_empty)
        || p.aliases
            .iter()
            .any(|(a, v)| a.trim().is_empty() || v.is_empty())
    {
        return Err(invalid());
    }
    Ok(doc)
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Keep the old document intact until the replacement has been flushed.
/// A crashed writer only leaves an unreferenced temporary file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = File::create_new(&temp)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub struct Store {
    path: PathBuf,
}
impl Store {
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join("config").join("settings.json"),
        }
    }
    pub fn load(&self) -> io::Result<Preferences> {
        match read(&self.path) {
            Ok(bytes) => Ok(parse(&bytes)?.preferences),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Preferences::default()),
            Err(e) => Err(e),
        }
    }
    pub fn previous(&self) -> io::Result<Preferences> {
        Ok(parse(&read(&self.path.with_extension("previous"))?)?.preferences)
    }
    pub fn save(&self, p: &Preferences) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&Document {
            version: 1,
            preferences: p.clone(),
        })?;
        parse(&bytes)?;
        fs::create_dir_all(self.path.parent().unwrap())?;
        match read(&self.path) {
            Ok(old) => {
                parse(&old)?;
                if old == bytes {
                    return Ok(());
                }
                atomic_write(&self.path.with_extension("previous"), &old)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        atomic_write(&self.path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_instance_releases_on_drop() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let first = Instance::acquire(&dir)?.unwrap();
        assert!(Instance::acquire(&dir)?.is_none());
        drop(first);
        drop(Instance::acquire(&dir)?.unwrap());
        fs::remove_file(dir.join("desktop.lock"))?;
        fs::remove_dir(dir)
    }
    #[test]
    fn migration_and_rollback_do_not_overwrite_invalid_or_future_settings() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        fs::create_dir_all(dir.join("config"))?;
        fs::write(
            &store.path,
            br#"{"version":0,"preferences":{"private":true}}"#,
        )?;
        let mut p = store.load()?;
        assert!(p.private && !p.autostart);
        p.onboarded = true;
        store.save(&p)?;
        assert_eq!(store.load()?, p);
        assert!(!store.previous()?.onboarded);
        fs::write(store.path.with_extension("tmp"), b"partial")?;
        assert_eq!(store.load()?, p);
        for data in ["bad", r#"{"version":55,"preferences":{}}"#] {
            fs::write(&store.path, data)?;
            assert!(store.load().is_err() && store.save(&p).is_err());
            assert_eq!(fs::read_to_string(&store.path)?, data);
        }
        for ext in ["json", "previous", "tmp"] {
            fs::remove_file(store.path.with_extension(ext))?;
        }
        fs::remove_dir(dir.join("config"))?;
        fs::remove_dir(dir)
    }
}
