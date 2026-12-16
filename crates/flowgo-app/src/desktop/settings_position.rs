use super::{Desktop, Options, Ui, atomic_write, windows};
use cpui::Rect;
use std::{io::Read, path::Path};

// CPUI maps these logical coordinates to the desktop, including mixed-DPI displays.
type Point = (f32, f32);
const CACHE: &str = "settings-position-v1.cache";

#[derive(Default)]
pub(super) struct SettingsPosition {
    last: Option<Point>,
    restoring: bool,
    changed: bool,
}

fn load(root: &Path) -> Option<Point> {
    let id = windows::directory_identity(root).ok()?;
    let file = windows::ScopedFile::open(root, &id, &root.join(CACHE)).ok()?;
    if file.metadata().ok()?.len() > 128 {
        return None;
    }
    let (x, y): Point = serde_json::from_reader(file.take(128)).ok()?;
    // Don't pass extreme coordinates from a damaged cache to native window creation.
    (x.abs() < 1_000_000. && y.abs() < 1_000_000.).then_some((x, y))
}

fn restore(
    (x, y): Point,
    (w, h): Point,
    areas: impl Iterator<Item = Rect>,
    primary: Rect,
) -> Point {
    let mut left_visible = false;
    let mut right_visible = false;
    let mut target = None;
    for area in areas {
        left_visible |= area.contains(x, y) && area.bottom() >= y + h;
        right_visible |= area.contains(x + w - 1., y) && area.bottom() >= y + h;
        if area.contains(x + w / 2., y + h / 2.) || (target.is_none() && area.contains(x, y)) {
            target = Some(area);
        }
    }
    // Respect a deliberate placement straddling two displays.
    if left_visible && right_visible {
        return (x, y);
    }
    match target {
        Some(a) => (
            x.clamp(a.x, (a.right() - w).max(a.x)),
            y.clamp(a.y, (a.bottom() - h).max(a.y)),
        ),
        None => (
            primary.x + ((primary.w - w) / 2.).max(0.),
            primary.y + ((primary.h - h) / 2.).max(0.),
        ),
    }
}

impl SettingsPosition {
    pub(super) fn open(&mut self, options: Options, root: &Path) -> Options {
        self.last = self.last.or_else(|| load(root));
        self.restoring = self.last.is_some();
        match self.last {
            Some((x, y)) => options.position(x, y),
            None => options,
        }
    }

    pub(super) fn track(&mut self, ui: &mut Ui<'_>) {
        // Reading the position subscribes this window to CPUI move redraws.
        let Some(pos) = ui.window_position() else {
            return;
        };
        if ui.window_maximized() {
            return;
        }
        let monitors = ui.monitors();
        let areas = monitors.iter().map(|m| m.work_area);
        let size = ui.window_size();
        let next = if std::mem::take(&mut self.restoring)
            && let Some(saved) = self.last
            && let Some(primary) = monitors.iter().find(|m| m.primary).or(monitors.first())
        {
            restore(saved, size, areas.clone(), primary.work_area)
        } else {
            pos
        };
        self.remember(next, size, areas);
        if next != pos {
            ui.set_window_position(next.0, next.1);
        }
    }

    fn remember(&mut self, pos: Point, size: Point, mut areas: impl Iterator<Item = Rect>) {
        // Never replace normal bounds with Windows' off-screen minimized position.
        let bounds = Rect::new(pos.0, pos.1, size.0, size.1);
        if self.last != Some(pos)
            && areas.any(|area| {
                let visible = area.intersect(bounds);
                visible.w > 0. && visible.h > 0.
            })
        {
            self.last = Some(pos);
            self.changed = true;
        }
    }
}

impl Desktop {
    pub(super) fn save_settings_position(&mut self) {
        if std::mem::take(&mut self.settings_position.changed)
            && !self.read_only
            && !self.prefs.private
            && let Some(pos) = self.settings_position.last
            && let Ok(bytes) = serde_json::to_vec(&pos)
        {
            let _ = atomic_write(&self.root.join(CACHE), &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{App, Log, Operation, Preferences, Store, settings_window};
    use std::{fs, io};

    const SIZE: Point = (1000., 720.);

    #[test]
    fn restore_keeps_negative_and_spanning_positions_but_recovers_lost_screens() {
        let main = Rect::new(0., 40., 1920., 1040.);
        let left = Rect::new(-1280., 0., 1280., 960.);
        for pos in [(-1200., 90.), (-400., 90.), (100.5, 80.)] {
            assert_eq!(restore(pos, SIZE, [main, left].into_iter(), main), pos);
        }
        let single = |pos| restore(pos, SIZE, [main].into_iter(), main);
        assert_eq!(single((-1200., 90.)), (460., 200.));
        assert_eq!(single((1200., 900.)), (920., 360.));
        assert_eq!(single((100., 0.)), (100., 40.));
        let small = Rect::new(10., 20., 800., 600.);
        assert_eq!(
            restore((40., 70.), SIZE, [small].into_iter(), small),
            (10., 20.)
        );
    }

    #[test]
    fn close_and_restart_restore_last_normal_position_without_saving_drafts() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let mut app = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            Preferences::default(),
            None,
            None,
        );
        let options = || Options::new("settings").size(1000, 720);
        let areas = [
            Rect::new(-1440., 0., 1440., 900.),
            Rect::new(0., 0., 1920., 1040.),
        ];
        let moved = (102.5, 70.);
        assert_eq!(app.settings_position.open(options(), &root).position, None);
        for pos in [(-1410., 90.), moved, (-32000., -32000.)] {
            app.settings_position.remember(pos, SIZE, areas.into_iter());
        }
        assert!(!root.join(CACHE).exists());
        assert!(app.close_requested(settings_window()));
        assert_eq!(
            app.settings_position.open(options(), &root).position,
            Some(moved)
        );
        assert_eq!(load(&root), Some(moved));
        app.read_only = true;
        app.settings_position
            .remember((20., 50.), SIZE, areas.into_iter());
        assert!(app.close_requested(settings_window()));
        drop(app);
        assert_eq!(
            SettingsPosition::default().open(options(), &root).position,
            Some(moved)
        );
        assert!(!root.join("config/settings.json").exists());
        fs::write(root.join(CACHE), b"[1e35,42]")?;
        assert_eq!(
            SettingsPosition::default().open(options(), &root).position,
            None
        );
        fs::remove_dir_all(root)
    }
}
