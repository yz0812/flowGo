//! Remembers the launcher's last user-dragged physical top-left origin.
use super::{atomic_write, windows};
use std::{io::Read, path::Path};

const CACHE: &str = "launcher-position-v1.cache";
type Point = (i32, i32);

#[derive(Default)]
pub(super) struct LauncherPosition {
    last: Option<Point>,
    placed: Option<Point>,
    changed: bool,
}

fn load_file(root: &Path) -> Option<Point> {
    let id = windows::directory_identity(root).ok()?;
    let file = windows::ScopedFile::open(root, &id, &root.join(CACHE)).ok()?;
    if file.metadata().ok()?.len() > 128 {
        return None;
    }
    let (x, y): Point = serde_json::from_reader(file.take(128)).ok()?;
    (x.abs() < 1_000_000 && y.abs() < 1_000_000).then_some((x, y))
}

impl LauncherPosition {
    pub(super) fn load(&mut self, root: &Path) {
        self.last = load_file(root);
        self.changed = false;
    }

    pub(super) fn saved(&self) -> Option<Point> {
        self.last
    }

    pub(super) fn set_placed(&mut self, origin: Point) {
        self.placed = Some(origin);
    }

    pub(super) fn observe_drag(&mut self, current: Point, area_valid: bool) {
        if !area_valid {
            return;
        }
        if self
            .placed
            .is_some_and(|p| (p.0 - current.0).abs() >= 2 || (p.1 - current.1).abs() >= 2)
        {
            self.last = Some(current);
            self.placed = Some(current);
            self.changed = true;
        }
    }

    pub(super) fn save(&mut self, root: &Path, read_only: bool, private: bool) {
        if std::mem::take(&mut self.changed)
            && !read_only
            && !private
            && let Some(pos) = self.last
            && let Ok(bytes) = serde_json::to_vec(&pos)
        {
            let _ = atomic_write(&root.join(CACHE), &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Operation;
    use std::{fs, io};

    #[test]
    fn tracks_user_drag_and_respects_read_only_and_private() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let mut pos = LauncherPosition::default();
        pos.set_placed((200, 150));
        // 1px jitter does not record a drag.
        pos.observe_drag((201, 150), true);
        assert_eq!(pos.saved(), None);
        // Invalid area is ignored.
        pos.observe_drag((-32000, -32000), false);
        assert_eq!(pos.saved(), None);
        // Real drag updates state and persists.
        pos.observe_drag((360, 240), true);
        assert_eq!(pos.saved(), Some((360, 240)));
        pos.save(&root, true, false);
        assert!(!root.join(CACHE).exists());

        pos.observe_drag((420, 280), true);
        pos.save(&root, false, true);
        assert!(!root.join(CACHE).exists());

        pos.observe_drag((500, 300), true);
        pos.save(&root, false, false);
        assert_eq!(load_file(&root), Some((500, 300)));

        let mut reloaded = LauncherPosition::default();
        reloaded.load(&root);
        assert_eq!(reloaded.saved(), Some((500, 300)));

        // Corrupt out-of-range coordinates are rejected.
        fs::write(root.join(CACHE), b"[2000000,42]")?;
        assert_eq!(load_file(&root), None);
        fs::remove_dir_all(root)
    }
}
