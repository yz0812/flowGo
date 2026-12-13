//! Build an isolated, pre-encrypted archive without access to any system clipboard.
use flowgo_core::{
    Generation,
    clipboard::{Content, History},
    diagnostics::Operation,
    now,
};
use flowgo_storage::clipboard::Archive;
use std::{fs, io};

fn main() -> io::Result<()> {
    let root = std::env::current_dir()?
        .join("target")
        .join(format!("smoke-{}", Operation::begin().id()));
    fs::create_dir(&root)?;
    let app = root.join("flowGo");
    fs::create_dir(&app)?;
    let archive = Archive::open(&app)?;
    let mut h = History::default();
    let ticket = Generation::default().begin();
    let file = root.join("SampleRef.txt");
    fs::write(&file, "fixture")?;
    for (i, v) in [
        Content::Files(vec![file]),
        Content::Bitmap {
            width: 4,
            height: 4,
            pixels: vec![0; 64].into(),
        },
        Content::Text("SecondClipFixture report".into()),
        Content::Text("> FirstClipFixture".into()),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(h.record(v, now() - 300 + i as u64));
        archive.save(&h.rows()[0], &ticket)?;
    }
    println!("{}", root.display());
    Ok(())
}
