//! Local adapter inventory. Reads the IP Helper table only: no DNS, no probes, no sockets.
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};
use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
    NetworkManagement::{
        IpHelper::{
            GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
            GetAdaptersAddresses, IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub mac: Option<String>,
    pub addresses: Vec<IpAddr>,
    /// The adapter has a default gateway, so it most likely carries outbound traffic.
    pub gateway: bool,
}

fn wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: IP Helper strings are NUL-terminated and live as long as the buffer.
    unsafe {
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }
}

fn usable(ip: &IpAddr) -> bool {
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        && match ip {
            IpAddr::V4(v4) => !v4.is_broadcast(),
            IpAddr::V6(_) => true,
        }
}

/// Running, non-loopback adapters with at least one usable address.
/// Outbound adapters come first, then IPv4 before IPv6 inside each adapter.
pub fn adapters() -> io::Result<Vec<Adapter>> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | 0x10; // INCLUDE_GATEWAYS
    let mut size: u32 = 16 * 1024;
    let mut buffer: Vec<u64>;
    loop {
        buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: buffer is 8-byte aligned and size is its byte length.
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match rc {
            ERROR_SUCCESS => break,
            ERROR_BUFFER_OVERFLOW if size < 4 * 1024 * 1024 => continue,
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
    let mut out = vec![];
    let mut node = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !node.is_null() {
        // SAFETY: linked list produced by GetAdaptersAddresses inside `buffer`.
        let a = unsafe { &*node };
        node = a.Next;
        if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
            continue;
        }
        let mut addresses = vec![];
        let mut unicast = a.FirstUnicastAddress;
        while !unicast.is_null() {
            // SAFETY: same buffer; sockaddr family decides the concrete layout.
            unsafe {
                let u = &*unicast;
                unicast = u.Next;
                let sa = u.Address.lpSockaddr;
                if sa.is_null() {
                    continue;
                }
                let ip = match (*sa).sa_family {
                    AF_INET => {
                        let v = &*sa.cast::<SOCKADDR_IN>();
                        IpAddr::V4(Ipv4Addr::from(u32::from_be(v.sin_addr.S_un.S_addr)))
                    }
                    AF_INET6 => {
                        let v = &*sa.cast::<SOCKADDR_IN6>();
                        IpAddr::V6(Ipv6Addr::from(v.sin6_addr.u.Byte))
                    }
                    _ => continue,
                };
                if usable(&ip) {
                    addresses.push(ip);
                }
            }
        }
        if addresses.is_empty() {
            continue;
        }
        addresses.sort_by_key(|ip| (ip.is_ipv6(), link_local(ip)));
        let len = (a.PhysicalAddressLength as usize).min(a.PhysicalAddress.len());
        let mac = (len == 6).then(|| {
            a.PhysicalAddress[..len]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join("-")
        });
        let mut name = wide(a.FriendlyName);
        if name.is_empty() {
            name = wide(a.Description);
        }
        out.push(Adapter {
            name,
            mac,
            addresses,
            gateway: !a.FirstGatewayAddress.is_null(),
        });
    }
    out.sort_by_key(|a| !a.gateway);
    Ok(out)
}

fn link_local(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn inventory_is_readable_and_excludes_loopback() {
        for a in super::adapters().unwrap() {
            assert!(!a.addresses.is_empty());
            assert!(a.addresses.iter().all(|ip| !ip.is_loopback()));
            if let Some(mac) = &a.mac {
                assert_eq!(mac.len(), 17);
            }
        }
    }
}
