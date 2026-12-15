//! Optional, desktop-only text index. Never deserialize a shared or portable
//! search snapshot into this cache. Only names from the live view can be queried.
use super::*;
use crate::{Entry, Phase};
use flowgo_platform::windows;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, num::NonZeroU64, sync::Mutex};

const DISK: u64 = 32 << 20;
static COMMIT: Mutex<()> = Mutex::new(());
fn path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("text-v1-{:x}.dat", Sha256::digest(id.as_bytes())))
}
pub fn size(root: &Path, id: &str) -> Option<u64> {
    std::fs::symlink_metadata(path(root, id))
        .ok()
        .map(|m| m.len())
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
#[derive(Serialize, Deserialize)]
struct Doc {
    entry: Entry,
    number: NonZeroU64,
    text: String,
    #[serde(default)]
    grams: Vec<u64>,
}
// A missing trigram rules a file out. Hash collisions only cause an
// additional exact check. Regular expressions always bypass this filter.
fn gram(v: &[u8]) -> usize {
    let key = (u32::from(v[0]) << 16) | (u32::from(v[1]) << 8) | u32::from(v[2]);
    (key.wrapping_mul(0x9E37_79B1) >> 20) as usize
}
fn signature(text: &str) -> Vec<u64> {
    let mut words = vec![0; 64];
    for chunk in text.as_bytes().windows(3) {
        let k = gram(chunk);
        words[k / 64] |= 1 << (k % 64);
    }
    words
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Cache(BTreeMap<PathBuf, Doc>);
impl Cache {
    pub(super) fn take(&mut self, h: &Hit, literal: Option<&str>) -> Option<String> {
        let d = self.0.remove(&h.path)?;
        if d.entry != h.entry
            || h.entry.modified.is_none()
            || windows::history_number(&h.path) != Some(d.number)
        {
            return None;
        }
        if d.grams.len() == 64
            && literal.is_some_and(|s| {
                s.as_bytes().windows(3).any(|chunk| {
                    let k = gram(chunk);
                    d.grams[k / 64] & (1 << (k % 64)) == 0
                })
            })
        {
            return Some(String::new());
        }
        Some(d.text)
    }
}
pub(super) fn load(root: &Path, id: &str) -> io::Result<Cache> {
    let p = path(root, id);
    let mut bytes = vec![];
    {
        // A revoke waits only for the file handle, never for decoding or searching.
        let _guard = COMMIT.lock().map_err(|_| invalid())?;
        windows::ScopedFile::open(root, &windows::directory_identity(root)?, &p)?
            .take(DISK + 1)
            .read_to_end(&mut bytes)?;
    }
    if bytes.len() as u64 > DISK {
        return Err(invalid());
    }
    let data = windows::unprotect_local(&bytes, format!("text-v1/{id}").as_bytes())?;
    Ok(serde_json::from_slice(&data)?)
}
fn remove_data(p: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(m)
            if m.is_file()
                && m.file_attributes() & 0x400 == 0
                && windows::history_number(p).is_some() => {}
        _ => return Err(invalid()),
    }
    std::fs::remove_file(p)
}
pub fn remove(root: &Path, id: &str) -> io::Result<()> {
    let _guard = COMMIT.lock().map_err(|_| invalid())?;
    let _directory = windows::PinnedDirectory::open(root, &windows::directory_identity(root)?)?;
    remove_data(&path(root, id))
}
/// Also remove orphaned indexes after a scope change or an interrupted revocation.
pub fn purge(root: &Path) -> io::Result<()> {
    let _guard = COMMIT.lock().map_err(|_| invalid())?;
    let _directory = windows::PinnedDirectory::open(root, &windows::directory_identity(root)?)?;
    let mut outcome = Ok(());
    for item in std::fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name();
        if name
            .to_str()
            .and_then(|s| s.strip_prefix("text-v1-"))
            .and_then(|s| s.strip_suffix(".dat"))
            .is_some_and(|digest| {
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
            && let Err(e) = remove_data(&item.path())
        {
            outcome = Err(e);
        }
    }
    outcome
}
pub struct Stats {
    pub files: usize,
    pub reused: usize,
    pub skipped: usize,
    pub partial: bool,
    pub disk: u64,
}
pub fn build(view: &FileView, root: &Path, id: &str, t: &Ticket) -> io::Result<Stats> {
    let start = Instant::now();
    let scope = view
        .coverage
        .iter()
        .find(|c| c.root.identity == id && c.visible() && c.phase == Phase::Ready)
        .ok_or_else(invalid)?;
    let storage_id = windows::directory_identity(root)?;
    let mut prior = load(root, id).unwrap_or_default();
    let mut next = Cache::default();
    let mut stats = Stats {
        files: 0,
        reused: 0,
        skipped: 0,
        partial: false,
        disk: 0,
    };
    let mut used = 0;
    let mut remaining = 64 << 20;
    for (rel, entry) in scope.entries.iter() {
        if !t.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if start.elapsed() > Duration::from_secs(30) || next.0.len() >= 8192 {
            stats.partial = true;
            break;
        }
        if entry.directory {
            continue;
        }
        let hit = Hit {
            root: id.to_owned(),
            path: scope.root.path.join(rel),
            entry: entry.clone(),
        };
        if !eligible(&hit, &scope.root.path) {
            continue;
        }
        if entry.size > ONE_FILE || entry.modified.is_none() || entry.size > remaining {
            stats.skipped += 1;
            continue;
        }
        let Ok(file) = view.checked_file(&hit) else {
            stats.skipped += 1;
            continue;
        };
        let Some(number) = windows::history_number(&hit.path) else {
            stats.skipped += 1;
            continue;
        };
        let text = if let Some(text) = prior.take(&hit, None) {
            stats.reused += 1;
            text
        } else {
            remaining -= entry.size;
            let mut buf = vec![];
            if file.take(entry.size + 1).read_to_end(&mut buf).is_err()
                || buf.len() as u64 != entry.size
                || view.verify_hit(&hit).is_err()
                || windows::history_number(&hit.path) != Some(number)
            {
                stats.skipped += 1;
                continue;
            }
            let Ok((text, _)) = decode(&buf) else {
                stats.skipped += 1;
                continue;
            };
            text
        };
        used += text.len() + hit.path.as_os_str().len() * 2 + 768;
        if used > 16 << 20 {
            stats.partial = true;
            break;
        }
        next.0.insert(
            hit.path,
            Doc {
                entry: entry.clone(),
                number,
                grams: signature(&text),
                text,
            },
        );
    }
    stats.files = next.0.len();
    if !t.current() || windows::directory_identity(&scope.root.path)? != id {
        return Err(invalid());
    }
    let data = serde_json::to_vec(&next)?;
    if data.len() as u64 >= DISK - 4096 {
        return Err(invalid());
    }
    let bytes = windows::protect_local(&data, format!("text-v1/{id}").as_bytes())?;
    stats.disk = bytes.len() as u64;
    let _guard = COMMIT.lock().map_err(|_| invalid())?;
    if !t.current() || stats.disk > DISK {
        return Err(invalid());
    }
    let _directory = windows::PinnedDirectory::open(root, &storage_id)?;
    flowgo_storage::atomic_write_with(
        &path(root, id),
        |f| std::io::Write::write_all(f, &bytes),
        || t.current(),
    )?;
    Ok(stats)
}
