//! Placement and drag-resizing of the local tools view, which borrows the
//! launcher window but keeps a size of its own. Bounds are physical pixels, so
//! that dragging the left or top edge never moves the coordinates it reads.
use super::{Desktop, Ui, handle, windows};
use flowgo_storage::read_local_file;
use flowgo_ui::launcher::tools::{Edge, ToolSize};
use std::path::Path;
use windows::WorkArea;

const FILE: &str = "tool-window-v1.json";

type Bounds = (i32, i32, i32, i32);

struct Drag {
    edge: Edge,
    cursor: (i32, i32),
    bounds: Bounds,
    area: WorkArea,
}

#[derive(Default)]
pub(super) struct ToolWindow {
    shown: bool,
    drag: Option<Drag>,
}

impl ToolWindow {
    /// Returns whether the tool view was placed since the last call.
    pub(super) fn leave(&mut self) -> bool {
        self.drag = None;
        std::mem::take(&mut self.shown)
    }
}

pub(super) fn load(root: &Path) -> ToolSize {
    read_local_file(&root.join(FILE))
        .ok()
        .filter(|bytes| bytes.len() <= 64)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .map(|(width, height)| ToolSize { width, height })
        .filter(|size| size.valid())
        .unwrap_or_default()
}

fn scale(value: i32, to: u32, from: u32) -> i32 {
    ((i64::from(value) * i64::from(to) + i64::from(from) / 2) / i64::from(from)) as i32
}

fn centered(area: &WorkArea, size: ToolSize) -> Bounds {
    let w = scale(size.width, area.dpi, 96).min(area.width);
    let h = scale(size.height, area.dpi, 96).min(area.height);
    (
        area.left + (area.width - w) / 2,
        area.top + (area.height - h) / 2,
        w,
        h,
    )
}

/// Moves one side of a span by `delta` within `room`, keeping the opposite side.
fn stretch(side: i32, (at, len): (i32, i32), delta: i32, min: i32, room: (i32, i32)) -> (i32, i32) {
    let end = at + len;
    match side {
        1 => (at, (len + delta).min(room.1 - at).max(min)),
        -1 => {
            let len = (len - delta).min(end - room.0).max(min);
            (end - len, len)
        }
        _ => (at, len),
    }
}

fn dragged(drag: &Drag, cursor: (i32, i32)) -> Bounds {
    let Drag {
        edge,
        cursor: from,
        bounds: (x, y, w, h),
        area,
    } = drag;
    let min_w = scale(ToolSize::MIN.width, area.dpi, 96).min(area.width);
    let min_h = scale(ToolSize::MIN.height, area.dpi, 96).min(area.height);
    let (x, w) = stretch(
        edge.0,
        (*x, *w),
        cursor.0 - from.0,
        min_w,
        (area.left, area.left + area.width),
    );
    let (y, h) = stretch(
        edge.1,
        (*y, *h),
        cursor.1 - from.1,
        min_h,
        (area.top, area.top + area.height),
    );
    (x, y, w, h)
}

impl Desktop {
    pub(super) fn place_tools(&mut self, ui: &mut Ui<'_>, center: bool) {
        let Some(id) = handle(ui) else {
            return;
        };
        if center || !self.tool_window.shown {
            self.tool_window.drag = None;
            if let Ok(area) = WorkArea::of_window(id) {
                let (x, y, w, h) = centered(&area, self.launcher.tool_size);
                self.tool_window.shown = windows::place_window(id, x, y, w, h).is_ok();
            }
            return;
        }
        let Some(edge) = self.launcher.tool_resize() else {
            if self.tool_window.drag.take().is_some() {
                self.save_tool_size();
            }
            return;
        };
        let (Ok(cursor), Ok(bounds)) = (windows::cursor_position(), windows::window_bounds(id))
        else {
            return;
        };
        if self.tool_window.drag.is_none() {
            let Ok(area) = WorkArea::of_window(id) else {
                return;
            };
            self.tool_window.drag = Some(Drag {
                edge,
                cursor,
                bounds,
                area,
            });
        }
        let Some(drag) = &self.tool_window.drag else {
            return;
        };
        let next = dragged(drag, cursor);
        if next == bounds || windows::place_window(id, next.0, next.1, next.2, next.3).is_err() {
            return;
        }
        // Only the dragged axis changes: the other may be cut to a small display.
        let size = &mut self.launcher.tool_size;
        if edge.0 != 0 {
            size.width = scale(next.2, 96, drag.area.dpi).max(ToolSize::MIN.width);
        }
        if edge.1 != 0 {
            size.height = scale(next.3, 96, drag.area.dpi).max(ToolSize::MIN.height);
        }
        ui.request_repaint();
    }

    fn save_tool_size(&self) {
        let size = self.launcher.tool_size;
        if !self.read_only
            && !self.prefs.private
            && let Ok(bytes) = serde_json::to_vec(&(size.width, size.height))
        {
            // No flush to disk: it can block the window for seconds, and a damaged
            // file only means the default size.
            let _ = std::fs::write(self.root.join(FILE), &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Log, Operation, Preferences, Store};
    use std::{fs, io};

    const AREA: WorkArea = WorkArea {
        left: -1920,
        top: 40,
        width: 1920,
        height: 1040,
        dpi: 144,
    };

    #[test]
    fn default_size_is_centered_and_fits_small_displays() {
        assert_eq!(
            centered(&AREA, ToolSize::default()),
            (-1650, 50, 1380, 1020)
        );
        let small = WorkArea {
            width: 800,
            height: 600,
            ..AREA
        };
        assert_eq!(centered(&small, ToolSize::default()), (-1920, 40, 800, 600));
    }

    #[test]
    fn dragging_keeps_the_opposite_edge_and_stays_in_the_work_area() {
        let drag = |edge, (dx, dy)| {
            dragged(
                &Drag {
                    edge,
                    cursor: (5, 5),
                    bounds: (-1600, 200, 1200, 800),
                    area: AREA,
                },
                (5 + dx, 5 + dy),
            )
        };
        assert_eq!(drag((1, 1), (60, -20)), (-1600, 200, 1260, 780));
        assert_eq!(drag((-1, -1), (-60, 20)), (-1660, 220, 1260, 780));
        assert_eq!(drag((1, 0), (60, 90)), (-1600, 200, 1260, 800));
        assert_eq!(drag((1, 1), (9000, 9000)), (-1600, 200, 1600, 880));
        assert_eq!(drag((-1, -1), (-9000, -9000)), (-1920, 40, 1520, 960));
        assert_eq!(drag((1, 1), (-9000, -9000)), (-1600, 200, 960, 720));
        assert_eq!(drag((-1, -1), (9000, 9000)), (-1360, 280, 960, 720));
    }

    #[test]
    fn size_survives_a_restart_and_ignores_damaged_or_protected_state() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let open = || {
            Desktop::new(
                root.clone(),
                Log::open(root.join("logs")),
                Store::new(&root),
                Preferences::default(),
                None,
                None,
            )
        };
        let size = ToolSize {
            width: 1100,
            height: 720,
        };
        let mut app = open();
        assert_eq!(app.launcher.tool_size, ToolSize::default());
        app.launcher.tool_size = size;
        app.read_only = true;
        app.save_tool_size();
        assert!(!root.join(FILE).exists());
        app.read_only = false;
        app.save_tool_size();
        drop(app);
        assert_eq!(open().launcher.tool_size, size);
        for damaged in [&b"[10,10]"[..], b"[99999,700]", b"{"] {
            fs::write(root.join(FILE), damaged)?;
            assert_eq!(load(&root), ToolSize::default());
        }
        fs::remove_dir_all(root)
    }
}
