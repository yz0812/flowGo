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

#[derive(Deserialize)]
struct LegacyAccount {
    grant: Grant,
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    service: ServiceSettings,
    #[serde(default)]
    grant: Grant,
    #[serde(default)]
    stats: Stats,
    #[serde(default, skip_serializing)]
    accounts: BTreeMap<Uuid, LegacyAccount>,
}

#[derive(Default)]
pub(super) struct Disk {
    path: Option<PathBuf>,
    service: ServiceSettings,
    pub(super) dirty: bool,
    pub(super) stopped: bool,
    failed: bool,
    pub(super) unreadable: bool,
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
                grant: self.grant.clone(),
                stats: self.stats.clone(),
                accounts: BTreeMap::new(),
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
        for root in saved
            .grant
            .roots
            .iter()
            .chain(saved.accounts.values().flat_map(|a| &a.grant.roots))
        {
            if s.index.roots.contains(root) {
                directory_identity(&root.path)?;
            }
        }
        s.stats = saved.stats;
        let mut changed = !saved.accounts.is_empty();
        let mut grant = if let Some(account) = saved.accounts.into_values().find_map(|mut a| {
            s.prune_roots(&mut a.grant);
            s.validate_grant(&a.grant).ok().map(|()| a.grant)
        }) {
            account
        } else {
            let mut grant = saved.grant;
            if s.prune_roots(&mut grant) {
                changed = true;
            }
            if s.validate_grant(&grant).is_err() {
                grant = Grant::default();
                changed = true;
            }
            grant
        };
        if s.prune_roots(&mut grant) {
            changed = true;
        }
        s.grant = grant;
        s.disk = Disk {
            service,
            path: Some(path),
            stopped: true,
            ..Default::default()
        };
        if changed {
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
        s.cancel();
        s.disk.stopped = true;
        if s.disk.path.is_some() && s.disk.dirty {
            let _ = s.persist();
        }
    }

    /// Drop in-memory authority without erasing saved permissions.
    pub fn suspend(&self) {
        self.offline();
        let mut s = self.lock();
        s.grant = Grant::default();
        s.disk.path = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Server, tests_support::Fixture};

    #[test]
    fn restart_keeps_permissions_settings_and_usage() -> io::Result<()> {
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
        original.save_grant(f.grant()).unwrap();
        original
            .begin("req", "count", false, 5000)
            .unwrap()
            .finish(None, 123)
            .unwrap();
        let mut edited = f.grant();
        edited.tools[2] = false;
        original.save_grant(edited.clone()).unwrap();
        drop(server);
        assert!(original.begin("after", "count", false, 5000).is_err());
        original.suspend();
        let bytes = std::fs::read(root.join("mcp-v1.dat"))?;
        assert!(!bytes.windows(3).any(|w| w == b"fg_"));
        let reopen = || {
            let r = Registry::new(root.clone());
            r.publish(&f.config, &f.view);
            let service = r.restore(&root).unwrap();
            (r, service)
        };
        let (r, saved) = reopen();
        assert_eq!(saved, config);
        assert_eq!(r.grant(), edited);
        assert_eq!(r.stats().bytes, 123);
        let _server = Server::start(&r, Some(saved.port), Some(&f.base))?;
        assert_eq!(
            r.begin("x", "count", false, 1000).err(),
            Some("TOOL_DISABLED")
        );
        drop(_server);
        r.save_service(ServiceSettings {
            enabled: false,
            ..config
        })?;
        let (r, saved) = reopen();
        assert!(!saved.enabled);
        let _server = Server::start(&r, Some(saved.port), Some(&f.base))?;
        r.clear_grant();
        assert_eq!(reopen().0.grant(), Grant::default());
        Ok(())
    }

    #[test]
    fn legacy_snapshot_migrates_first_valid_grant_without_credentials() -> io::Result<()> {
        let f = Fixture::new();
        let root = f.base.join("项目甲/state");
        let legacy_id = Uuid::new_v4();
        let mut legacy_grant = f.grant();
        legacy_grant.history = true;
        let legacy = serde_json::json!({
            "service": ServiceSettings { enabled: true, port: 8286, http: true, stdio: false },
            "accounts": {
                legacy_id.to_string(): {
                    "key": "fg_legacy_secret_token_should_not_remain",
                    "installed_agents": ["Codex"],
                    "grant": {
                        "name": "legacy",
                        "roots": legacy_grant.roots,
                        "names": legacy_grant.names,
                        "content": legacy_grant.content,
                        "history": legacy_grant.history,
                        "global": legacy_grant.global,
                        "tools": legacy_grant.tools,
                        "extra": legacy_grant.extra,
                        "management": legacy_grant.management,
                    },
                    "stats": Stats::default(),
                }
            },
            "stats": Stats::default(),
        });
        flowgo_storage::atomic_write(
            &root.join("mcp-v1.dat"),
            &protect_local(&serde_json::to_vec(&legacy)?, CONTEXT)?,
        )?;
        let restored = Registry::new(root.clone());
        restored.publish(&f.config, &f.view);
        assert!(restored.restore(&root)?.enabled);
        assert_eq!(restored.grant(), legacy_grant);
        let raw = unprotect_local(&std::fs::read(root.join("mcp-v1.dat"))?, CONTEXT)?;
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("fg_legacy_secret_token"));
        assert!(!text.contains("accounts"));
        Ok(())
    }

    #[test]
    fn removed_roots_are_pruned_and_bad_snapshots_are_not_replaced() -> io::Result<()> {
        let f = Fixture::new();
        let root = f.base.join("项目甲/state");
        f.registry.restore(&root)?;
        f.registry.save_grant(f.grant()).unwrap();
        let fresh = Registry::new(root.clone());
        fresh.restore(&root)?;
        assert!(fresh.grant().roots.is_empty());
        assert!(!fresh.grant().enabled("count"));
        assert!(fresh.grant().enabled("server_diagnostics"));
        fresh.clear_grant();
        let path = root.join("mcp-v1.dat");
        std::fs::write(&path, b"damaged")?;
        let broken = Registry::new(root.clone());
        assert!(broken.restore(&root).is_err());
        assert!(broken.save_grant(Grant::software()).is_err());
        assert!(Server::start(&broken, Some(0), None).is_err());
        assert_eq!(std::fs::read(path)?, b"damaged");
        Ok(())
    }
}
