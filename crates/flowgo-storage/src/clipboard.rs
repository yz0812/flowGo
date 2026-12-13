//! Local-only, individually protected clipboard entries. No plaintext staging,
//! recovery copy or command replay. This directory is outside settings export.
use crate::atomic_write_with;
use flowgo_core::{
    Ticket,
    clipboard::{Content, Entry, History, IMAGE_BUDGET, MAX_ITEMS},
};
use flowgo_platform::windows::{ScopedFile, directory_identity, protect_local, unprotect_local};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: u64 = IMAGE_BUDGET as u64 + 1024 * 1024;

#[derive(Serialize, Deserialize)]
enum Format {
    Text(String),
    Files(Vec<PathBuf>),
    Bitmap(u32, u32),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    time: u64,
    favorite: bool,
    format: Format,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn check(ticket: &Ticket) -> io::Result<()> {
    if ticket.current() {
        Ok(())
    } else {
        Err(io::ErrorKind::Interrupted.into())
    }
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
pub struct Archive {
    path: PathBuf,
    identity: String,
}
impl Archive {
    pub fn open(root: &Path) -> io::Result<Self> {
        directory_identity(root)?;
        let path = root.join("clipboard-v1");
        match fs::create_dir(&path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let identity = directory_identity(&path)?;
        Ok(Self { path, identity })
    }
    fn verify(&self) -> io::Result<()> {
        if directory_identity(&self.path)? != self.identity {
            return Err(invalid());
        }
        Ok(())
    }
    fn path(&self, id: &str) -> io::Result<PathBuf> {
        if !valid_id(id) {
            return Err(invalid());
        }
        Ok(self.path.join(format!("{id}.clip")))
    }
    fn context(&self, id: &str) -> Vec<u8> {
        format!("flowgo.clipboard.v1/{}/{id}", self.identity).into_bytes()
    }
    fn ids(&self) -> io::Result<Vec<String>> {
        self.verify()?;
        let mut ids = vec![];
        for item in fs::read_dir(&self.path)? {
            let path = item?.path();
            if path.extension().is_some_and(|x| x == "clip")
                && let Some(id) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| valid_id(s))
            {
                ids.push(id.to_owned());
            }
        }
        Ok(ids)
    }
    pub fn save(&self, entry: &Entry, ticket: &Ticket) -> io::Result<()> {
        check(ticket)?;
        if !entry.valid() {
            return Err(invalid());
        }
        let (format, image) = match &entry.data {
            Content::Text(s) => (Format::Text(s.clone()), &[][..]),
            Content::Files(paths) => (Format::Files(paths.clone()), &[][..]),
            Content::Bitmap {
                width,
                height,
                pixels,
            } => (Format::Bitmap(*width, *height), pixels.as_ref()),
        };
        let meta = serde_json::to_vec(&Header {
            time: entry.time,
            favorite: entry.favorite,
            format,
        })?;
        let mut input = Vec::with_capacity(4 + meta.len() + image.len());
        input.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        input.extend_from_slice(&meta);
        input.extend_from_slice(image);
        let encrypted = protect_local(&input, &self.context(&entry.id))?;
        check(ticket)?;
        self.verify()?;
        atomic_write_with(
            &self.path(&entry.id)?,
            |f| f.write_all(&encrypted),
            || ticket.current() && self.verify().is_ok(),
        )
    }
    fn read(&self, id: &str, ticket: &Ticket, budget: &mut u64) -> io::Result<Entry> {
        let file = ScopedFile::open(&self.path, &self.identity, &self.path(id)?)?;
        let len = file.metadata()?.len();
        if len > LIMIT || len > *budget {
            return Err(invalid());
        }
        *budget -= len;
        let mut sealed = vec![];
        file.take(LIMIT + 1).read_to_end(&mut sealed)?;
        check(ticket)?;
        if sealed.len() as u64 != len {
            return Err(invalid());
        }
        let plain = unprotect_local(&sealed, &self.context(id))?;
        let len =
            u32::from_le_bytes(plain.get(..4).ok_or_else(invalid)?.try_into().unwrap()) as usize;
        if len > 1024 * 1024 {
            return Err(invalid());
        }
        let header: Header = serde_json::from_slice(plain.get(4..4 + len).ok_or_else(invalid)?)?;
        let rest = &plain[4 + len..];
        let data = match header.format {
            Format::Text(v) if rest.is_empty() => Content::Text(v),
            Format::Files(v) if rest.is_empty() => Content::Files(v),
            Format::Bitmap(width, height) => Content::Bitmap {
                width,
                height,
                pixels: rest.into(),
            },
            _ => return Err(invalid()),
        };
        let row = Entry {
            id: id.into(),
            time: header.time,
            favorite: header.favorite,
            data,
        };
        if !row.valid() {
            return Err(invalid());
        }
        Ok(row)
    }
    /// Leave unreadable entries untouched. Only an explicit clear may remove them.
    pub fn load(&self, now: u64, ticket: &Ticket) -> io::Result<(History, bool)> {
        check(ticket)?;
        let mut budget = 112 * 1024 * 1024;
        let mut rows = vec![];
        let mut failed = false;
        let ids = self.ids()?;
        if ids.len() > MAX_ITEMS * 2 {
            return Err(invalid());
        }
        for id in ids {
            check(ticket)?;
            match self.read(&id, ticket, &mut budget) {
                Ok(entry) => rows.push(entry),
                Err(_) => failed = true,
            }
        }
        let before = rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let history = History::restore(rows, now);
        for id in before {
            check(ticket)?;
            if history.get(&id, now).is_none() {
                self.remove(&id)?;
            }
        }
        check(ticket)?;
        Ok((history, failed))
    }
    pub fn remove(&self, id: &str) -> io::Result<()> {
        self.verify()?;
        match fs::remove_file(self.path(id)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
    pub fn clear(&self) -> io::Result<()> {
        for id in self.ids()? {
            self.remove(&id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Generation, clipboard::MAX_AGE};
    use uuid::Uuid;

    #[test]
    fn protected_items_restore_independently_and_clear_only_owned_names() -> io::Result<()> {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&root)?;
        let archive = Archive::open(&root)?;
        let generation = Generation::default();
        let ticket = generation.begin();
        let mut h = History::default();
        for (index, data) in [
            Content::Text("sample-text-content".into()),
            Content::Files(vec![r"C:\Demo\report.txt".into()]),
            Content::Bitmap {
                width: 1,
                height: 1,
                pixels: vec![1, 2, 3, 0].into(),
            },
        ]
        .into_iter()
        .enumerate()
        {
            assert!(h.record(data, 100 + index as u64));
            archive.save(&h.rows()[0], &ticket)?;
        }
        let id = h.rows()[2].id.clone();
        h.favorite(&id);
        archive.save(h.get(&id, 102).unwrap(), &ticket)?;
        let path = archive.path(&id)?;
        assert!(
            !fs::read(&path)?
                .windows(19)
                .any(|w| w == b"sample-text-content")
        );
        let (reopened, failed) = Archive::open(&root)?.load(103, &ticket)?;
        assert!(!failed && reopened.rows().len() == 3 && reopened.get(&id, 103).unwrap().favorite);
        let other = archive.path(&h.rows()[0].id)?;
        fs::copy(&path, &other)?;
        let (healthy, failed) = archive.load(104, &ticket)?;
        assert!(failed && healthy.rows().len() == 2);
        assert!(
            archive
                .load(100 + MAX_AGE, &ticket)?
                .0
                .get(&id, 100 + MAX_AGE)
                .is_none()
        );
        assert!(!path.exists());
        generation.cancel();
        assert!(archive.save(&h.rows()[2], &ticket).is_err());
        assert!(archive.load(105, &ticket).is_err());
        assert!(archive.remove("../other").is_err());
        let keep = archive.path.join("other.clip");
        fs::write(&keep, b"keep")?;
        archive.clear()?;
        assert!(!other.exists() && keep.exists());
        fs::remove_dir_all(root)
    }
}
