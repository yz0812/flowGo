//! Create a fresh, disconnected profile under target/ for the desktop UI Automation test.
use flowgo_core::{Preferences, diagnostics::Operation};
use flowgo_files::authorize;
use flowgo_storage::Store;
use std::{fs, io};

fn main() -> io::Result<()> {
    let root = std::env::current_dir()?
        .join("target")
        .join(format!("smoke-{}", Operation::begin().id()));
    fs::create_dir(&root)?;
    let app = root.join("flowGo");
    let project = root.join("Project");
    let excluded = project.join("target");
    fs::create_dir(&project)?;
    fs::create_dir(&excluded)?;
    fs::create_dir(project.join("src"))?;
    fs::write(
        project.join("src/main.rs"),
        "// flowgo fixture preview\nfn main() {}\n",
    )?;
    fs::write(project.join("src/main.toml"), "[fixture]")?;
    fs::write(excluded.join("main.rs"), "// must not appear")?;
    fs::write(project.join("readme.txt"), "hello")?;
    let mut p = Preferences {
        onboarded: true,
        shortcuts: false,
        source_options: Default::default(),
        ..Default::default()
    };
    let approved = authorize(&project, "demo", &p.files, &app)?;
    p.files.roots.push(approved);
    p.files.excluded.push(excluded);
    Store::new(&app).save(&p)?;
    println!("{}", root.display());
    Ok(())
}
