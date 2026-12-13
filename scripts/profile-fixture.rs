#![windows_subsystem = "windows"]
// Compiled only by test-desktop.ps1. Report the synthetic inputs, never the inherited PATH.
use std::{env, fs, io};
fn main() -> io::Result<()> {
    let exe = env::current_exe()?;
    let Some(root) = exe.parent().and_then(|p| p.parent()) else {
        return Ok(());
    };
    if !root.join("profile-test.flag").is_file() {
        return Ok(());
    }
    let path = env::var("PATH").unwrap_or_default();
    let parts: Vec<_> = env::split_paths(&path).collect();
    let args = env::args().skip(1).collect::<Vec<_>>();
    let result = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        env::var("FLOWGO_SAMPLE").unwrap_or_default(),
        env::var("FLOWGO_BASE").unwrap_or_default(),
        env::current_dir()? == root.join("项目甲 资料"),
        parts.first() == Some(&root.join("before")),
        parts.last() == Some(&root.join("after")),
        parts.len(),
        args.len(),
        args.join("|")
    );
    fs::write(root.join("launch-report.txt"), result)
}
