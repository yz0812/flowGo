//! Built-in plugins. Each one is small, synchronous and free of I/O except where
//! its purpose requires it (adapter inventory, process list).
mod calc;
mod convert;
mod hash;
mod kill;
mod net;
mod saved;
mod time;
mod web;

use crate::Plugin;

pub const CALCULATOR: &str = "builtin.calculator";
pub const TIME: &str = "builtin.time";
pub const NETWORK: &str = "builtin.network";
pub const CONVERT: &str = "builtin.convert";
pub const HASH: &str = "builtin.hash";
pub const WEB: &str = "builtin.web";
pub const KILL: &str = "builtin.kill";
pub const SNIPPET: &str = "builtin.snippet";
pub const WORKSPACE: &str = "builtin.workspace";

pub fn all() -> Vec<Box<dyn Plugin>> {
    vec![
        Box::new(calc::Calculator::new()),
        Box::new(time::Time::new()),
        Box::new(convert::Convert::new()),
        Box::new(net::Network::new()),
        Box::new(hash::Hash::new()),
        Box::new(web::Web::new()),
        Box::new(kill::Kill::new()),
        Box::new(saved::Snippets::new()),
        Box::new(saved::Workspaces::new()),
    ]
}

/// RFC 3986 unreserved characters stay, everything else is percent-encoded as UTF-8.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
