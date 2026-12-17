//! 插件私有键值存储：`data_root/<plugin-id>/kv.json`。
//!
//! 限制：最多 256 个键，键与值的总字节数不超过 1 MiB，单个键不超过 256 字节。
//! 写入先写临时文件再 rename，进程崩溃时不会留下半截 JSON。
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

pub const MAX_KEYS: usize = 256;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_KEY: usize = 256;

pub(crate) struct Kv {
    path: PathBuf,
    map: Option<BTreeMap<String, String>>,
}

impl Kv {
    pub fn new(path: PathBuf) -> Self {
        Self { path, map: None }
    }

    /// 首次访问时读取文件；文件缺失、过大或损坏都视为空表。
    fn map(&mut self) -> &mut BTreeMap<String, String> {
        self.map.get_or_insert_with(|| {
            let ok = std::fs::metadata(&self.path).is_ok_and(|m| m.len() <= (MAX_BYTES * 2) as u64);
            ok.then(|| std::fs::read_to_string(&self.path).ok())
                .flatten()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        })
    }

    pub fn get(&mut self, key: &str) -> Option<String> {
        self.map().get(key).cloned()
    }

    /// 写入一个键；`value` 为空字符串表示删除。超出限制或写盘失败时返回 false 且不改变内存状态。
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        if key.is_empty() || key.len() > MAX_KEY {
            return false;
        }
        let mut next = self.map().clone();
        if value.is_empty() {
            if next.remove(key).is_none() {
                return true;
            }
        } else {
            if next.get(key).is_some_and(|v| v == value) {
                return true;
            }
            next.insert(key.to_string(), value.to_string());
        }
        let total: usize = next.iter().map(|(k, v)| k.len() + v.len()).sum();
        if next.len() > MAX_KEYS || total > MAX_BYTES {
            return false;
        }
        if self.persist(&next).is_err() {
            return false;
        }
        self.map = Some(next);
        true
    }

    fn persist(&self, map: &BTreeMap<String, String>) -> std::io::Result<()> {
        let dir = self.path.parent().expect("kv 路径必须有父目录");
        std::fs::create_dir_all(dir)?;
        let tmp = self.path.with_extension(format!("json.tmp-{}", std::process::id()));
        let text = serde_json::to_vec(map).map_err(std::io::Error::other)?;
        let result = (|| {
            let mut f = std::fs::File::create(&tmp)?;
            // 不 fsync：tmp + rename 已保证不会读到半截文件；断电时最坏丢失最近一次写入。
            f.write_all(&text)?;
            drop(f);
            std::fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("flowgo-kv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("p").join("kv.json")
    }

    #[test]
    fn persists_and_enforces_limits() {
        let path = temp("limits");
        let mut kv = Kv::new(path.clone());
        assert_eq!(kv.get("a"), None);
        assert!(kv.set("a", "1"));
        assert!(!kv.set("", "x"));
        assert!(!kv.set(&"k".repeat(MAX_KEY + 1), "x"));
        assert_eq!(Kv::new(path.clone()).get("a").as_deref(), Some("1"));
        // 空值删除
        assert!(kv.set("a", ""));
        assert_eq!(Kv::new(path.clone()).get("a"), None);
        // 键数量上限
        for i in 0..MAX_KEYS {
            assert!(kv.set(&format!("k{i}"), "v"), "第 {i} 个键");
        }
        assert!(!kv.set("overflow", "v"));
        assert!(kv.set("k0", "覆盖已有键仍然允许"));
        // 总大小上限
        let mut kv = Kv::new(temp("bytes"));
        assert!(kv.set("big", &"x".repeat(MAX_BYTES - 3)));
        assert!(!kv.set("b2", "yy"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }
}
