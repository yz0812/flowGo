//! V1 cache writers visit paths in component order. Only the last chain of
//! ancestors can receive more children. Close each other directory directly
//! into the snapshot instead of staging every file on a volume.
use super::{Arc, Builder, ControlFlow, Entry, OsStr, OsString, Packer, Parts, Row, Snapshot};
use crate::disk::SegmentWriter;
use std::{io, path::{Path, PathBuf}};

#[derive(Default)]
struct Pending {
    name: OsString,
    entry: Option<Entry>,
    children: Parts,
}

#[derive(Default)]
pub(super) struct Ordered {
    stack: Vec<Pending>,
    root: Parts,
    packer: Packer,
}

impl Ordered {
    fn append(&mut self, node: Pending) {
        let sub = (!node.children.rows.is_empty()).then(|| self.packer.finish_dir(node.children));
        let parent = self
            .stack
            .last_mut()
            .map_or(&mut self.root, |d| &mut d.children);
        let mut row = Row::default();
        row.set(node.entry.as_ref());
        parent.append(&node.name, row, node.entry.and_then(|e| e.number), sub);
    }

    fn close_to(&mut self, depth: usize) {
        while self.stack.len() > depth {
            let node = self.stack.pop().unwrap();
            self.append(node);
        }
    }

    /// Reject a duplicate, earlier sibling or parent *before* changing any
    /// state. The caller can transfer the entire prefix to the general builder.
    pub fn push(&mut self, names: &[&OsStr], entry: Entry) -> bool {
        let depth = self
            .stack
            .iter()
            .zip(names)
            .take_while(|(a, b)| a.name == **b)
            .count();
        if depth == names.len()
            || self
                .stack
                .get(depth)
                .is_some_and(|last| last.name.as_encoded_bytes() > names[depth].as_encoded_bytes())
        {
            return false;
        }
        self.close_to(depth);
        for name in &names[depth..] {
            self.stack.push(Pending {
                name: (*name).to_owned(),
                ..Default::default()
            });
        }
        self.stack.last_mut().unwrap().entry = Some(entry);
        true
    }

    pub fn finish(mut self) -> Snapshot {
        self.close_to(0);
        let root = self.packer.finish_dir(self.root);
        self.packer.seal();
        Snapshot {
            inner: super::SnapshotInner::Memory(Arc::new(root)),
        }
    }

    pub fn into_builder(self) -> Builder {
        let mut builder = Builder::new();
        let _ = self.finish().visit::<()>(|item| {
            builder.insert(item.path, *item.entry);
            ControlFlow::Continue(())
        });
        builder
    }
}

type Child<T> = (OsString, Entry, Option<T>);

/// Each source verifies access and supplies one directory of immediate
/// children. A descent token is present only for an approved subtree. Keep
/// iterators for the active ancestry instead of staging a second volume tree.
pub(crate) fn walk_directories<T>(
    root: &Path,
    token: T,
    mut read: impl FnMut(&Path, T) -> io::Result<Vec<Child<T>>>,
) -> io::Result<Snapshot> {
    let mut children = |parent: &Path, token: T| {
        let mut entries = read(parent, token)?;
        entries.sort_unstable_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        // An inconsistent MFT or a racing enumeration must not publish
        // two different identities under the same key.
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(entries.into_iter())
    };
    let mut ordered = Ordered::default();
    let mut path = root.to_owned();
    let mut levels = vec![children(root, token)?];
    while let Some(level) = levels.last_mut() {
        if let Some((name, entry, descend)) = level.next() {
            let node = Pending {
                name,
                entry: Some(entry),
                ..Default::default()
            };
            if let Some(token) = descend {
                path.push(&node.name);
                levels.push(children(&path, token)?);
                ordered.stack.push(node);
            } else {
                ordered.append(node);
            }
        } else {
            levels.pop();
            if !levels.is_empty() {
                path.pop();
                ordered.close_to(levels.len() - 1);
            }
        }
    }
    Ok(ordered.finish())
}

/// Stream verified directories directly into an immutable v2 disk segment in
/// exact `OrderedPath` pre-order without staging the full volume tree in memory.
pub(crate) fn walk_directories_to_disk<T>(
    root: &Path,
    token: T,
    final_path: PathBuf,
    size_limit: u64,
    ticket: Option<&flowgo_core::Ticket>,
    mut read: impl FnMut(&Path, T) -> io::Result<Vec<Child<T>>>,
) -> io::Result<Snapshot> {
    let mut children = |parent: &Path, token: T| {
        let mut entries = read(parent, token)?;
        entries.sort_unstable_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(entries.into_iter())
    };
    let mut writer = SegmentWriter::create(final_path, size_limit)?;
    let mut path = root.to_owned();
    let mut comp_stack: Vec<OsString> = Vec::new();
    let mut levels = vec![children(root, token)?];
    let mut total = 0usize;
    while let Some(level) = levels.last_mut() {
        if let Some((name, entry, descend)) = level.next() {
            comp_stack.push(name);
            let refs: Vec<&OsStr> = comp_stack.iter().map(OsString::as_os_str).collect();
            writer.push_components(&refs, &entry)?;
            total += 1;
            if let Some(token) = descend {
                let child_name = comp_stack.last().unwrap();
                path.push(child_name);
                levels.push(children(&path, token)?);
            } else {
                comp_stack.pop();
            }
        } else {
            levels.pop();
            if !levels.is_empty() {
                path.pop();
                comp_stack.pop();
            }
        }
    }
    if total == 0 {
        return Ok(Snapshot::new());
    }
    let seg = writer.finish(ticket)?;
    Ok(Snapshot::from_disk(seg))
}
