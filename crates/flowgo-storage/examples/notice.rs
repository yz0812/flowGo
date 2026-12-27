//! Cross-check the local signing script against both product verification paths.
use flowgo_storage::update::{self, Channel};
use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    let exe = PathBuf::from(env::args_os().nth(1).expect("expected a local fixture"));
    let modulus = env::var("FLOWGO_RELEASE_MODULUS").expect("fixture modulus");
    assert!(modulus.is_ascii() && modulus.len() == 768);
    let key: [u8; 384] =
        std::array::from_fn(|i| u8::from_str_radix(&modulus[2 * i..2 * i + 2], 16).unwrap());
    let raw = fs::read(exe.with_added_extension("json"))?;
    let mut sig = fs::read(exe.with_added_extension("sig"))?;
    let notice = update::signed_notice(&raw, &sig, Channel::Preview, &key)?;
    assert!(notice.trusted && notice.compatible && !notice.intact && !notice.accepted());
    assert!(update::signed_notice(&raw, &sig, Channel::Stable, &key).is_err());
    sig[0] ^= 1;
    assert!(update::signed_notice(&raw, &sig, Channel::Preview, &key).is_err());
    let local = update::check(&exe, [0; 3], Channel::Preview, Some(&key), || true)?;
    assert!(local.report().accepted());
    assert_eq!(local.report().version, notice.version);
    assert_eq!(local.report().notes, notice.notes);
    assert_eq!(local.report().size, notice.size);
    if env::args_os().nth(2).as_deref() == Some("--embedded".as_ref()) {
        let dir = env::temp_dir().join(format!("flowgo-notice-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir)?;
        let copy = dir.join("renamed.exe");
        fs::copy(&exe, &copy)?;
        let check = || update::check(&copy, [0; 3], Channel::Preview, Some(&key), || true);
        let install = || update::check_install(&copy, notice.version, Channel::Preview, Some(&key));
        assert!(install()?.report().accepted());
        assert!(check()?.report().accepted());
        assert_eq!(check()?.stamp(), local.stamp());
        let mut bytes = fs::read(&copy)?;
        bytes[0] ^= 1;
        fs::write(&copy, &bytes)?;
        assert!(!install()?.report().intact);
        assert!(!check()?.report().accepted());
        fs::remove_file(&copy)?;
        fs::remove_dir(dir)?;
        println!("standalone installer verified, modified image rejected");
    } else {
        assert!(update::check_install(&exe, [0; 3], Channel::Preview, Some(&key)).is_err());
    }
    println!(
        "signed notice and local payload verified, foreign channel and modified signature rejected"
    );
    Ok(())
}
