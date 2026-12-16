use super::*;
use flowgo_core::{Generation, diagnostics::Operation};
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> io::Result<Self> {
        let dir = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
    fn snapshot(&self) -> io::Result<FileView> {
        let mut view = FileView::default();
        view.coverage.push(Coverage {
            root: Root {
                identity: directory_identity(&self.0)?,
                path: self.0.clone(),
                alias: "test".into(),
            },
            entries: Arc::new(crate::scan(&self.0)?),
            phase: Phase::Ready,
            verified: true,
            watching: true,
            updated: 1,
            visited: 0,
        });
        Ok(view)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn hit(view: &FileView, name: &str) -> Hit {
    let scope = &view.coverage[0];
    Hit {
        path: scope.root.path.join(name),
        root: scope.root.identity.clone(),
        entry: scope.entries.get(Path::new(name)).unwrap(),
    }
}

#[test]
fn directory_samples_only_visible_direct_children_and_honors_cancellation() -> io::Result<()> {
    let dir = Fixture::new()?;
    let sub = dir.0.join("资料");
    fs::create_dir_all(sub.join("子目录"))?;
    fs::write(sub.join("子目录").join("hidden.txt"), "hidden")?;
    fs::write(sub.join(".env.local"), "hidden")?;
    fs::write(sub.join("摘录.txt"), "abc")?;
    let mut view = dir.snapshot()?;
    let root = view.coverage[0].root.clone();
    let selected = hit(&view, "资料");
    let generation = Generation::default();
    let ticket = generation.begin();
    let Preview::Directory(list) = view.read_preview(&selected, &ticket)? else {
        panic!()
    };
    assert_eq!(
        (
            list.children.len(),
            list.directories,
            list.files,
            list.bytes
        ),
        (2, 1, 1, 3)
    );
    assert!(!list.partial);
    let Preview::Directory(list) = view.preview_root(&root, &ticket)? else {
        panic!()
    };
    assert_eq!(list.children.len(), 1);
    assert_eq!(list.children[0].name, "资料");
    generation.cancel();
    assert!(
        matches!(view.read_preview(&selected, &ticket), Err(e) if e.kind() == io::ErrorKind::Interrupted)
    );
    let active = generation.begin();
    view.coverage[0].phase = Phase::Paused;
    assert!(view.preview_root(&root, &active).is_err());
    assert!(view.read_preview(&selected, &active).is_err());
    view.coverage.clear();
    assert!(view.read_preview(&selected, &active).is_err());
    Ok(())
}

#[test]
fn images_are_bounded_and_unsupported_or_sensitive_files_are_metadata_only() -> io::Result<()> {
    let dir = Fixture::new()?;
    image::RgbaImage::from_pixel(640, 320, image::Rgba([32, 128, 64, 255]))
        .save(dir.0.join("sample.PNG"))
        .map_err(io::Error::other)?;
    image::RgbaImage::new(MAX_SIDE + 1, 1)
        .save(dir.0.join("wide.png"))
        .map_err(io::Error::other)?;
    fs::File::create(dir.0.join("large.png"))?.set_len(IMAGE_LIMIT + 1)?;
    for path in [
        "broken.jpg",
        "broken.png",
        "large.svg",
        "page.pdf",
        ".env.txt",
    ] {
        fs::write(dir.0.join(path), "unrecognized")?;
    }
    let view = dir.snapshot()?;
    let ticket = Generation::default().begin();
    let Preview::Image(image) = view.read_preview(&hit(&view, "sample.PNG"), &ticket)? else {
        panic!()
    };
    assert_eq!(image.original, (640, 320));
    assert_eq!((image.width, image.height), (480, 240));
    assert_eq!(image.rgba.len(), 480 * 240 * 4);
    assert_eq!(&image.rgba[..4], &[32, 128, 64, 255]);
    for path in [
        "wide.png",
        "large.png",
        "broken.jpg",
        "broken.png",
        "large.svg",
        "page.pdf",
        ".env.txt",
    ] {
        assert!(matches!(
            view.read_preview(&hit(&view, path), &ticket)?,
            Preview::Properties
        ));
    }
    Ok(())
}

#[test]
fn text_stops_at_character_boundaries_and_rechecks_identity() -> io::Result<()> {
    let dir = Fixture::new()?;
    let path = dir.0.join("notes.txt");
    fs::write(&path, [0xff, 0xfe, 0x2d, 0x4e])?;
    fs::write(dir.0.join("binary.txt"), [1, 0])?;
    fs::write(dir.0.join("long.txt"), "中".repeat(12000))?;
    let view = dir.snapshot()?;
    let ticket = Generation::default().begin();
    let notes = hit(&view, "notes.txt");
    assert!(
        matches!(view.read_preview(&notes, &ticket)?, Preview::Text {value, encoding:"UTF-16LE"} if value == "中")
    );
    assert!(matches!(
        view.read_preview(&hit(&view, "binary.txt"), &ticket)?,
        Preview::Properties
    ));
    assert!(
        matches!(view.read_preview(&hit(&view,"long.txt"), &ticket)?, Preview::Text {value,..} if value.ends_with("… 已截断") && value.chars().count()<4110)
    );
    fs::hard_link(&path, dir.0.join("link.txt"))?;
    assert!(view.read_preview(&notes, &ticket).is_err());
    fs::remove_file(&path)?;
    fs::write(&path, "different")?;
    assert!(view.read_preview(&notes, &ticket).is_err());
    Ok(())
}
