//! Local recovery snapshots are reconstructed from a small allowlist. They
//! cannot restore execution privileges, file scopes, or a history archive.
use super::*;
use flowgo_core::recovery::{Mode, Summary};
use flowgo_platform::windows::{ScopedFile, directory_identity};
use std::{
    os::windows::fs::MetadataExt,
    time::{SystemTime, UNIX_EPOCH},
};

const KEEP: usize = 5;

pub(super) fn projection(p: &Preferences) -> Preferences {
    let allowed = |id: &str| !flowgo_core::launch::is_profile(id) && !id.starts_with("temporary:");
    let mut safe = Preferences {
        onboarded: p.onboarded,
        home: p.home,
        appearance: p.appearance,
        language: p.language,
        accent: p.accent,
        hide_on_blur: p.hide_on_blur,
        shortcut: p.shortcut,
        collection: p.collection.clone(),
        favorites: p.favorites.clone(),
        aliases: p.aliases.clone(),
        alias_defaults: p.alias_defaults.clone(),
        ..Preferences::safe_start()
    };
    safe.favorites.retain(|id| allowed(id));
    safe.collection.labels.retain(|id, _| allowed(id));
    safe.aliases.retain(|_, ids| {
        ids.retain(|id| allowed(id));
        !ids.is_empty()
    });
    safe.prune_alias_defaults();
    safe
}

pub(super) fn read_local(path: &Path) -> io::Result<(Vec<u8>, SystemTime)> {
    let parent = path.parent().ok_or_else(invalid)?;
    let identity = directory_identity(parent)?;
    let file = ScopedFile::open(parent, &identity, path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_BYTES {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid());
    }
    Ok((bytes, meta.modified()?))
}

pub(super) fn managed_name(name: &str) -> bool {
    let Some((stamp, id)) = name
        .strip_prefix("settings-")
        .and_then(|n| n.strip_suffix(".json"))
        .and_then(|n| n.split_once('-'))
    else {
        return false;
    };
    stamp.len() == 20
        && stamp.bytes().all(|b| b.is_ascii_digit())
        && id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn archives(dir: &Path) -> io::Result<Vec<PathBuf>> {
    match directory_identity(dir) {
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    let mut paths = Vec::new();
    for file in fs::read_dir(dir)? {
        let file = file?;
        if !file.file_name().to_str().is_some_and(managed_name) {
            continue;
        }
        let meta = file.metadata()?;
        if meta.is_file() && meta.file_attributes() & 0x400 == 0 {
            paths.push(file.path());
        }
    }
    paths.sort_unstable_by(|a, b| b.cmp(a));
    Ok(paths)
}

pub(super) fn encode(p: &Preferences) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(&Document {
        version: 1,
        preferences: projection(p),
    })?;
    parse(&bytes)?;
    Ok(bytes)
}

struct Point {
    path: PathBuf,
    saved: SystemTime,
    safe: Preferences,
}
impl Point {
    fn load(path: PathBuf) -> io::Result<Self> {
        let (bytes, saved) = read_local(&path)?;
        let safe = projection(&parse(&bytes)?.preferences);
        Ok(Self { path, saved, safe })
    }
    fn verify(&self) -> io::Result<Preferences> {
        let latest = Self::load(self.path.clone())?;
        if latest.saved != self.saved || latest.safe != self.safe {
            return Err(invalid());
        }
        Ok(latest.safe)
    }
}

#[derive(Default)]
pub struct Recovery {
    points: Vec<Point>,
    broken: Option<Vec<u8>>,
}

impl Recovery {
    pub fn summaries(&self) -> Vec<Summary> {
        self.points
            .iter()
            .map(|v| {
                Summary::new(
                    &v.safe,
                    v.saved
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                )
            })
            .collect()
    }
    fn selected(&self, index: usize) -> io::Result<Preferences> {
        self.points.get(index).ok_or_else(invalid)?.verify()
    }
}

impl Store {
    fn private_root(&self) -> &Path {
        self.path.parent().unwrap().parent().unwrap()
    }
    /// The newest checkpoint is settings.previous for compatibility. Archive
    /// at most four older checkpoints. Never rotate on history-only writes.
    pub(super) fn checkpoint(&self, p: &Preferences) -> io::Result<()> {
        let previous = self.path.with_extension("previous");
        let next = encode(p)?;
        let current = match read_local(&previous) {
            Ok((bytes, modified)) => match parse(&bytes) {
                Ok(v) => Some((encode(&v.preferences)?, modified)),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => None,
                Err(e) => return Err(e),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if current.as_ref().is_some_and(|(prior, _)| prior == &next) {
            return Ok(());
        }
        if let Some((prior, modified)) = current {
            let dir = self.private_root().join("backups");
            fs::create_dir_all(&dir)?;
            directory_identity(&dir)?;
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let dest = dir.join(format!(
                "settings-{stamp:020}-{}.json",
                Uuid::new_v4().simple()
            ));
            atomic_write_with(
                &dest,
                |file| {
                    file.write_all(&prior)?;
                    file.set_modified(modified)
                },
                || true,
            )?;
            for path in archives(&dir)?.into_iter().skip(KEEP - 1) {
                fs::remove_file(path)?;
            }
        }
        atomic_write(&previous, &next)
    }

    pub fn recovery(&self, mode: Mode) -> io::Result<Recovery> {
        let broken = match mode {
            Mode::Normal => None,
            Mode::Corrupt => {
                let (bytes, _) = read_local(&self.path)?;
                if !matches!(parse(&bytes),Err(e) if e.kind()==io::ErrorKind::InvalidData) {
                    return Err(invalid());
                }
                Some(bytes)
            }
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        let mut points = Vec::new();
        let archived = archives(&self.private_root().join("backups"))?;
        for path in std::iter::once(self.path.with_extension("previous"))
            .chain(archived)
            .take(KEEP)
        {
            if let Ok(point) = Point::load(path) {
                points.push(point);
            }
        }
        Ok(Recovery { points, broken })
    }

    pub fn restore_point(
        &self,
        session: &Recovery,
        index: usize,
        live: &Preferences,
    ) -> io::Result<Preferences> {
        if session.broken.is_some() || &self.load()? != live {
            return Err(invalid());
        }
        self.merge_presentation(session.selected(index)?, live)
    }

    /// Only an explicitly confirmed repair may replace a corrupt document.
    /// Preserve the exact original locally, outside the sanitized backup set.
    pub fn repair(&self, session: &Recovery, selection: Option<usize>) -> io::Result<()> {
        let old = session.broken.as_ref().ok_or_else(invalid)?;
        let unchanged = || read_local(&self.path).is_ok_and(|(b, _)| b == *old);
        if !unchanged() || !matches!(parse(old),Err(e) if e.kind()==io::ErrorKind::InvalidData) {
            return Err(invalid());
        }
        let mut prefs = match selection {
            Some(i) => session.selected(i)?,
            None => Preferences::safe_start(),
        };
        prefs.onboarded = true;
        let bytes = encode(&prefs)?;
        let dir = self.private_root().join("quarantine");
        fs::create_dir_all(&dir)?;
        directory_identity(&dir)?;
        let original = dir.join(format!("settings-broken-{}.bin", Uuid::new_v4().simple()));
        let mut file = File::create_new(&original)?;
        file.write_all(old)?;
        file.sync_all()?;
        drop(file);
        if read_local(&original)?.0 != *old {
            return Err(invalid());
        }
        atomic_write_with(&self.path, |file| file.write_all(&bytes), unchanged)
    }
}

#[cfg(test)]
mod tests;
