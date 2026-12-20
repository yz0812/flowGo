//! Build a volume snapshot from live NTFS records without opening data streams.
use super::*;
use crate::Entry;
use flowgo_platform::windows::history_number;
use ntfs_reader::{MftScan, NtfsReaderError, ROOT_RECORD, Volume};
use std::{ffi::OsString, num::NonZeroU64, os::windows::fs::MetadataExt};

const REPARSE: u32 = 0x400;

// Records can arrive before their parents. Chain siblings by index as records
// arrive, then sort just the visible children of each visited directory.
// Fixed-size pages avoid reallocating a volume-sized array during collection.
const LINKS_PER_PAGE: usize = 8192;
const NO_LINK: u32 = u32::MAX;

#[derive(Clone)]
struct FlatLink {
    number: u64,
    size: u64,
    modified: u64,
    created: u64,
    attributes: u32,
    next: u32,
    name_off: u32,
    name_len: u16,
    directory: bool,
}

#[derive(Clone)]
struct LinkPage {
    names: String,
    links: Vec<FlatLink>,
}

#[derive(Clone, Default)]
struct Children {
    pages: Vec<LinkPage>,
    // Key includes the sequence number, so a reused MFT slot cannot adopt stale links.
    heads: HashMap<u64, (u32, u32)>,
    len: u32,
}

impl Children {
    fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, parent: u64, name: &str, entry: Entry) -> io::Result<()> {
        let id = self.len;
        self.len = id.checked_add(1).ok_or(io::ErrorKind::FileTooLarge)?;
        if (id as usize).is_multiple_of(LINKS_PER_PAGE) {
            if let Some(page) = self.pages.last_mut() {
                page.names.shrink_to_fit();
            }
            self.pages.push(LinkPage {
                names: String::with_capacity(LINKS_PER_PAGE * 16),
                links: Vec::with_capacity(LINKS_PER_PAGE),
            });
        }
        let page = self.pages.last_mut().unwrap();
        let (head, count) = self.heads.entry(parent).or_insert((NO_LINK, 0));
        page.links.push(FlatLink {
            next: *head,
            number: entry.number.map_or(0, NonZeroU64::get),
            size: entry.size,
            modified: crate::tree::pack_time(entry.modified),
            created: crate::tree::pack_time(entry.created),
            attributes: entry.attributes,
            // Each page holds at most LINKS_PER_PAGE names of at most u16::MAX bytes.
            name_off: page.names.len() as u32,
            name_len: u16::try_from(name.len()).map_err(|_| io::ErrorKind::InvalidData)?,
            directory: entry.directory,
        });
        page.names.push_str(name);
        *head = id;
        *count += 1;
        Ok(())
    }

    fn decode(&self, id: u32) -> (u32, &str, Entry) {
        let page = &self.pages[id as usize / LINKS_PER_PAGE];
        let link = &page.links[id as usize % LINKS_PER_PAGE];
        let start = link.name_off as usize;
        let name = &page.names[start..start + link.name_len as usize];
        let entry = Entry {
            number: NonZeroU64::new(link.number),
            directory: link.directory,
            size: link.size,
            modified: crate::tree::unpack_time(link.modified),
            created: crate::tree::unpack_time(link.created),
            attributes: link.attributes,
        };
        (link.next, name, entry)
    }
}

pub(super) fn scan(
    root: &Root,
    excluded: impl Fn(&Path) -> bool,
    mut progress: impl FnMut(usize) -> bool,
) -> io::Result<Snapshot> {
    scan_inner(root, excluded, &mut progress, None)
}

pub(super) fn scan_to_disk(
    root: &Root,
    excluded: impl Fn(&Path) -> bool,
    mut progress: impl FnMut(usize) -> bool,
    final_path: PathBuf,
    size_limit: u64,
    ticket: Option<&Ticket>,
) -> io::Result<Snapshot> {
    scan_inner(
        root,
        excluded,
        &mut progress,
        Some((final_path, size_limit, ticket)),
    )
}

fn scan_inner(
    root: &Root,
    excluded: impl Fn(&Path) -> bool,
    progress: &mut impl FnMut(usize) -> bool,
    disk_target: Option<(PathBuf, u64, Option<&Ticket>)>,
) -> io::Result<Snapshot> {
    let drive = root
        .drive()
        .filter(|_| root.path.is_absolute() && root.path.parent().is_none())
        .map(char::from)
        .ok_or(io::ErrorKind::Unsupported)?;
    if !progress(0) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if excluded(&root.path) || directory_identity(&root.path)? != root.identity {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::read_dir(&root.path)?;
    let root_ref = history_number(&root.path)
        .ok_or(io::ErrorKind::PermissionDenied)?
        .get();
    let volume = Volume::new(format!(r"\\.\{drive}:")).map_err(reader_error)?;
    let children = collect(volume, root_ref, progress)?;
    let snapshot = build(
        &root.path,
        root_ref,
        children,
        excluded,
        mft_accessible,
        progress,
        disk_target,
    )?;
    if !current(root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(snapshot)
}

fn reader_error(error: NtfsReaderError) -> io::Error {
    match error {
        NtfsReaderError::AccessDenied => io::ErrorKind::PermissionDenied.into(),
        NtfsReaderError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidData, other),
    }
}

fn collect(
    volume: Volume,
    root_ref: u64,
    progress: &mut impl FnMut(usize) -> bool,
) -> io::Result<Children> {
    let mut scan = MftScan::new(volume).map_err(reader_error)?;
    if scan.corrupt_records() != 0 || scan.record_count() <= ROOT_RECORD {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut children = Children::new();
    while let Some(chunk) = scan.next_chunk().map_err(reader_error)? {
        // No names are approved until the top-down pass. Still poll for
        // cancellation on sparse chunks that may not contain any live files.
        if !progress(0) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if chunk.records().contains(&ROOT_RECORD)
            && !chunk.record(ROOT_RECORD).is_some_and(|r| {
                r.is_used() && r.is_directory() && !r.is_extension() && r.reference() == root_ref
            })
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for file in chunk.files() {
            // Some NTFS internal records have no $STANDARD_INFORMATION.
            // Only reachable names will need a metadata lookup in that case.
            let info = file.standard_information();
            let attributes = info.map_or(0, |i| i.file_attributes());
            let directory = file.is_directory();
            let size = if directory {
                0
            } else {
                file.data_streams()
                    .find(|stream| stream.name.is_none())
                    .map_or(0, |stream| stream.size)
            };
            let entry = Entry {
                number: NonZeroU64::new(file.reference()),
                directory,
                size,
                modified: info.map(|i| i.modified().into()),
                created: info.map(|i| i.created().into()),
                attributes: win32_attributes(attributes, directory),
            };
            let links = file
                .hard_links()
                .filter(|link| {
                    link.namespace().is_some() && (info.is_some() || !link.is_reparse_point())
                })
                .map(|link| (link.parent_reference(), link.to_os_string()));
            add_links(&mut children, entry, links)?;
        }
    }
    Ok(children)
}

fn add_links(
    children: &mut Children,
    mut entry: Entry,
    links: impl IntoIterator<Item = (u64, OsString)>,
) -> io::Result<()> {
    if entry.attributes & REPARSE != 0 {
        return Ok(());
    }
    let mut links = links.into_iter().peekable();
    let Some(first) = links.next() else {
        return Ok(());
    };
    // hard_links() omits DOS aliases. Match history_number even when the
    // second name will be excluded or has an inaccessible parent.
    if links.peek().is_some() {
        entry.number = None;
    }
    for (parent, name) in std::iter::once(first).chain(links) {
        if let Some(name) = name.to_str().filter(|s| valid_name(s)) {
            children.push(parent, name, entry)?;
        }
    }
    Ok(())
}

fn win32_attributes(raw: u32, directory: bool) -> u32 {
    // Win32 omits the two NTFS index flags and synthesizes DIRECTORY/NORMAL.
    let flags = raw & !(0x3000_0000 | 0x10 | 0x80);
    if directory {
        flags | 0x10
    } else if flags == 0 {
        0x80
    } else {
        flags
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', '\\', ':', '\0', '*', '?', '<', '>', '"', '|'])
}

fn mft_accessible(path: &Path, entry: &mut Entry) -> io::Result<bool> {
    if entry.attributes & REPARSE != 0 {
        return Ok(false);
    }
    // Live NTFS $STANDARD_INFORMATION already provides attributes, times and size.
    // Avoid millions of per-file Win32 metadata/read_dir syscalls when elevated.
    if entry.created.is_some() && (!entry.directory || entry.number.is_some()) {
        return Ok(true);
    }
    accessible(path, entry)
}

fn accessible(path: &Path, entry: &mut Entry) -> io::Result<bool> {
    // A raw volume handle says nothing about ordinary access. Check the
    // current object without following a reparse point or reading file data.
    let meta = fs::symlink_metadata(path)?;
    if meta.file_attributes() & REPARSE != 0 || meta.is_dir() != entry.directory {
        return Ok(false);
    }
    if entry.directory {
        if history_number(path) != entry.number {
            return Ok(false);
        }
        fs::read_dir(path)?;
    }
    if entry.created.is_none() {
        entry.attributes = meta.file_attributes();
        entry.created = meta.created().ok();
        entry.modified = meta.modified().ok();
        entry.size = if entry.directory { 0 } else { meta.len() };
    }
    Ok(true)
}

fn build(
    root: &Path,
    root_ref: u64,
    mut children: Children,
    excluded: impl Fn(&Path) -> bool,
    accessible: impl Fn(&Path, &mut Entry) -> io::Result<bool>,
    progress: &mut impl FnMut(usize) -> bool,
    disk_target: Option<(PathBuf, u64, Option<&Ticket>)>,
) -> io::Result<Snapshot> {
    let mut count = 0;
    let mut path = PathBuf::new();
    let read_node = |parent: &Path, parent_ref: u64| {
        // Consume a parent only once, including on inconsistent cyclic input.
        let Some((mut id, len)) = children.heads.remove(&parent_ref) else {
            return Ok(Vec::new());
        };
        let mut entries = Vec::with_capacity(len as usize);
        path.clear();
        path.push(parent);
        while id != NO_LINK {
            if !progress(count) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (next, name, mut entry) = children.decode(id);
            id = next;
            if parent_ref == root_ref && crate::system_folder(name.as_ref()) {
                continue;
            }
            path.push(name);
            let access = if excluded(&path) {
                Ok(false)
            } else {
                accessible(&path, &mut entry)
            };
            path.pop();
            match access {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) if crate::skippable(&e) => continue,
                Err(e) => return Err(e),
            }
            let descend = if entry.directory {
                Some(entry.number.ok_or(io::ErrorKind::InvalidData)?.get())
            } else {
                None
            };
            entries.push((OsString::from(name), entry, descend));
            count += 1;
        }
        Ok(entries)
    };
    let snapshot = match disk_target {
        Some((final_path, size_limit, ticket)) => crate::tree::walk_directories_to_disk(
            root, root_ref, final_path, size_limit, ticket, read_node,
        )?,
        None => crate::tree::walk_directories(root, root_ref, read_node)?,
    };
    if !progress(count) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    const ROOT: u64 = (5 << 48) | ROOT_RECORD;
    const DIR: u64 = (7 << 48) | 36;
    const FILE: u64 = (0xf123 << 48) | 0x1_0000_0100;

    fn entry(reference: u64, directory: bool) -> Entry {
        Entry {
            number: NonZeroU64::new(reference),
            directory,
            size: if directory { 0 } else { 1 << 34 },
            modified: Some(UNIX_EPOCH + Duration::from_nanos(100)),
            created: Some(UNIX_EPOCH),
            attributes: win32_attributes(0, directory),
        }
    }

    #[test]
    fn links_share_metadata_but_require_live_ancestors_and_individual_grants() -> io::Result<()> {
        let root = Path::new(r"F:\");
        let mut children = Children::new();
        add_links(
            &mut children,
            entry(FILE, false),
            [
                (ROOT, "original".into()),
                (DIR, "副本.txt".into()),
                (DIR - (1 << 48), "stale".into()),
            ],
        )?;
        add_links(
            &mut children,
            entry(FILE + 1, false),
            [(DIR, "single".into())],
        )?;
        add_links(
            &mut children,
            entry(FILE + 2, false),
            [(DIR, "visible".into()), (DIR, "hidden".into())],
        )?;
        add_links(&mut children, entry(DIR, true), [(ROOT, "子目录".into())])?;
        let result = build(
            root,
            ROOT,
            children,
            |path| path == root.join(r"子目录\hidden"),
            |_, _| Ok(true),
            &mut |_| true,
            None,
        )?;
        assert_eq!(result.len(), 5);
        let file = &result.get(Path::new("original")).unwrap();
        assert_eq!(file, &result.get(Path::new(r"子目录\副本.txt")).unwrap());
        assert_eq!(file.number, None);
        assert_eq!(
            result.get(Path::new(r"子目录\visible")).unwrap().number,
            None
        );
        assert_eq!(
            result
                .get(Path::new(r"子目录\single"))
                .unwrap()
                .number
                .unwrap()
                .get(),
            FILE + 1
        );
        assert_eq!(file.size, 1 << 34);
        assert_eq!(file.attributes, 0x80);
        assert_eq!(file.modified, Some(UNIX_EPOCH + Duration::from_nanos(100)));
        assert_eq!(result.get(Path::new("子目录")).unwrap().attributes, 0x10);
        Ok(())
    }

    #[test]
    fn blocked_ancestors_prune_whole_subtrees_before_access() -> io::Result<()> {
        let root = Path::new(r"F:\");
        let mut children = Children::new();
        for (offset, name) in [
            "private",
            "$RECYCLE.bin",
            "System Volume Information",
            "locked",
            "junction",
            "replaced",
        ]
        .into_iter()
        .enumerate()
        {
            let id = DIR + offset as u64;
            let mut dir = entry(id, true);
            if name == "junction" {
                dir.attributes |= REPARSE;
            }
            add_links(&mut children, dir, [(ROOT, name.into())])?;
            add_links(&mut children, entry(FILE, false), [(id, "secret".into())])?;
        }
        let result = build(
            root,
            ROOT,
            children,
            |p| p == root.join("private"),
            |p, _| match p.to_str().unwrap() {
                r"F:\locked" => Err(io::ErrorKind::PermissionDenied.into()),
                r"F:\replaced" => Ok(false),
                _ => panic!("unexpected access to {p:?}"),
            },
            &mut |_| true,
            None,
        )?;
        assert!(result.is_empty());
        Ok(())
    }

    #[test]
    fn failed_or_cancelled_scan_never_returns_partial_results() {
        let root = Path::new(r"F:\");
        let mut children = Children::new();
        add_links(
            &mut children,
            entry(FILE, false),
            [(ROOT, "a".into()), (ROOT, "b".into())],
        )
        .unwrap();
        let cancelled = build(
            root,
            ROOT,
            children.clone(),
            |_| false,
            |_, _| Ok(true),
            &mut |n| n < 1,
            None,
        );
        assert_eq!(cancelled.unwrap_err().kind(), io::ErrorKind::Interrupted);
        let failed = build(
            root,
            ROOT,
            children,
            |_| false,
            |p, _| {
                if p.ends_with("b") {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Ok(true)
            },
            &mut |_| true,
            None,
        );
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(
            reader_error(NtfsReaderError::AccessDenied).kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn refuses_non_volume_roots_and_unsafe_link_names() {
        let root = Root {
            path: r"F:\allowed".into(),
            identity: String::new(),
            alias: "test".into(),
        };
        let result = scan(&root, |_| false, |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Unsupported);
        for name in [
            "",
            ".",
            "..",
            r"..\escape",
            "a/b",
            "a:b",
            "F:",
            "a\0",
            "x.",
            "x ",
        ] {
            assert!(!valid_name(name), "{name:?}");
        }
        assert_eq!(win32_attributes(0x3000_0002, true), 0x12);
    }

    #[test]
    fn missing_standard_information_uses_only_accessible_metadata() -> io::Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let meta = fs::symlink_metadata(&path)?;
        let mut entry = entry(FILE, false);
        entry.created = None;
        entry.modified = None;
        assert!(accessible(&path, &mut entry)?);
        assert_eq!(entry.size, meta.len());
        assert_eq!(entry.created, meta.created().ok());
        assert_eq!(entry.modified, meta.modified().ok());
        assert_eq!(entry.attributes, meta.file_attributes());
        Ok(())
    }

    #[test]
    #[ignore = "release-mode synthetic MFT collection and disk segment build"]
    fn bench_mft_build() -> io::Result<()> {
        const DIRS: u64 = 8192;
        const FILES: u64 = 72;
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let path = dir.join("bench.seg");
        let start = std::time::Instant::now();
        let mut children = Children::new();
        // Interleave siblings, include non-ASCII names and put parents last.
        for i in 0..DIRS * FILES {
            let ext = ["rs", "txt", "png", "json", "html"][(i % 5) as usize];
            let stem = if i % 7 == 0 { "项目" } else { "report" };
            let name = format!("{stem}-{:08x}.{ext}", i.wrapping_mul(48271) as u32);
            add_links(
                &mut children,
                entry(FILE + i, false),
                [(DIR + i % DIRS, name.into())],
            )?;
        }
        for i in 0..DIRS {
            add_links(
                &mut children,
                entry(DIR + i, true),
                [(ROOT, format!("group-{i:05}").into())],
            )?;
        }
        let collected = start.elapsed();
        let snapshot = build(
            Path::new(r"F:\"),
            ROOT,
            children,
            |_| false,
            |_, _| Ok(true),
            &mut |_| true,
            Some((path.clone(), 128 * 1024 * 1024, None)),
        )?;
        let total = start.elapsed();
        assert_eq!(snapshot.len(), (DIRS * (FILES + 1)) as usize);
        eprintln!(
            "rows={} collect={collected:?} build={:?} total={total:?} bytes={} digest={:x?}",
            snapshot.len(),
            total - collected,
            fs::metadata(&path)?.len(),
            snapshot.disk_snapshot().unwrap().segment.content_sha256()
        );
        drop(snapshot);
        assert!(!path.exists());
        fs::remove_dir(dir)
    }

    #[test]
    #[ignore = "opens the current volume using the caller's existing permissions"]
    fn probe_current_volume() -> io::Result<()> {
        let probe = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let path = probe.ancestors().last().unwrap().to_owned();
        let root = Root {
            identity: directory_identity(&path)?,
            path,
            alias: "probe".into(),
        };
        fs::read_dir(&root.path)?;
        assert!(history_number(&root.path).is_some());
        match scan(&root, |p| !probe.starts_with(p), |_| true) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                eprintln!("MFT volume access denied, ordinary walk required");
            }
            Err(e) => return Err(e),
            Ok(snapshot) => {
                let key = probe.strip_prefix(&root.path).unwrap();
                let meta = fs::symlink_metadata(&probe)?;
                assert_eq!(snapshot.get(key).unwrap().size, meta.len());
                assert_eq!(snapshot.get(key).unwrap().number, history_number(&probe));
                assert_eq!(snapshot.get(key).unwrap().created, meta.created().ok());
                assert_eq!(snapshot.get(key).unwrap().modified, meta.modified().ok());
                assert!(
                    snapshot
                        .keys()
                        .all(|p| probe.starts_with(root.path.join(p)))
                );
                eprintln!("MFT scan verified the manifest");
            }
        }
        Ok(())
    }
}
