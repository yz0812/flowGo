//! A single-use profile. Leave the ACLs on the application and its install
//! directory alone, even if the original image is in a private user directory.
use crate::windows::{PinnedDirectory, ScopedFile, directory_identity, fixed_path, shell::wide};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Seek, Write},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::LocalFree,
        Globalization::lstrlenW,
        Security::{
            Authorization::ConvertSidToStringSidW,
            Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
            FreeSid,
            Isolation::{
                CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
            },
            PSID,
        },
        Storage::FileSystem::FILE_SHARE_READ,
        System::Com::CoTaskMemFree,
    },
    core::w,
};

pub(super) struct Profile {
    name: Vec<u16>,
    pub sid: PSID,
}

impl Drop for Profile {
    fn drop(&mut self) {
        // SAFETY: this particular moniker was newly created by us. The
        // child and any handles into its directory have already been closed.
        unsafe {
            DeleteAppContainerProfile(self.name.as_ptr());
            FreeSid(self.sid);
        }
    }
}

impl Profile {
    pub fn new() -> io::Result<Self> {
        let mut nonce = [0u8; 16];
        // SAFETY: the system RNG fills exactly the provided byte array.
        if unsafe {
            BCryptGenRandom(
                null_mut(),
                nonce.as_mut_ptr(),
                nonce.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } != 0
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let name = wide(format!("flowGo.Text.{:032x}", u128::from_le_bytes(nonce)).as_ref())?;
        let mut sid = null_mut();
        // SAFETY: all strings are terminated. Zero capabilities, no existing
        // profile is ever opened, modified or removed on a collision.
        let hr = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                w!("flowGo Text"),
                w!("One offline text operation"),
                null(),
                0,
                &mut sid,
            )
        };
        if hr != 0 || sid.is_null() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self { name, sid })
    }

    fn folder(&self) -> io::Result<PathBuf> {
        let mut value = null_mut();
        let mut path = null_mut();
        // SAFETY: the SID is live. Both Windows-allocated strings are copied
        // before release and freed with the corresponding allocator.
        let folder = unsafe {
            if ConvertSidToStringSidW(self.sid, &mut value) == 0 {
                return Err(io::Error::last_os_error());
            }
            let hr = GetAppContainerFolderPath(value, &mut path);
            LocalFree(value.cast());
            if hr != 0 || path.is_null() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let s = OsString::from_wide(std::slice::from_raw_parts(path, lstrlenW(path) as usize));
            CoTaskMemFree(path.cast());
            PathBuf::from(s)
        };
        let name = OsString::from_wide(&self.name[..self.name.len() - 1]);
        if !fixed_path(&folder)
            || !folder
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case(&name))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(folder)
    }

    pub fn stage(&self, check: &impl Fn() -> io::Result<()>) -> io::Result<(PathBuf, ScopedFile)> {
        let dir = self.folder()?;
        let identity = directory_identity(&dir)?;
        let _pin = PinnedDirectory::open(&dir, &identity)?;
        let exe = std::env::current_exe()?;
        if !fixed_path(&exe) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut original = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(exe)?;
        let path = dir.join("flowgo-text.exe");
        let mut destination = File::create_new(&path)?;
        let mut a = vec![0u8; 128 << 10];
        loop {
            check()?;
            let n = original.read(&mut a)?;
            if n == 0 {
                break;
            }
            destination.write_all(&a[..n])?;
        }
        drop(destination);
        // Reopen the staged object without write/delete sharing. Compare to
        // the still-open program before using the path in CreateProcessW.
        let mut locked = ScopedFile::open(&dir, &identity, &path)?;
        original.rewind()?;
        let mut b = vec![0u8; a.len()];
        loop {
            check()?;
            let n = original.read(&mut a)?;
            if n == 0 {
                if locked.read(&mut b[..1])? != 0 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                break;
            }
            locked.read_exact(&mut b[..n])?;
            if a[..n] != b[..n] {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok((path, locked))
    }
}
