use crate::{Context, Item, ItemAction, Manifest, Plugin, Query};
use flowgo_platform::windows::network;

pub struct Network {
    manifest: Manifest,
}
impl Network {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::NETWORK,
                "本机网络",
                "ip 列出各网卡的 IPv4/IPv6，mac 列出网卡物理地址。只读取本机网卡表，不访问网络",
                &[("ip", "本机 IP 地址", &["ip", "本机ip", "ipconfig"]), ("mac", "网卡 MAC 地址", &["mac"])],
            ),
        }
    }
}
impl Plugin for Network {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        let Ok(adapters) = network::adapters() else {
            return vec![Item::new(
                cx.l("无法读取网卡信息", "Unable to read adapters"),
                "",
                ItemAction::copy(""),
            )
            .icon("network")];
        };
        let filter = q.text.to_lowercase();
        let only = match filter.as_str() {
            "4" | "v4" | "ipv4" => Some(false),
            "6" | "v6" | "ipv6" => Some(true),
            _ => None,
        };
        let mut out = vec![];
        for (rank, a) in adapters.iter().enumerate() {
            if q.feature == "mac" {
                if let Some(mac) = &a.mac
                    && (filter.is_empty() || a.name.to_lowercase().contains(&filter))
                {
                    out.push(
                        Item::new(mac.clone(), format!("{} · MAC", a.name), ItemAction::copy(mac.clone()))
                            .icon("network")
                            .score(90u8.saturating_sub(rank as u8)),
                    );
                }
                continue;
            }
            for ip in &a.addresses {
                if only.is_some_and(|v6| v6 != ip.is_ipv6())
                    || (only.is_none() && !filter.is_empty() && !a.name.to_lowercase().contains(&filter))
                {
                    continue;
                }
                let mut sub = format!("{} · {}", a.name, if ip.is_ipv6() { "IPv6" } else { "IPv4" });
                if a.gateway {
                    sub.push_str(cx.l(" · 默认出口", " · default route"));
                }
                let score = if a.gateway && ip.is_ipv4() { 95 } else { 80u8.saturating_sub(rank as u8) };
                out.push(Item::new(ip.to_string(), sub, ItemAction::copy(ip.to_string())).icon("network").score(score));
            }
        }
        out
    }
}
