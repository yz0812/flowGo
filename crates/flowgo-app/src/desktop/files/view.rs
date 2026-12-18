use super::FileOps;
use flowgo_files::query::{Category, Sort};
use flowgo_storage::{atomic_write, read_local_file};
use flowgo_ui::files::ViewPreferences;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "file-view-v1.json";
const MAX_BYTES: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(
    remote = "ViewPreferences",
    default = "ViewPreferences::default",
    deny_unknown_fields
)]
struct ViewV1 {
    full: [f32; 6],
    compact: [f32; 5],
    sort: Sort,
    reverse: bool,
    category: Category,
    min_bytes: u64,
    modified_days: u32,
    preview: bool,
    regex: bool,
}

#[derive(Serialize, Deserialize)]
struct Document(#[serde(with = "ViewV1")] ViewPreferences);

fn load(root: &Path) -> Option<ViewPreferences> {
    let bytes = read_local_file(&root.join(FILE)).ok()?;
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let Document(view) = serde_json::from_slice(&bytes).ok()?;
    view.valid().then_some(view)
}

impl FileOps {
    pub(super) fn open_view(&mut self, root: &Path) {
        if !self.shown {
            self.saved_view = load(root).unwrap_or_default();
            self.browser.view = self.saved_view;
            self.shown = true;
        }
    }

    pub(super) fn save_view(&mut self, root: &Path, protected: bool, dragging: bool) {
        if protected {
            // Don't carry changes made in private mode into a later write.
            self.browser.view = self.saved_view;
            return;
        }
        let view = self.browser.view;
        if self.shown
            && !dragging
            && view != self.saved_view
            && view.valid()
            && let Ok(bytes) = serde_json::to_vec(&Document(view))
            && atomic_write(&root.join(FILE), &bytes).is_ok()
        {
            self.saved_view = view;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io};

    #[test]
    fn restart_restores_only_view_defaults_after_drag_release() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut ops = FileOps::default();
        ops.open_view(root);
        ops.browser.request.input = "secret-query".into();
        ops.browser.request.root = Some("secret-root".into());
        let view = ViewPreferences {
            sort: Sort::Size,
            reverse: true,
            category: Category::Files,
            min_bytes: 1048576,
            modified_days: 30,
            preview: true,
            regex: true,
            full: [-1., 220., -1., 85., -1., 150.],
            compact: [-1., 128., -1., 80., -1.],
        };
        ops.browser.view = view;
        ops.save_view(root, false, true);
        assert!(!root.join(FILE).exists());
        ops.save_view(root, false, false);
        assert!(!fs::read_to_string(root.join(FILE))?.contains("secret"));
        ops.close();
        ops.open_view(root);
        assert_eq!(ops.browser.view, view);
        let mut restarted = FileOps::default();
        restarted.open_view(root);
        assert_eq!(restarted.browser.view, view);
        restarted.browser.view.reverse = false;
        restarted.save_view(root, true, false);
        restarted.save_view(root, false, false);
        assert_eq!(load(root), Some(view));
        Ok(())
    }

    #[test]
    fn invalid_or_oversized_files_are_ignored() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for bytes in [
            b"{".as_slice(),
            br#"{"compact":[-1]}"#,
            br#"{"modified_days":999}"#,
            &[32; 4097],
        ] {
            fs::write(root.join(FILE), bytes)?;
            assert_eq!(load(root), None);
        }
        fs::write(root.join(FILE), br#"{"reverse":true}"#)?;
        assert_eq!(
            load(root),
            Some(ViewPreferences {
                reverse: true,
                ..Default::default()
            })
        );
        Ok(())
    }
}
