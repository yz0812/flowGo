//! Recheck a local desktop selection before opening it or reading a bounded preview.
use super::{FileView, query::Hit};
use flowgo_platform::windows::{ScopedFile, directory_identity};
use std::{
    fs,
    io::{self, Read},
    os::windows::fs::MetadataExt,
};

fn refused() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl FileView {
    pub fn verify_hit(&self, hit: &Hit) -> io::Result<()> {
        let scope = self
            .coverage
            .iter()
            .find(|c| c.visible() && c.root.identity == hit.root)
            .ok_or_else(refused)?;
        let path = &hit.path;
        let rel = path.strip_prefix(&scope.root.path).map_err(|_| refused())?;
        if scope.entries.get(rel) != Some(&hit.entry)
            || directory_identity(&scope.root.path)? != hit.root
        {
            return Err(refused());
        }
        directory_identity(path.parent().ok_or_else(refused)?)?;
        let m = fs::symlink_metadata(path)?;
        if m.file_attributes() & 0x400 != 0
            || m.is_dir() != hit.entry.directory
            || (!m.is_dir() && m.len() != hit.entry.size)
            || m.modified().ok() != hit.entry.modified
            || m.created().ok() != hit.entry.created
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }

    pub(crate) fn checked_file(&self, hit: &Hit) -> io::Result<ScopedFile> {
        self.verify_hit(hit)?;
        let root = self
            .coverage
            .iter()
            .find(|c| c.root.identity == hit.root)
            .ok_or_else(refused)?;
        let file = ScopedFile::open(&root.root.path, &hit.root, &hit.path)?;
        let metadata = file.metadata()?;
        if metadata.len() != hit.entry.size
            || metadata.created().ok() != hit.entry.created
            || metadata.modified().ok() != hit.entry.modified
        {
            return Err(refused());
        }
        Ok(file)
    }

    /// Desktop-only, explicitly requested plain text. This does not grant MCP access.
    pub fn preview(&self, hit: &Hit) -> io::Result<String> {
        const LIMIT: u64 = 32 * 1024;
        let ext = hit
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if hit.entry.directory || crate::text::sensitive(&hit.path) || !"txt md rs toml json js ts jsx tsx vue html css go py cpp h c csv ini log xml yaml yml sql java"
            .split_whitespace().any(|t|t==ext) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let file = self.checked_file(hit)?;
        let mut data = Vec::new();
        file.take(LIMIT).read_to_end(&mut data)?;
        if data.contains(&0) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let text = match std::str::from_utf8(&data) {
            Ok(s) => s,
            Err(e) if e.error_len().is_none() && hit.entry.size > LIMIT => {
                std::str::from_utf8(&data[..e.valid_up_to()]).map_err(|_| refused())?
            }
            Err(_) => return Err(io::ErrorKind::InvalidData.into()),
        };
        let mut result = text.chars().take(4096).collect::<String>();
        if hit.entry.size > LIMIT || result.len() != text.len() {
            result.push_str("\n… 已截断");
        }
        self.verify_hit(hit)?;
        Ok(result)
    }
}
