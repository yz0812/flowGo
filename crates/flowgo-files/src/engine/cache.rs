//! V2 manifest JSON (`file-index-v1.cache`) and per-volume `.seg` lifecycle.
use super::{
    BufReader, BufWriter, CacheWriter, Change, IndexSettings, JournalCheckpoint, Phase, Read, Root,
    Ticket, Write, fs, io,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

pub(super) const SEG_DIR: &str = "file-index-v2";
pub(super) const DISK_LIMIT: u64 = 1024 * 1024 * 1024;
pub(super) const MANIFEST_LIMIT: u64 = 32 * 1024 * 1024;
const BUFFER: usize = 64 * 1024;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct ManifestCoverage {
    pub root: Root,
    pub phase: Phase,
    pub watching: bool,
    pub visited: usize,
    pub updated: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_sha256: Option<[u8; 32]>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct ManifestV2 {
    #[serde(default)]
    pub proof_version: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proof: Vec<u8>,
    pub version: u32,
    pub scope: IndexSettings,
    pub revision: u64,
    pub changes: VecDeque<Change>,
    pub gap: bool,
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub checkpoints: HashMap<String, JournalCheckpoint>,
    pub coverage: Vec<ManifestCoverage>,
}

pub(super) enum ManifestRead {
    Legacy,
    V2(ManifestV2),
}

#[derive(serde::Deserialize)]
struct VersionProbe {
    version: u32,
}

pub(super) fn read_manifest(file: impl Read) -> io::Result<ManifestRead> {
    read_manifest_limited(file, MANIFEST_LIMIT)
}

fn read_manifest_limited(file: impl Read, limit: u64) -> io::Result<ManifestRead> {
    let mut reader = BufReader::with_capacity(BUFFER, file.take(limit + 1));
    if std::io::BufRead::fill_buf(&mut reader)?.first() == Some(&0x1f) {
        return Ok(ManifestRead::Legacy);
    }
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    if let Ok(probe) = serde_json::from_slice::<VersionProbe>(&bytes)
        && probe.version == 1
    {
        return Ok(ManifestRead::Legacy);
    }
    let mut de = serde_json::Deserializer::from_slice(&bytes);
    let manifest = <ManifestV2 as serde::Deserialize>::deserialize(&mut de)
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    de.end()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    Ok(ManifestRead::V2(manifest))
}

pub(super) fn write_manifest(
    file: impl Write,
    manifest: &ManifestV2,
    ticket: &Ticket,
) -> io::Result<()> {
    let writer = CacheWriter {
        writer: file,
        remaining: MANIFEST_LIMIT,
        ticket,
    };
    let mut json = BufWriter::with_capacity(BUFFER, writer);
    serde_json::to_writer(&mut json, manifest)?;
    let mut inner = json.into_inner().map_err(|err| err.into_error())?;
    inner.writer.flush()
}

pub(super) fn seg_dir_for(manifest_path: &Path) -> Option<PathBuf> {
    manifest_path.parent().map(|p| p.join(SEG_DIR))
}

pub(super) fn valid_seg_name(name: &str) -> bool {
    name.starts_with("vol-")
        && name.ends_with(".seg")
        && name.len() <= 96
        && !name.contains(['/', '\\', ':', '\0'])
        && name != "."
        && name != ".."
}

pub(super) fn next_seg_path(seg_dir: &Path, root: &Root) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(root.identity.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    // PIDs can be reused across launches while the last manifest is still live.
    let generation = flowgo_core::diagnostics::Operation::begin().id();
    seg_dir.join(format!("vol-{hex}-{generation}.seg"))
}

pub(super) fn sweep_seg_dir(seg_dir: &Path, keep: &HashSet<String>) -> bool {
    let Ok(entries) = fs::read_dir(seg_dir) else {
        return true;
    };
    let mut all_ok = true;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        if (valid_seg_name(s)
            || (s.starts_with("vol-") && (s.ends_with(".seg.tmp") || s.ends_with(".meta.tmp"))))
            && !keep.contains(s)
            && let Err(e) = fs::remove_file(entry.path())
            && e.kind() != io::ErrorKind::NotFound
            && e.kind() != io::ErrorKind::PermissionDenied
        {
            all_ok = false;
        }
    }
    if keep.is_empty() {
        let _ = fs::remove_dir(seg_dir);
    }
    all_ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Entry, Snapshot,
        engine::{
            CACHE, Coverage, DELTA_COMPACT_THRESHOLD, FileView, Generation, clear_offline_cache,
            decode_manifest, read_cache, save_cache,
        },
    };
    use flate2::write::GzEncoder;

    fn sample_view(path: &str, count: usize) -> (IndexSettings, FileView) {
        let root = Root {
            path: path.into(),
            identity: "dir:test".into(),
            alias: "test".into(),
        };
        let mut scope = IndexSettings {
            enabled: true,
            history: true,
            use_journal: true,
            roots: vec![root.clone()],
            ..Default::default()
        };
        let mut entries = Snapshot::new();
        for i in 0..count {
            entries.insert(
                format!("items/file-{i}.txt"),
                Entry {
                    directory: false,
                    size: i as u64,
                    attributes: 0x20,
                    number: None,
                    created: None,
                    modified: None,
                },
            );
        }
        let cp = JournalCheckpoint {
            journal_id: 42,
            next_usn: 123,
        };
        let mut checkpoints = HashMap::new();
        checkpoints.insert(root.identity.clone(), cp);
        scope.roots[0] = root.clone();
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
            checkpoints,
            ..Default::default()
        };
        (scope, view)
    }

    #[test]
    fn v2_segments_and_manifest_round_trip_and_detect_tampering() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let path = dir.join(CACHE);
        let (scope, mut view) = sample_view(r"Q:\", 32);
        let generation = Generation::default();
        let ticket = generation.begin();

        let compacted = save_cache(&path, &scope, &view, &ticket)?;
        assert!(compacted[0].is_some());
        view.coverage[0].entries = std::sync::Arc::new(compacted.into_iter().next().unwrap().unwrap());
        assert!(crate::has_cache(&dir));
        assert!(crate::cache_bytes(&dir).unwrap() > 0);

        // Reusing an unchanged DiskSnapshot does not create a second segment file.
        let before_segs: Vec<_> = fs::read_dir(dir.join(SEG_DIR))?
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before_segs.len(), 1);
        let reused = save_cache(&path, &scope, &view, &ticket)?;
        assert!(reused[0].is_none());
        let after_segs: Vec<_> = fs::read_dir(dir.join(SEG_DIR))?
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before_segs, after_segs);

        let restored = read_cache(&path, &scope)?.unwrap();
        assert_eq!(restored.coverage[0].entries, view.coverage[0].entries);
        assert!(!restored.coverage[0].visible() && !restored.gap);
        assert_eq!(restored.checkpoints, view.checkpoints);
        drop(restored);

        // Tampering with manifest fails DPAPI verification.
        let mut tampered_manifest: ManifestV2 = serde_json::from_slice(&fs::read(&path)?)?;
        tampered_manifest.checkpoints.clear();
        assert_eq!(
            decode_manifest(tampered_manifest, Some(&dir.join(SEG_DIR)), &scope)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        // Tampering with a byte inside the .seg file fails verify_sha256().
        drop(view);
        let seg_path = dir.join(SEG_DIR).join(&before_segs[0]);
        let mut seg_bytes = fs::read(&seg_path)?;
        let last = seg_bytes.len() - 1;
        seg_bytes[last] ^= 0xff;
        fs::write(&seg_path, &seg_bytes)?;
        assert_eq!(
            read_cache(&path, &scope).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        // Re-save valid state, then test cancel safety + clear_offline_cache.
        let (_, view) = sample_view(r"Q:\", 4);
        save_cache(&path, &scope, &view, &ticket)?;
        let valid_manifest = fs::read(&path)?;
        generation.cancel();
        assert_eq!(
            save_cache(&path, &scope, &view, &ticket)
                .unwrap_err()
                .kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert_eq!(fs::read(&path)?, valid_manifest);
        assert_eq!(fs::read_dir(dir.join(SEG_DIR))?.count(), 1);

        let prefs = flowgo_core::Preferences {
            files: scope,
            ..Default::default()
        };
        clear_offline_cache(&dir, &prefs)?;
        let purged = read_cache(&path, &prefs.files)?.unwrap();
        assert!(
            purged.gap && purged.coverage[0].entries.is_empty() && purged.checkpoints.is_empty()
        );
        assert!(!dir.join(SEG_DIR).exists());

        fs::remove_dir_all(dir)
    }

    #[test]
    fn segment_lifetime_follows_the_manifest_and_last_reader() -> io::Result<()> {
        use crate::engine::{SegmentWriter, persisted_from_view, save_cache_selective};
        use flowgo_platform::windows::{ScopedFile, directory_identity};

        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let path = dir.join(CACHE);
        let segments = dir.join(SEG_DIR);
        let ticket = Generation::default().begin();
        let (scope, original) = sample_view(r"Q:\", 8);
        save_cache(&path, &scope, &original, &ticket)?;
        let manifest = fs::read(&path)?;
        let old = read_cache(&path, &scope)?.unwrap();
        let old_path = old.coverage[0]
            .entries
            .disk_parts()
            .unwrap()
            .0
            .path()
            .to_owned();
        let mut persisted = persisted_from_view(&old);
        // A search opens more handles, which must not outlive the reader.
        let mut live = old.clone();
        live.coverage[0].verified = true;
        live.coverage[0].phase = Phase::Ready;
        let request = crate::query::Request {
            input: "file".into(),
            ..Default::default()
        };
        let page = live.search(&request, std::time::SystemTime::now(), &ticket);
        assert_eq!(page.unwrap().total, 8);
        drop(live);

        // Hold the Windows manifest open to fail the final atomic replacement.
        let lock = ScopedFile::open(&dir, &directory_identity(&dir)?, &path)?;
        let (_, mut rebuilt) = sample_view(r"Q:\", 12);
        let candidate = next_seg_path(&segments, &scope.roots[0]);
        let mut writer = SegmentWriter::create(candidate.clone(), DISK_LIMIT)?;
        for (p, e) in rebuilt.coverage[0].entries.iter() {
            writer.push_path(&p, &e)?;
        }
        rebuilt.coverage[0].entries = Snapshot::from_disk(writer.finish(Some(&ticket))?).into();
        let save = |view: &FileView, state: &mut crate::engine::PersistedSegments| {
            save_cache_selective(&path, &scope, view, state, DELTA_COMPACT_THRESHOLD, &ticket)
        };
        assert!(save(&rebuilt, &mut persisted).is_err());
        assert_eq!(fs::read(&path)?, manifest);
        assert!(old_path.is_file());
        drop(rebuilt);
        assert!(!candidate.exists());
        assert!(save(&original, &mut persisted).is_err());
        assert_eq!(fs::read_dir(&segments)?.count(), 1);
        drop(lock);

        // Successful replacement must leave readers of the old scoped handle
        // usable. Closing the last reader releases it without a restart or sweep.
        let (_, replacement) = sample_view(r"Q:\", 16);
        drop(save(&replacement, &mut persisted)?);
        assert!(
            old.coverage[0]
                .entries
                .contains_key(Path::new("items/file-7.txt"))
        );
        assert!(old_path.is_file());
        drop(old);
        assert!(!old_path.exists());
        assert_eq!(fs::read_dir(&segments)?.count(), 1);
        let restored = read_cache(&path, &scope)?.unwrap();
        assert_eq!(
            restored.coverage[0].entries,
            replacement.coverage[0].entries
        );
        drop(restored);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn legacy_v1_caches_are_discarded_and_deleted_on_read() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let path = dir.join(CACHE);
        let (scope, _) = sample_view(r"Q:\", 1);

        // Plain JSON v1
        fs::write(&path, br#"{"version":1,"scope":{},"view":{}}"#)?;
        assert!(read_cache(&path, &scope)?.is_none());
        assert!(!path.exists());

        // Gzip v1 (even larger than manifest limit) is recognized and discarded before size check.
        let mut gz = GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(br#"{"version":1}"#)?;
        let gz_bytes = gz.finish()?;
        assert!(matches!(
            read_manifest_limited(gz_bytes.as_slice(), 4)?,
            ManifestRead::Legacy
        ));
        fs::write(&path, gz_bytes)?;
        assert!(read_cache(&path, &scope)?.is_none());
        assert!(!path.exists());

        // Trailing garbage or oversized/corrupt JSON is still rejected as InvalidData.
        assert_eq!(
            read_manifest(br#"{"version":2}{"extra":1}"#.as_slice())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            read_manifest_limited(br#"{"version":2}"#.as_slice(), 4)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::FileTooLarge
        );

        fs::remove_dir_all(dir)
    }

    #[test]
    fn selective_compaction_reuses_small_delta_segments_and_keeps_their_checkpoints() -> io::Result<()>
    {
        use crate::engine::{PersistedSegments, save_cache_selective};
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let path = dir.join(CACHE);
        let generation = Generation::default();
        let ticket = generation.begin();

        let (mut scope, mut view) = sample_view(r"Q:\", 16);
        let root_b = Root {
            path: r"R:\".into(),
            identity: "dir:second".into(),
            alias: "second".into(),
        };
        scope.roots.push(root_b.clone());
        let mut entries_b = Snapshot::new();
        for i in 0..8 {
            entries_b.insert(
                format!("docs/doc-{i}.txt"),
                Entry {
                    directory: false,
                    size: i as u64,
                    attributes: 0x20,
                    number: None,
                    created: None,
                    modified: None,
                },
            );
        }
        view.coverage.push(Coverage {
            root: root_b.clone(),
            phase: Phase::Ready,
            watching: false,
            verified: true,
            visited: 8,
            updated: 2,
            entries: entries_b.into(),
        });
        let cp_b_old = JournalCheckpoint {
            journal_id: 99,
            next_usn: 500,
        };
        view.checkpoints.insert(root_b.identity.clone(), cp_b_old);

        let mut persisted = PersistedSegments::new();
        let first = save_cache_selective(
            &path,
            &scope,
            &view,
            &mut persisted,
            DELTA_COMPACT_THRESHOLD,
            &ticket,
        )?;
        view.coverage[0].entries = Arc::new(first[0].clone().unwrap());
        view.coverage[1].entries = Arc::new(first[1].clone().unwrap());

        let seg_b_before = view.coverage[1]
            .entries
            .disk_parts()
            .unwrap()
            .0
            .file_name()
            .unwrap()
            .to_owned();

        // Add small delta (< threshold) and newer checkpoint to R:\, and verify
        // selective save reuses R:\'s old segment and preserves its persisted checkpoint.
        let mut modified_b = (*view.coverage[1].entries).clone();
        modified_b.insert(
            "docs/added.txt",
            Entry {
                directory: false,
                size: 12,
                attributes: 0x20,
                number: None,
                created: None,
                modified: None,
            },
        );
        view.coverage[1].entries = Arc::new(modified_b);
        let cp_b_new = JournalCheckpoint {
            journal_id: 99,
            next_usn: 600,
        };
        view.checkpoints.insert(root_b.identity.clone(), cp_b_new);

        let second = save_cache_selective(
            &path,
            &scope,
            &view,
            &mut persisted,
            DELTA_COMPACT_THRESHOLD,
            &ticket,
        )?;
        assert!(second[1].is_none());
        let restored = read_cache(&path, &scope)?.unwrap();
        assert_eq!(restored.checkpoints.get(&root_b.identity), Some(&cp_b_old));
        assert_eq!(
            restored.coverage[1]
                .entries
                .disk_parts()
                .unwrap()
                .0
                .file_name()
                .unwrap(),
            seg_b_before
        );
        drop(restored);
        drop(view);
        fs::remove_dir_all(dir)
    }
}
