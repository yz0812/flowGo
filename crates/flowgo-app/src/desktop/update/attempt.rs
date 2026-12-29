//! Remembers a silent installation across the restart it causes. The installer
//! brings flowGo back even when it fails, so without this record the next run
//! would download and try the same version again.
use flowgo_storage::{atomic_write, read_local_file};
use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FILE: &str = "update-attempt-v1.json";
const RETRY_AFTER: u64 = 24 * 60 * 60;

fn unix(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(super) fn begin(root: &Path, version: &str, now: SystemTime) -> io::Result<()> {
    let data = serde_json::to_vec(&(version, unix(now)))?;
    atomic_write(&root.join(FILE), &data)
}

pub(super) fn clear(root: &Path) {
    let _ = fs::remove_file(root.join(FILE));
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Resume {
    Succeeded(String),
    Failed(String, Duration),
}

/// Reports whether the recorded silent installation succeeded or failed.
/// Completed, expired, invalid, and downgraded records are removed.
pub(super) fn resume(root: &Path, current: [u32; 3], now: SystemTime) -> Option<Resume> {
    let data = match read_local_file(&root.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => {
            clear(root);
            return None;
        }
    };
    let outcome = Some(data)
        .filter(|data| data.len() <= 128)
        .and_then(|data| serde_json::from_slice::<(String, u64)>(&data).ok())
        .and_then(|(version, at)| {
            let parsed = numbers(&version)?;
            if parsed == current {
                return Some(Resume::Succeeded(version));
            }
            if parsed > current {
                // A clock moved backwards must not extend the wait.
                let age = unix(now).checked_sub(at)?;
                let left = RETRY_AFTER.checked_sub(age).filter(|left| *left > 0)?;
                return Some(Resume::Failed(version, Duration::from_secs(left)));
            }
            None
        });
    if !matches!(outcome, Some(Resume::Failed(..))) {
        clear(root);
    }
    outcome
}

/// The version whose installation did not take effect and the time left before
/// it may be tried again. Finished, expired and unreadable records are removed.
#[cfg(test)]
pub(super) fn failed(
    root: &Path,
    current: [u32; 3],
    now: SystemTime,
) -> Option<(String, Duration)> {
    match resume(root, current, now) {
        Some(Resume::Failed(version, left)) => Some((version, left)),
        _ => None,
    }
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_recent_unfinished_version_is_held_back() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let root = root.path();
        let file = root.join(FILE);
        let start = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let hour = Duration::from_secs(3600);
        assert_eq!(failed(root, [0, 3, 9], start), None);

        begin(root, "0.3.10", start)?;
        for _ in 0..2 {
            // Restarting within the day keeps holding the version back.
            assert_eq!(
                failed(root, [0, 3, 9], start + hour),
                Some(("0.3.10".into(), 23 * hour))
            );
        }
        assert!(file.exists());
        assert_eq!(failed(root, [0, 3, 10], start + hour), None);
        assert!(!file.exists());

        begin(root, "0.3.10", start)?;
        assert_eq!(
            resume(root, [0, 3, 10], start + hour),
            Some(Resume::Succeeded("0.3.10".into()))
        );
        assert!(!file.exists());

        begin(root, "0.3.10", start)?;
        assert_eq!(failed(root, [0, 3, 9], start + 24 * hour), None);
        assert!(!file.exists());

        begin(root, "0.3.10", start)?;
        assert_eq!(failed(root, [0, 3, 9], start - hour), None);
        assert!(!file.exists());

        for bad in ["", "{}", "[\"0.4\",1000000]", "[\"next\",1000000]"] {
            fs::write(&file, bad)?;
            assert_eq!(failed(root, [0, 3, 9], start), None);
            assert!(!file.exists());
        }
        Ok(())
    }
}
