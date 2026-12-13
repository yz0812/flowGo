//! Synthetic profiles for test-desktop.ps1. Never consult installed browsers.
use flowgo_core::{
    bookmarks::{Bookmarks, Browser},
    diagnostics::Operation,
};
use flowgo_providers::bookmarks::authorize;
use std::{fs, io};

fn main() -> io::Result<()> {
    let root = std::env::current_dir()?
        .join("target")
        .join(format!("smoke-{}", Operation::begin().id()));
    fs::create_dir(&root)?;
    let mut config = Bookmarks::default();
    for (browser, name) in [(Browser::Edge, "Work"), (Browser::Chrome, "Home")] {
        let dir = root.join(name);
        fs::create_dir(&dir)?;
        let path = dir.join("Bookmarks");
        let document = serde_json::json!({"roots": {"bookmark_bar": {"type": "folder", "children": [
            {"name":format!("DesignFixture {name}"),"type":"url","url":"https://docs.example.invalid/p?private=fixture-hidden#sample"},
            {"name":"IgnoredFixture", "type":"url","url":"file:///hidden"}
        ]}}});
        fs::write(&path, document.to_string())?;
        config
            .sources
            .push(authorize(browser, name, path).map_err(io::Error::other)?);
    }
    fs::write(root.join("grants.json"), serde_json::to_vec(&config)?)?;
    println!("{}", root.display());
    Ok(())
}
