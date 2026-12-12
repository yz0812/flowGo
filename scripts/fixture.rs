#![windows_subsystem = "windows"]
// Synthetic target for the isolated smoke test. Only create a marker in our test directory.
fn main() -> std::io::Result<()> {
    let Some(dir) = std::env::var_os("FLOWGO_FIXTURE") else {
        return Ok(());
    };
    let root = std::path::PathBuf::from(dir);
    if std::env::current_exe()?.parent() == Some(root.join("Desktop").as_path()) {
        std::fs::File::create_new(root.join("started.txt"))?;
    }
    Ok(())
}
