//! Opt-in, read-only MFT comparison against files created by this process.
//! A volume cursor is not a USN. Never retain or decode unrelated file names.
use flowgo_platform::windows::{
    PinnedDirectory, directory_identity, fixed_path, history_number, journal_window,
    parse_usn_records, process_memory,
};
use std::{
    collections::BTreeMap,
    fs, io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::ERROR_HANDLE_EOF,
    Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_ENUM_USN_DATA, MFT_ENUM_DATA_V0},
    },
};

type Names = BTreeMap<u64, String>;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn page(buf: &[u8], parent: u64, expected: &Names, seen: &mut Names) -> io::Result<u64> {
    let Some((head, mut rest)) = buf.split_first_chunk::<8>() else {
        return Err(invalid());
    };
    let mut scoped = vec![0u8; 8];
    while !rest.is_empty() {
        let len =
            u32::from_le_bytes(rest.first_chunk::<4>().copied().ok_or_else(invalid)?) as usize;
        if len < 60 || len > rest.len() || !len.is_multiple_of(8) || rest[4..6] != [2, 0] {
            return Err(invalid());
        }
        let (record, tail) = rest.split_at(len);
        let entry = u64::from_le_bytes(record[8..16].try_into().unwrap());
        let owner = u64::from_le_bytes(record[16..24].try_into().unwrap());
        if owner == parent {
            // An unexpected child makes the comparison inconclusive. Reject
            // it before decoding its name, even when all known files match.
            if !expected.contains_key(&entry) {
                return Err(invalid());
            }
            scoped.extend_from_slice(record);
        }
        rest = tail;
    }
    for item in parse_usn_records(&scoped)?.records {
        if expected.get(&item.file_ref) != Some(&item.file_name)
            || seen.insert(item.file_ref, item.file_name).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(u64::from_le_bytes(*head))
}

fn enumerate(
    volume: &fs::File,
    parent: u64,
    low: i64,
    high: i64,
    expected: &Names,
) -> io::Result<Names> {
    compare_pages(parent, expected, |cursor, buf| {
        let range = MFT_ENUM_DATA_V0 {
            StartFileReferenceNumber: cursor,
            LowUsn: low,
            HighUsn: high,
        };
        let mut used = 0;
        // SAFETY: the volume, fixed-size input and bounded output live until synchronous return.
        let ok = unsafe {
            DeviceIoControl(
                volume.as_raw_handle(),
                FSCTL_ENUM_USN_DATA,
                (&raw const range).cast(),
                size_of::<MFT_ENUM_DATA_V0>() as u32,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut used,
                null_mut(),
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
                return Ok(None);
            }
            return Err(e);
        }
        Ok(Some(used as usize))
    })
}

fn compare_pages(
    parent: u64,
    expected: &Names,
    mut read: impl FnMut(u64, &mut [u8]) -> io::Result<Option<usize>>,
) -> io::Result<Names> {
    let mut seen = Names::new();
    let start = Instant::now();
    let mut buf = vec![0u8; 65536];
    let mut cursor = 0;
    while start.elapsed() < Duration::from_secs(30) {
        let Some(used) = read(cursor, &mut buf)? else {
            return (seen == *expected).then_some(seen).ok_or_else(invalid);
        };
        let next = page(
            buf.get(..used).ok_or_else(invalid)?,
            parent,
            expected,
            &mut seen,
        )?;
        if next <= cursor {
            return Err(invalid());
        }
        cursor = next;
    }
    Err(io::ErrorKind::TimedOut.into())
}

fn directory(root: &Path) -> io::Result<Names> {
    let mut names = Names::new();
    for row in fs::read_dir(root)? {
        let row = row?;
        let id = history_number(&row.path()).ok_or_else(invalid)?.get();
        if names
            .insert(id, row.file_name().into_string().map_err(|_| invalid())?)
            .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(names)
}

fn main() -> io::Result<()> {
    let target = std::env::current_dir()?.join("target");
    if !fixed_path(&target) {
        return Err(invalid());
    }
    let drive = target
        .to_str()
        .and_then(|s| s.chars().next())
        .ok_or_else(invalid)?;
    let first = match journal_window(drive) {
        Ok(w) => w,
        Err(e) => {
            println!("mft=unavailable reason={:?} comparison=not_run", e.kind());
            return Ok(());
        }
    };
    // Reading the unprivileged journal does not grant raw MFT access.
    let volume = match fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(format!(r"\\.\{drive}:"))
    {
        Ok(volume) => volume,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            println!("mft=unavailable reason=PermissionDenied comparison=not_run");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let root = target.join(format!("mft-probe-{}", std::process::id()));
    fs::create_dir(&root)?;
    let mut created = Vec::new();
    let result = (|| {
        let pin = directory_identity(&root)?;
        let _guard = PinnedDirectory::open(&root, &pin)?;
        let parent = history_number(&root).ok_or_else(invalid)?.get();
        for i in 0..1000 {
            let file = root.join(format!("item-{i}.txt"));
            fs::File::create_new(&file)?;
            created.push(file);
        }
        let last = journal_window(drive)?;
        if !last.contains(first.id, first.end) {
            return Err(invalid());
        }
        let timer = Instant::now();
        let expected = directory(&root)?;
        let dirs = timer.elapsed();
        if expected.len() != created.len() {
            return Err(invalid());
        }
        let before = process_memory()?;
        let timer = Instant::now();
        let seen = enumerate(&volume, parent, first.end, last.end, &expected)?;
        let elapsed = timer.elapsed();
        if !journal_window(drive)?.contains(first.id, first.end)
            || directory_identity(&root)? != pin
            || directory(&root)? != expected
        {
            return Err(invalid());
        }
        println!(
            "mft=matched entries={} walk={dirs:?} mft={elapsed:?} memory_before={before:?} memory_after={:?}",
            seen.len(),
            process_memory()?
        );
        Ok(())
    })();
    for path in created {
        fs::remove_file(path)?;
    }
    fs::remove_dir(root)?;
    result
}

#[test]
fn unrelated_names_are_never_decoded_and_truncated_pages_fail_closed() {
    let expected = Names::from([(3, "A".into())]);
    let mut seen = Names::new();
    let mut data = 17u64.to_le_bytes().to_vec();
    for (parent, name) in [(9u64, 0xd800u16), (5, 65)] {
        let mut rec = [0u8; 64];
        rec[..4].copy_from_slice(&64u32.to_le_bytes());
        rec[4] = 2;
        rec[8] = 3;
        rec[16..24].copy_from_slice(&parent.to_le_bytes());
        rec[56] = 2;
        rec[58] = 60;
        rec[60..62].copy_from_slice(&name.to_le_bytes());
        data.extend(rec);
    }
    assert_eq!(page(&data, 5, &expected, &mut seen).unwrap(), 17);
    assert_eq!(seen, expected);
    assert!(page(&data, 5, &expected, &mut seen).is_err());
    data.pop();
    assert!(page(&data, 5, &expected, &mut Names::new()).is_err());
}

#[test]
fn synthetic_pages_match_real_file_ids_after_rename() -> io::Result<()> {
    // No volume handle. Build V2 records independently from the directory
    // iterator using file handles and known names in a new temporary tree.
    let root = std::env::temp_dir().join(format!("flowgo-mft-{}", std::process::id()));
    fs::create_dir(&root)?;
    let first = root.join("first.txt");
    let renamed = root.join("改名-📝.txt");
    let other = root.join("second.txt");
    let result = (|| {
        fs::File::create_new(&first)?;
        fs::File::create_new(&other)?;
        let number = |p: &Path| history_number(p).ok_or_else(invalid).map(|n| n.get());
        let parent = number(&root)?;
        let id = number(&first)?;
        let other_id = number(&other)?;
        fs::rename(&first, &renamed)?;
        let expected = directory(&root)?;
        let record = |next: u64, id: u64, path: &Path| {
            let name: Vec<_> = path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            let len = (60 + name.len()).next_multiple_of(8);
            let mut page = vec![0u8; 8 + len];
            page[..8].copy_from_slice(&next.to_le_bytes());
            let rec = &mut page[8..];
            rec[..4].copy_from_slice(&(len as u32).to_le_bytes());
            rec[4] = 2;
            rec[8..16].copy_from_slice(&id.to_le_bytes());
            rec[16..24].copy_from_slice(&parent.to_le_bytes());
            rec[56..58].copy_from_slice(&(name.len() as u16).to_le_bytes());
            rec[58] = 60;
            rec[60..60 + name.len()].copy_from_slice(&name);
            page
        };
        let compare = |a: &[u8], b: &[u8]| {
            let mut pages = [(0, a), (17, b)].into_iter();
            compare_pages(parent, &expected, |cursor, buf| {
                let Some((start, data)) = pages.next() else {
                    return Ok(None);
                };
                assert_eq!(cursor, start);
                buf[..data.len()].copy_from_slice(data);
                Ok(Some(data.len()))
            })
        };
        let a = record(17, id, &renamed);
        let b = record(29, other_id, &other);
        assert_eq!(compare(&a, &b)?, expected);
        assert!(compare(&record(17, id, &first), &b).is_err());
        assert!(compare(&a, &record(17, other_id, &other)).is_err());
        assert!(compare(&a, &29u64.to_le_bytes()).is_err());
        let mut extra = b.clone();
        extra.extend_from_slice(&record(29, 0, &first)[8..]);
        assert!(compare(&a, &extra).is_err());
        Ok(())
    })();
    for path in [first, renamed, other] {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(root)?;
    result
}
