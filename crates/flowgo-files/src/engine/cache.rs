//! Keep the v1 JSON payload and seal identical for plain and gzip caches.
use super::{BufReader, BufWriter, CacheWriter, Read, Stored, Ticket, Write, io};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use std::io::BufRead;

// Whole-volume roots reach several million rows (about 250 JSON bytes each).
// Both sides stream, so these only bound corrupt or runaway files.
pub(super) const DISK_LIMIT: u64 = 1024 * 1024 * 1024;
const JSON_LIMIT: u64 = 8 * 1024 * 1024 * 1024;
const BUFFER: usize = 64 * 1024;
const COMPRESS_ENTRIES: usize = 16 * 1024;

pub(super) fn read(file: impl Read) -> io::Result<Stored> {
    read_limited(file, DISK_LIMIT, JSON_LIMIT)
}

fn read_limited(file: impl Read, disk_limit: u64, json_limit: u64) -> io::Result<Stored> {
    let mut disk = BufReader::with_capacity(BUFFER, file.take(disk_limit + 1));
    // 0x1f cannot start JSON. Let flate2 check the full header even on short reads.
    let result = if disk.fill_buf()?.first() == Some(&0x1f) {
        let gzip = GzDecoder::new(&mut disk);
        let mut json = BufReader::with_capacity(BUFFER, gzip.take(json_limit + 1));
        // from_reader reads through EOF, including the gzip CRC and size check.
        let result = serde_json::from_reader(&mut json);
        if json.get_ref().limit() == 0 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        result
    } else {
        serde_json::from_reader(&mut disk)
    };
    if disk.get_ref().limit() == 0 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let state = result.map_err(|_| io::ErrorKind::InvalidData)?;
    // A second gzip member or trailing bytes would otherwise be silently ignored.
    if !disk.fill_buf()?.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(state)
}

pub(super) fn write(file: impl Write, state: &Stored, ticket: &Ticket) -> io::Result<()> {
    let mut disk = CacheWriter {
        writer: file,
        remaining: DISK_LIMIT,
        ticket,
    };
    // Count persisted entries, including offline baselines hidden from view.count().
    let rows = &state.view.coverage;
    if rows
        .iter()
        .any(|row| row.root.path.parent().is_none() && !row.entries.is_empty())
        || rows.iter().map(|row| row.entries.len()).sum::<usize>() >= COMPRESS_ENTRIES
    {
        let mut gzip = GzEncoder::new(&mut disk, Compression::fast());
        // Check cancellation and the decoded quota even for highly repetitive data
        // that produces very few writes to disk.
        write_json(
            CacheWriter {
                writer: &mut gzip,
                remaining: JSON_LIMIT,
                ticket,
            },
            state,
        )?;
        gzip.finish()?;
    } else {
        write_json(&mut disk, state)?;
    }
    disk.flush()
}

fn write_json(writer: impl Write, state: &Stored) -> io::Result<()> {
    let mut json = BufWriter::with_capacity(BUFFER, writer);
    serde_json::to_writer(&mut json, state)?;
    // Drain the buffer without forcing a DEFLATE sync flush just before finish.
    json.into_inner().map_err(|err| err.into_error())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{
        CACHE, Coverage, FileView, Generation, IndexSettings, JournalCheckpoint, Phase, Root,
        clear_offline_cache, decode_cache, fs, read_cache, save_cache,
    };
    use std::path::PathBuf;

    fn snapshot(path: &str, count: usize) -> Stored {
        let root = Root {
            path: path.into(),
            identity: "dir:test".into(),
            alias: "test".into(),
        };
        let scope = IndexSettings {
            enabled: true,
            roots: vec![root.clone()],
            ..Default::default()
        };
        let entries = (0..count)
            .map(|i| {
                let entry = crate::Entry {
                    directory: false,
                    size: i as u64,
                    attributes: 0,
                    number: None,
                    created: None,
                    modified: None,
                };
                (PathBuf::from(format!("items/file-{i}.txt")), entry)
            })
            .collect::<crate::Snapshot>();
        let view = FileView {
            coverage: vec![Coverage {
                root,
                phase: Phase::Offline,
                verified: false,
                watching: false,
                visited: count,
                updated: 1,
                entries: entries.into(),
            }],
            ..Default::default()
        };
        Stored {
            scope,
            view,
            version: 1,
            proof_version: 2,
            proof: vec![],
        }
    }

    #[test]
    fn volume_cache_checks_the_seal_and_purges_to_plain_json() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let path = dir.join(CACHE);
        let Stored {
            mut scope,
            mut view,
            ..
        } = snapshot(r"Q:\", 1);
        scope.history = true;
        scope.use_journal = true;
        let cp = JournalCheckpoint {
            journal_id: 42,
            next_usn: 123,
        };
        view.checkpoints.insert(scope.roots[0].identity.clone(), cp);
        let generation = Generation::default();
        let ticket = generation.begin();
        save_cache(&path, &scope, &view, &ticket)?;
        let bytes = fs::read(&path)?;
        assert!(bytes.starts_with(&[0x1f, 0x8b]));
        let restored = read_cache(&path, &scope)?.unwrap();
        assert_eq!(restored.coverage[0].entries, view.coverage[0].entries);
        assert!(!restored.coverage[0].visible() && !restored.gap);
        assert_eq!(restored.checkpoints, view.checkpoints);

        let mut changed = read(bytes.as_slice())?;
        changed.view.checkpoints.clear();
        let mut tampered = Vec::new();
        write(&mut tampered, &changed, &ticket)?;
        assert_eq!(
            decode_cache(tampered.as_slice(), &scope)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        generation.cancel();
        let unsealed = snapshot(r"Q:\", 1);
        assert_eq!(
            save_cache(&path, &unsealed.scope, &unsealed.view, &ticket)
                .unwrap_err()
                .kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert_eq!(fs::read(&path)?, bytes);
        let prefs = flowgo_core::Preferences {
            files: scope,
            ..Default::default()
        };
        clear_offline_cache(&dir, &prefs)?;
        let plain = fs::read(&path)?;
        assert!(plain.starts_with(b"{"));
        let purged = decode_cache(plain.as_slice(), &prefs.files)?.unwrap();
        assert!(
            purged.gap && purged.coverage[0].entries.is_empty() && purged.checkpoints.is_empty()
        );
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }

    #[test]
    fn large_offline_snapshot_round_trips_across_buffers() -> io::Result<()> {
        let state = snapshot(r"Q:\items", COMPRESS_ENTRIES);
        let mut compressed = Vec::new();
        write(&mut compressed, &state, &Generation::default().begin())?;
        assert!(compressed.starts_with(&[0x1f, 0x8b]));
        let restored = decode_cache(compressed.as_slice(), &state.scope)?.unwrap();
        assert_eq!(restored.coverage[0].entries, state.view.coverage[0].entries);
        Ok(())
    }

    #[test]
    fn gzip_limits_include_the_trailer_and_the_full_json() -> io::Result<()> {
        let state = snapshot(r"Q:\", 4);
        let mut bytes = Vec::new();
        write(&mut bytes, &state, &Generation::default().begin())?;
        let json = serde_json::to_vec(&state)?;
        let size = bytes.len() as u64;
        let expanded = json.len() as u64;
        assert!(size < expanded);
        read_limited(bytes.as_slice(), size, expanded)?;
        for (input, disk, limit) in [
            (bytes.as_slice(), size - 1, expanded),
            (bytes.as_slice(), size, expanded - 1),
            (json.as_slice(), expanded - 1, expanded),
        ] {
            assert_eq!(
                read_limited(input, disk, limit).err().unwrap().kind(),
                io::ErrorKind::FileTooLarge
            );
        }
        // Fail on the last byte of the gzip trailer, after serialization succeeded.
        let ticket = Generation::default().begin();
        let mut short = CacheWriter {
            writer: io::sink(),
            remaining: size - 1,
            ticket: &ticket,
        };
        assert_eq!(
            write(&mut short, &state, &ticket).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        Ok(())
    }

    #[test]
    fn gzip_rejects_corrupt_truncated_or_trailing_data() -> io::Result<()> {
        let state = snapshot(r"Q:\", 1);
        let mut bytes = Vec::new();
        write(&mut bytes, &state, &Generation::default().begin())?;
        let mut corrupt = bytes.clone();
        corrupt[bytes.len() - 8] ^= 1;
        for bad in [
            corrupt,
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.as_slice(), b" "].concat(),
            bytes.repeat(2),
        ] {
            assert_eq!(
                decode_cache(bad.as_slice(), &state.scope)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        Ok(())
    }
}
