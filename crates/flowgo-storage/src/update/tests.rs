use super::*;
use serde_json::json;

#[test]
fn embedded_footer_bounds_are_checked_before_reading_the_manifest() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("flowgo-footer-{}", Uuid::new_v4().simple()));
    fs::create_dir(&root)?;
    let exe = root.join("setup.exe");
    let id = directory_identity(&root)?;
    // Empty, no room for the NSIS image, oversized despite fitting, and overflow.
    for (length, available) in [(0u32, 2), (1, 1), (8193, 8194), (u32::MAX, 2)] {
        let mut bytes = vec![0u8; available + 384];
        bytes.extend(length.to_le_bytes());
        bytes.extend(MAGIC);
        fs::write(&exe, &bytes)?;
        let mut pin = ScopedFile::open(&root, &id, &exe)?;
        let result = embedded(&mut pin, bytes.len() as u64);
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
    }
    fs::remove_file(exe)?;
    fs::remove_dir(root)
}

#[test]
fn verification_treats_local_metadata_as_untrusted_without_a_pinned_publisher() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("flowgo-sign-{}", Uuid::new_v4().simple()));
    fs::create_dir(&root)?;
    let exe = root.join("setup.exe");
    let info = exe.with_added_extension("json");
    let sig = exe.with_added_extension("sig");
    let sum = format!("{:x}", Sha256::digest(b"fixture"));
    let manifest = json!({
        "schema":1,"product":"flowGo","platform":"x86_64-pc-windows-msvc","channel":"stable",
        "version":[1,2,3],"bytes":7,"sha256":sum,"program":sum,"notices":sum,
        "changes":"Never display me","permissions":"fake claim"
    });
    let verify = || check(&exe, [1, 2, 2], Channel::Stable, None, || true);
    fs::write(&exe, b"fixture")?;
    assert!(verify().is_err());
    fs::write(&info, serde_json::to_vec(&manifest)?)?;
    fs::write(&sig, [0u8; 384])?;
    let stamp;
    {
        let result = verify()?;
        stamp = result.stamp();
        assert!(result.report.intact && result.report.compatible);
        assert!(!result.report.trusted && result.report.notes.is_none());
        assert!(!result.matches_payload([1, 2, 3], &sum, &sum));
        assert!(fs::write(&exe, b"locked").is_err());
    }
    assert!(
        !check(&exe, [1, 2, 3], Channel::Stable, None, || true)?
            .report
            .compatible
    );
    assert!(
        !check(&exe, [1, 0, 0], Channel::Preview, None, || true)?
            .report
            .compatible
    );
    assert!(
        !check(&exe, [1, 2, 2], Channel::Stable, Some(&[0; 384]), || true)?
            .report
            .trusted
    );
    assert!(
        matches!(check(&exe,[0;3],Channel::Stable,None,||false),Err(e) if e.kind()==io::ErrorKind::Interrupted)
    );
    fs::write(&exe, b"corrupt")?;
    assert!(!verify()?.report.intact);
    fs::write(&exe, b"fixture")?;
    let mut wrong = manifest.clone();
    wrong["platform"] = "other".into();
    fs::write(&info, serde_json::to_vec(&wrong)?)?;
    let result = verify()?;
    assert!(!result.report.compatible);
    assert_ne!(result.stamp(), stamp);
    drop(result);
    for (key, value) in [
        ("arguments", json!("--skip")),
        ("product", json!("other")),
        ("changes", json!("\u{202e}fake")),
        ("bytes", json!(40_000_001)),
        ("program", json!("oops")),
        ("channel", json!("dev")),
        ("permissions", json!(" ")),
        ("schema", json!(2)),
        ("publisher", json!("self")),
    ] {
        let mut data = manifest.clone();
        data[key] = value;
        fs::write(&info, serde_json::to_vec(&data)?)?;
        assert!(verify().is_err());
    }
    fs::write(&info, serde_json::to_vec(&manifest)?)?;
    let link = root.join("other.json");
    fs::hard_link(&info, &link)?;
    assert!(verify().is_err());
    for path in [info, link, sig, exe] {
        fs::remove_file(path)?;
    }
    fs::remove_dir(root)
}
