use super::{Grant, Registry};
use flowgo_core::index::IndexSettings;
use flowgo_files::{Coverage, FileView, Phase, authorize, scan};
use std::{fs, path::PathBuf, sync::Arc};
use uuid::Uuid;

pub struct Fixture {
    pub base: PathBuf,
    pub config: IndexSettings,
    pub registry: Registry,
    pub view: FileView,
}
impl Fixture {
    pub fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }
    pub fn under(parent: &std::path::Path) -> Self {
        let base = parent.join(format!("flowgo-mcp-{}", Uuid::new_v4()));
        fs::create_dir(&base).unwrap();
        let dir = base.join("项目甲");
        let private = dir.join("state");
        let registry = Registry::new(private.clone());
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir(dir.join("target")).unwrap();
        fs::create_dir(dir.join("hidden")).unwrap();
        fs::create_dir(&private).unwrap();
        fs::create_dir(base.join("项目甲副本")).unwrap();
        for (file, data) in [
            ("项目甲/src/main.rs", "fn main() {}"),
            ("项目甲/src/main.toml", "key = 3"),
            ("项目甲/target/main.rs", "fn main() {}"),
            ("项目甲/说明.txt", "说明\n第二行\n第三行"),
            ("项目甲/.env.example", "private"),
            ("项目甲/hidden/account", "private"),
            ("项目甲/state/settings", "private"),
            ("项目甲副本/main.rs", "private"),
        ] {
            fs::write(base.join(file), data).unwrap();
        }
        let mut config = IndexSettings {
            enabled: true,
            ..Default::default()
        };
        let mut view = FileView::default();
        for (name, alias) in [("项目甲", "demo"), ("项目甲副本", "other")] {
            let root = authorize(&base.join(name), alias, &config, &private).unwrap();
            config.roots.push(root.clone());
            view.coverage.push(Coverage {
                entries: Arc::new(scan(&root.path).unwrap()),
                root,
                phase: Phase::Ready,
                watching: true,
                verified: true,
                visited: 0,
                updated: 1,
            });
        }
        config.excluded.push(dir.join("hidden"));
        registry.publish(&config, &view);
        Self {
            base,
            config,
            registry,
            view,
        }
    }
    pub fn grant(&self) -> Grant {
        Grant {
            name: "test".into(),
            roots: vec![self.config.roots[0].clone()],
            tools: [true; 8],
            ..Default::default()
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.base).unwrap();
    }
}
