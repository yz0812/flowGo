//! Browse one level of a previously published, local, authorized snapshot.
use crate::{
    FileView,
    query::{Error, Hit, Request},
};
use flowgo_core::index::Folder;
use flowgo_platform::windows::directory_identity;
use std::path::Path;

impl FileView {
    /// Resolve a directory from a result, never from an arbitrary query string.
    pub fn folder(&self, id: &str, relative: &Path) -> Result<Folder, Error> {
        let scope = self
            .coverage
            .iter()
            .find(|c| c.visible() && c.root.identity == id)
            .ok_or(Error::Unavailable)?;
        let mut folder = Folder {
            relative: relative.into(),
            identity: id.into(),
        };
        if !folder.valid() {
            return Err(Error::Unavailable);
        }
        if relative.as_os_str().is_empty() {
            if directory_identity(&scope.root.path).map_err(|_| Error::Unavailable)? != id {
                return Err(Error::Unavailable);
            }
        } else {
            let entry = scope
                .entries
                .get(relative)
                .filter(|e| e.directory)
                .ok_or(Error::Unavailable)?;
            let path = scope.root.path.join(relative);
            self.verify_hit(&Hit {
                root: id.into(),
                path: path.clone(),
                entry: entry.clone(),
            })
            .map_err(|_| Error::Unavailable)?;
            folder.identity = directory_identity(&path).map_err(|_| Error::Unavailable)?;
        }
        Ok(folder)
    }
    pub fn verify_folder(&self, request: &Request) -> Result<(), Error> {
        if let Some(expected) = &request.folder {
            let root = request.root.as_deref().ok_or(Error::UnknownRoot)?;
            if !request.valid_scope() || &self.folder(root, &expected.relative)? != expected {
                return Err(Error::Unavailable);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coverage, Phase, scan, text::Content};
    use flowgo_core::{Generation, diagnostics::Operation, index::Root};
    use std::{fs, io, sync::Arc, time::SystemTime};

    #[test]
    fn one_level_search_content_and_saved_conditions_never_widen() -> io::Result<()> {
        let base = std::env::temp_dir().join(Operation::begin().id());
        let sub = base.join("项目");
        let inner = sub.join("设计");
        fs::create_dir_all(&inner)?;
        for dir in [&base, &sub, &inner] {
            fs::write(dir.join("note.txt"), "sample")?;
        }
        let root = Root {
            path: base.clone(),
            alias: "test".into(),
            identity: directory_identity(&base)?,
        };
        let mut view = FileView::default();
        view.coverage.push(Coverage {
            root: root.clone(),
            phase: Phase::Ready,
            watching: true,
            verified: true,
            visited: 5,
            updated: 1,
            entries: Arc::new(scan(&base)?),
        });
        let ticket = Generation::default().begin();
        let now = SystemTime::now();
        let req = Request {
            root: Some(root.identity.clone()),
            folder: Some(view.folder(&root.identity, Path::new("项目")).unwrap()),
            ..Default::default()
        };
        let page = view.search(&req, now, &ticket).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].path, inner);
        assert_eq!(page.items[1].path, sub.join("note.txt"));
        let text = Request {
            input: "ext:txt content:sample".into(),
            ..req.clone()
        };
        let spec = Content::parse(&text, &view).unwrap();
        let report = view.find_text(&spec, false, &ticket).unwrap();
        assert_eq!(report.lines.len(), 1);
        assert_eq!(report.lines[0].path, sub.join("note.txt"));
        let page = Request {
            limit: 8,
            offset: 24,
            ..req.clone()
        };
        let saved: Request = serde_json::from_slice(&serde_json::to_vec(&page.bookmark())?)?;
        assert_eq!(saved, req);
        let mut legacy = serde_json::to_value(Request::default())?;
        assert!(legacy.get("folder").is_none());
        legacy["input"] = "@test".into();
        assert!(serde_json::from_value::<Request>(legacy)?.folder.is_none());
        let mut forged = req.clone();
        forged.folder.as_mut().unwrap().relative = r"..\bad".into();
        assert!(view.search(&forged, now, &ticket).is_err());
        forged = req.clone();
        forged.root = None;
        assert!(view.search(&forged, now, &ticket).is_err());
        fs::rename(&sub, base.join("old"))?;
        fs::create_dir(&sub)?;
        fs::write(sub.join("note.txt"), "different")?;
        view.coverage[0].entries = Arc::new(scan(&base)?);
        assert!(matches!(
            view.search(&saved, now, &ticket),
            Err(Error::Unavailable)
        ));
        assert!(view.find_text(&spec, false, &ticket).is_err());
        view.coverage.clear();
        assert!(view.search(&saved, now, &ticket).is_err());
        fs::remove_dir_all(base)
    }
}
