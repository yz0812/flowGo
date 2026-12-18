//! One atomic, user-encrypted snapshot. No requests, confirmations or task handles.
use super::*;
use flowgo_platform::windows::{protect_local, unprotect_local};
use std::io;

const CONTEXT: &[u8] = b"flowGo/mcp/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceSettings {
    pub enabled: bool,
    pub port: u16,
    pub http: bool,
    pub stdio: bool,
}

impl Default for ServiceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 8286,
            http: true,
            stdio: false,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    service: ServiceSettings,
    accounts: BTreeMap<Client, Account>,
    stats: Stats,
}

#[derive(Default)]
pub(super) struct Disk {
    path: Option<PathBuf>,
    service: ServiceSettings,
    pub(super) dirty: bool,
    pub(super) stopped: bool,
    failed: bool,
    unreadable: bool,
}

impl State {
    pub(super) fn persist(&mut self) -> io::Result<()> {
        if self.disk.unreadable {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let Some(path) = &self.disk.path else {
            return Ok(());
        };
        let result = (|| {
            let snapshot = Snapshot {
                service: self.disk.service,
                accounts: self.accounts.clone(),
                stats: self.stats.clone(),
            };
            let bytes = protect_local(&serde_json::to_vec(&snapshot)?, CONTEXT)?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            flowgo_storage::atomic_write(path, &bytes)
        })();
        self.disk.failed = result.is_err();
        self.disk.dirty = result.is_err();
        result
    }
}

impl Registry {
    /// Publish the current authorized index before restoring. An unreadable
    /// snapshot must never be silently overwritten by a new empty registry.
    pub fn restore(&self, root: &Path) -> io::Result<ServiceSettings> {
        let path = root.join("mcp-v1.dat");
        let mut s = self.lock();
        s.disk = Disk {
            stopped: true,
            unreadable: true,
            ..Default::default()
        };
        let saved: Snapshot = match flowgo_storage::read_local_file(&path) {
            Ok(bytes) => serde_json::from_slice(&unprotect_local(&bytes, CONTEXT)?)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Snapshot::default(),
            Err(e) => return Err(e),
        };
        let service = saved.service;
        if service.port == 0 || !(service.http || service.stdio) || saved.accounts.len() > 32 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Do not rewrite the snapshot if an authorized volume is temporarily offline.
        // Removed roots and changed identities still invalidate the grant below.
        for root in saved.accounts.values().flat_map(|a| &a.grant.roots) {
            if s.index.roots.contains(root) {
                directory_identity(&root.path)?;
            }
        }
        s.accounts.clear();
        s.stats = saved.stats;
        let mut revoked = false;
        for (id, mut account) in saved.accounts {
            if s.validate_grant(&mut account.grant, None).is_err() {
                revoked = true;
                continue;
            }
            s.accounts.insert(id, account);
        }
        s.disk = Disk {
            service,
            path: Some(path),
            stopped: true,
            ..Default::default()
        };
        if revoked {
            s.persist()?;
        }
        Ok(service)
    }

    pub fn service_settings(&self) -> ServiceSettings {
        self.lock().disk.service
    }

    pub fn save_service(&self, service: ServiceSettings) -> io::Result<()> {
        if service.port == 0 || !(service.http || service.stdio) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut s = self.lock();
        if s.disk.service == service && !s.disk.failed && !s.disk.unreadable {
            return Ok(());
        }
        let previous = s.disk.service;
        s.disk.service = service;
        s.persist().inspect_err(|_| s.disk.service = previous)
    }

    pub fn storage_failed(&self) -> bool {
        let s = self.lock();
        s.disk.failed || s.disk.unreadable
    }

    pub(crate) fn online(&self) -> io::Result<()> {
        let mut s = self.lock();
        if s.disk.unreadable {
            return Err(io::ErrorKind::InvalidData.into());
        }
        s.disk.stopped = false;
        Ok(())
    }

    pub(crate) fn offline(&self) {
        let mut s = self.lock();
        s.cancel(None);
        s.disk.stopped = true;
        if s.disk.path.is_none() {
            s.accounts.clear();
        } else if s.disk.dirty {
            let _ = s.persist();
        }
    }

    /// Drop in-memory authority without revoking saved grants.
    pub fn suspend(&self) {
        self.offline();
        let mut s = self.lock();
        s.accounts.clear();
        s.disk.path = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Server, tests_support::Fixture};

    #[test]
    fn restart_keeps_shared_credentials_permissions_settings_and_usage() -> io::Result<()> {
        let f = Fixture::new();
        let root = f.base.join("项目甲/state");
        let original = &f.registry;
        assert_eq!(original.restore(&root)?, ServiceSettings::default());
        let server = Server::start(original, Some(0), Some(&f.base))?;
        let config = ServiceSettings {
            enabled: true,
            http: true,
            stdio: true,
            port: server.port().unwrap(),
        };
        original.save_service(config)?;
        let (id, key) = original.create(f.grant()).unwrap();
        for client in ["Codex", "Cursor"] {
            original.install_credential(id, client, |_| Ok(()))?;
        }
        original
            .begin(id, "req", "count", false, 5000)
            .unwrap()
            .finish(None, 123)
            .unwrap();
        let mut edited = f.grant();
        edited.tools[2] = false;
        original.update_grant(id, edited.clone()).unwrap();
        drop(server);
        assert!(original.authenticate(&key).is_err());
        original.suspend();
        let bytes = std::fs::read(root.join("mcp-v1.dat"))?;
        assert!(!bytes.windows(key.len()).any(|w| w == key.as_bytes()));
        let reopen = || {
            let r = Registry::new(root.clone());
            r.publish(&f.config, &f.view);
            let service = r.restore(&root).unwrap();
            (r, service)
        };
        let (r, saved) = reopen();
        assert_eq!(saved, config);
        assert_eq!(r.clients(), [(id, edited)]);
        assert_eq!(r.installed_agents(id), ["Codex", "Cursor"]);
        assert_eq!(r.stats().bytes, 123);
        let server = Server::start(&r, Some(saved.port), Some(&f.base))?;
        assert_eq!(r.authenticate(&key), Ok(id));
        assert_eq!(
            r.begin(id, "x", "count", false, 1000).err(),
            Some("TOOL_DISABLED")
        );
        let rotated = r.rotate(id).unwrap();
        drop(server);
        r.save_service(ServiceSettings {
            enabled: false,
            ..config
        })?;
        let (r, saved) = reopen();
        assert!(!saved.enabled);
        assert!(r.authenticate(&rotated).is_err());
        let _server = Server::start(&r, Some(saved.port), Some(&f.base))?;
        assert!(r.authenticate(&key).is_err());
        let id = r.authenticate(&rotated).unwrap();
        r.revoke(id);
        assert!(reopen().0.clients().is_empty());
        Ok(())
    }

    #[test]
    fn removed_roots_do_not_restore_and_bad_snapshots_are_not_replaced() -> io::Result<()> {
        let f = Fixture::new();
        let root = f.base.join("项目甲/state");
        f.registry.restore(&root)?;
        f.registry.create(f.grant()).unwrap();
        f.registry.create(Grant::software("local".into())).unwrap();
        let fresh = Registry::new(root.clone());
        fresh.restore(&root)?;
        assert_eq!(fresh.clients().len(), 1);
        fresh.clear();
        let path = root.join("mcp-v1.dat");
        std::fs::write(&path, b"damaged")?;
        let broken = Registry::new(root.clone());
        assert!(broken.restore(&root).is_err());
        assert!(broken.create(Grant::software("test".into())).is_err());
        assert!(Server::start(&broken, Some(0), None).is_err());
        assert_eq!(std::fs::read(path)?, b"damaged");
        Ok(())
    }
}
