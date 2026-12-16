//! Recheck a local desktop selection before opening it or reading a bounded preview.
use super::{FileView, query::Hit};
use flowgo_platform::windows::{ScopedFile, directory_identity, history_number};
use std::{fs, io, os::windows::fs::MetadataExt};

fn refused() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl FileView {
    pub fn verify_hit(&self, hit: &Hit) -> io::Result<()> {
        self.verified_attributes(hit).map(|_| ())
    }

    fn verified_attributes(&self, hit: &Hit) -> io::Result<u32> {
        let scope = self
            .coverage
            .iter()
            .find(|c| c.visible() && c.root.identity == hit.root)
            .ok_or_else(refused)?;
        let path = &hit.path;
        let rel = path.strip_prefix(&scope.root.path).map_err(|_| refused())?;
        if scope.entries.get(rel) != Some(hit.entry)

            || directory_identity(&scope.root.path)? != hit.root
        {
            return Err(refused());
        }
        directory_identity(path.parent().ok_or_else(refused)?)?;
        let m = fs::symlink_metadata(path)?;
        if m.file_attributes() & 0x400 != 0
            || (hit.entry.number.is_some() && history_number(path) != hit.entry.number)
            || m.is_dir() != hit.entry.directory
            || (!m.is_dir() && m.len() != hit.entry.size)
            || m.modified().ok() != hit.entry.modified
            || m.created().ok() != hit.entry.created
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(m.file_attributes())
    }

    pub(crate) fn checked_file(&self, hit: &Hit) -> io::Result<ScopedFile> {
        if self.verified_attributes(hit)? & crate::preview::REMOTE != 0 {
            return Err(refused());
        }
        let root = self
            .coverage
            .iter()
            .find(|c| c.root.identity == hit.root)
            .ok_or_else(refused)?;
        let file = ScopedFile::open(&root.root.path, &hit.root, &hit.path)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & crate::preview::REMOTE != 0
            || metadata.len() != hit.entry.size
            || metadata.created().ok() != hit.entry.created
            || metadata.modified().ok() != hit.entry.modified
        {
            return Err(refused());
        }
        Ok(file)
    }
}
