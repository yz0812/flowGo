use crate::{Context, Item, ItemAction, Manifest, Plugin, Query};
use md5::Digest as _;

pub struct Hash {
    manifest: Manifest,
}
impl Hash {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::HASH,
                "UUID 与哈希",
                "uuid 生成随机 UUID；md5/sha1/sha256 后接文本计算 UTF-8 摘要",
                &[
                    ("uuid", "生成 UUID", &["uuid", "guid"]),
                    ("md5", "MD5", &["md5"]),
                    ("sha1", "SHA-1", &["sha1"]),
                    ("sha256", "SHA-256", &["sha256"]),
                ],
            ),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Plugin for Hash {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        if q.feature == "uuid" {
            let id = uuid::Uuid::new_v4();
            let rows = [
                (id.to_string(), cx.l("UUID v4 · 每次输入都会重新生成", "UUID v4 · regenerated on every keystroke")),
                (id.to_string().to_uppercase(), cx.l("大写", "Uppercase")),
                (id.simple().to_string(), cx.l("无连字符", "No hyphens")),
            ];
            return rows
                .into_iter()
                .map(|(v, label)| Item::new(v.clone(), label, ItemAction::copy(v)).icon("pen").score(90))
                .collect();
        }
        if q.text.is_empty() {
            return vec![Item::new(
                format!("{} …", q.keyword),
                cx.l("在关键字后输入要计算摘要的文本", "Type text after the keyword"),
                ItemAction::copy(""),
            )
            .icon("pen")];
        }
        let data = q.text.as_bytes();
        let digest = match q.feature.as_str() {
            "md5" => hex(&md5::Md5::digest(data)),
            "sha1" => {
                use sha1::Digest;
                hex(&sha1::Sha1::digest(data))
            }
            "sha256" => {
                use sha2::Digest;
                hex(&sha2::Sha256::digest(data))
            }
            _ => return vec![],
        };
        let label = format!("{} · UTF-8 · {} {}", q.feature.to_uppercase(), data.len(), cx.l("字节", "bytes"));
        vec![
            Item::new(digest.clone(), label, ItemAction::copy(digest.clone())).icon("pen").score(90),
            Item::new(digest.to_uppercase(), cx.l("大写", "Uppercase"), ItemAction::copy(digest.to_uppercase()))
                .icon("pen")
                .score(80),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Preferences;
    #[test]
    fn digests() {
        let p = Preferences::default();
        let cx = Context { prefs: &p, english: false };
        let q = |f: &str, t: &str| Query { feature: f.into(), keyword: f.into(), text: t.into(), mode: crate::Mode::Keyword };
        let h = Hash::new();
        assert_eq!(h.query(&q("sha1", "abc"), &cx)[0].title, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            h.query(&q("sha256", "abc"), &cx)[0].title,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(h.query(&q("uuid", ""), &cx)[0].title.len(), 36);
    }
}
