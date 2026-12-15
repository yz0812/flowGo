//! Probe only a new, private fixture on the workspace volume.
use flowgo_files::DirectoryIndex;
use flowgo_platform::windows::{journal_window, process_memory, read_usn_journal};
use std::{
    fs, io,
    time::{Duration, Instant},
};

fn main() -> io::Result<()> {
    let parent = std::env::current_dir()?.join("target");
    let drive = parent
        .to_string_lossy()
        .chars()
        .next()
        .ok_or(io::ErrorKind::InvalidInput)?;
    // Metadata alone does not establish permission to read the record stream.
    match journal_window(drive).and_then(|log| {
        let batch = read_usn_journal(drive, log.id, log.end, 1)?;
        let current = journal_window(drive)?;
        Ok(current.contains(log.id, log.end) && current.contains(log.id, batch.next_usn))
    }) {
        Ok(valid) => println!("journal readable, cursor valid={valid}"),
        Err(e) => println!(
            "journal unavailable ({:?}), using directory notifications",
            e.kind()
        ),
    }
    let root = parent.join(format!("probe-index-{}", std::process::id()));
    fs::create_dir(&root)?;
    let dir = root.join("项目甲");
    fs::create_dir(&dir)?;
    for i in 0..1000 {
        fs::write(dir.join(format!("文件{i}.txt")), b"test")?;
    }
    let before = process_memory()?;
    let timer = Instant::now();
    let mut tree = DirectoryIndex::open(&root)?;
    let elapsed = timer.elapsed();
    let after = process_memory()?;
    assert_eq!(tree.snapshot().len(), 1001);
    println!(
        "entries=1001 initial={elapsed:?} working_set_B/private_commit_B before={before:?} after={after:?}"
    );
    let moved = root.join("项目乙");
    let timer = Instant::now();
    fs::rename(&dir, &moved)?;
    assert!(tree.refresh(Duration::from_secs(3))?);
    assert_eq!(tree.snapshot().len(), 1001);
    assert!(tree.snapshot().keys().all(|p| p.starts_with("项目乙")));
    println!("rename+reconcile={:?}", timer.elapsed());
    drop(tree);
    for i in 0..1000 {
        fs::remove_file(moved.join(format!("文件{i}.txt")))?;
    }
    fs::remove_dir(moved)?;
    fs::remove_dir(root)
}
