//! One-time move of workspaces and snippets out of the removed Studio data file.
use flowgo_core::Preferences;
use flowgo_core::plugins::Snippet;
use flowgo_core::workspace::Step;
use flowgo_platform::windows;
use flowgo_storage::Store;
use std::collections::BTreeMap;
use std::path::Path;

const FILE: &str = "studio-v1.dat";
const MAX: u64 = 5 << 20;

fn read(root: &Path) -> Option<serde_json::Value> {
    let path = root.join(FILE);
    if std::fs::metadata(&path).ok()?.len() > MAX {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let plain = windows::unprotect_local(&bytes, FILE.as_bytes()).ok()?;
    serde_json::from_slice(&plain).ok()
}

/// Merge Studio workspaces and snippets into the preferences, then rename the old file
/// to `.bak`. Existing names in the preferences win. Unreadable files are left untouched.
pub(super) fn studio(root: &Path, store: &Store, mut prefs: Preferences) -> Preferences {
    if !root.join(FILE).is_file() {
        return prefs;
    }
    let Some(data) = read(root) else {
        return prefs;
    };
    let mut next = prefs.clone();
    let field = |name: &str| data.get(name).cloned().unwrap_or_default();
    let flows: BTreeMap<String, Vec<Step>> = serde_json::from_value(field("flows")).unwrap_or_default();
    for (name, steps) in flows {
        let name = name.trim().to_owned();
        if name.is_empty() || name.len() > 64 || next.plugins.workspaces.len() >= 64 {
            continue;
        }
        next.plugins.workspaces.entry(name).or_insert(steps);
    }
    for key in ["snippets", "templates"] {
        let list: BTreeMap<String, String> = serde_json::from_value(field(key)).unwrap_or_default();
        for (name, text) in list {
            let name = name.trim().to_owned();
            if name.is_empty()
                || name.len() > 64
                || text.len() > 64 * 1024
                || next.plugins.snippets.len() >= 512
                || next.plugins.snippets.iter().any(|s| s.name == name)
            {
                continue;
            }
            next.plugins.snippets.push(Snippet { name, text });
        }
    }
    if next != prefs {
        if !next.plugins.valid() || store.save(&next).is_err() {
            return prefs;
        }
        prefs = next;
    }
    let _ = std::fs::rename(root.join(FILE), root.join(format!("{FILE}.bak")));
    prefs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_workspaces_and_snippets_move_into_preferences() {
        let root = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        std::fs::create_dir_all(&root).unwrap();
        let data = serde_json::json!({
            "check_releases": true,
            "flows": {"早晨": [{"id": "app:a"}, {"id": "app:b", "skip_errors": true}]},
            "snippets": {"签名": "Regards", "": "dropped"},
            "templates": {"日报": "今天完成：", "签名": "duplicate"},
            "gestures": [0, 0, 0, 0, 0, 0, 0, 0, 0]
        });
        let plain = serde_json::to_vec(&data).unwrap();
        std::fs::write(root.join(FILE), windows::protect_local(&plain, FILE.as_bytes()).unwrap()).unwrap();
        let store = Store::new(&root);
        let mut prefs = Preferences::default();
        prefs.plugins.workspaces.insert("早晨".into(), vec![Step { id: "app:keep".into(), ..Default::default() }]);
        let p = studio(&root, &store, prefs);
        assert_eq!(p.plugins.workspaces["早晨"][0].id, "app:keep");
        let names: Vec<_> = p.plugins.snippets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["签名", "日报"]);
        assert!(!root.join(FILE).exists() && root.join(format!("{FILE}.bak")).exists());
        assert_eq!(store.load().unwrap(), p);
        // Second start is a no-op.
        assert_eq!(studio(&root, &store, p.clone()), p);
        let _ = std::fs::remove_dir_all(&root);
    }
}
