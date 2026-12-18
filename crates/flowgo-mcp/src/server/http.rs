use super::{Host, MAX_REQUEST};
use crate::{VERSION, wire};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

const MAX_HEADER: usize = 8192;
type Failure = u16;
fn inspect(
    req: &httparse::Request<'_, '_>,
    host: &Host,
    port: u16,
) -> Result<(usize, bool, String), Failure> {
    let header = |name: &str| -> Result<Option<&str>, Failure> {
        let mut fields = req
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let first = fields.next();
        if fields.next().is_some() {
            return Err(400);
        }
        first
            .map(|h| std::str::from_utf8(h.value).map_err(|_| 400u16))
            .transpose()
    };
    let address = format!("127.0.0.1:{port}");
    if header("Host")? != Some(&address)
        || header("Origin")?.is_some_and(|o| o != format!("http://{address}"))
    {
        return Err(403);
    }
    if req.path != Some("/mcp") {
        return Err(404);
    }
    if req.method != Some("POST") {
        return Err(405);
    }
    if req.version != Some(1)
        || header("Transfer-Encoding")?.is_some()
        || header("Content-Encoding")?.is_some()
    {
        return Err(400);
    }
    if !header("Content-Type")?.is_some_and(|h| {
        h.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
    }) {
        return Err(415);
    }
    if !host.active() || host.registry.is_stopped() {
        return Err(401);
    }
    let version = header("MCP-Protocol-Version")?;
    if version.is_some_and(|v| v != VERSION) {
        return Err(400);
    }
    let size = header("Content-Length")?
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .ok_or(400u16)?;
    if size > MAX_REQUEST {
        return Err(413);
    }
    // Distinct agents may reuse identical JSON-RPC IDs across requests.
    let prefix = match header("X-FlowGo-Agent")? {
        Some(name)
            if (1..=64).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            format!("http:{name}:")
        }
        Some(_) => return Err(400),
        None => "http:".to_owned(),
    };
    Ok((size, version.is_some(), prefix))
}

fn receive(host: &Host, stream: &mut TcpStream) -> Result<(Vec<u8>, bool, String), Failure> {
    let port = stream.local_addr().map_err(|_| 400u16)?.port();
    let start = Instant::now();
    let mut data = Vec::new();
    let mut part = [0; 4096];
    let mut checked = None;
    loop {
        if !host.active() || start.elapsed() > Duration::from_secs(4) {
            return Err(408);
        }
        let n = match stream.read(&mut part) {
            Ok(0) => return Err(400),
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(_) => return Err(400),
        };
        data.extend_from_slice(&part[..n]);
        if checked.is_none() {
            let mut headers = [httparse::EMPTY_HEADER; 40];
            let mut req = httparse::Request::new(&mut headers);
            match req.parse(&data).map_err(|_| 400u16)? {
                httparse::Status::Partial if data.len() < MAX_HEADER => continue,
                httparse::Status::Complete(n) if n <= MAX_HEADER => {
                    let (len, version, prefix) = inspect(&req, host, port)?;
                    checked = Some((n, len, version, prefix));
                }
                _ => return Err(413),
            }
        }
        if let Some((offset, len, version, ref prefix)) = checked {
            if data.len() > offset + len {
                return Err(400);
            }
            if data.len() == offset + len {
                return Ok((data.split_off(offset), version, prefix.clone()));
            }
        }
    }
}
fn respond(stream: &mut TcpStream, code: u16, data: Option<Value>) -> io::Result<()> {
    let reason = match code {
        200 => "OK",
        202 => "Accepted",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        _ => "Bad Request",
    };
    let extra = if code == 405 { "Allow: POST\r\n" } else { "" };
    let body = data.map(|v| v.to_string()).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())
}

pub(super) fn serve(host: &Host, mut stream: TcpStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.set_write_timeout(Some(Duration::from_millis(400)))?;
    let (data, version, prefix) = match receive(host, &mut stream) {
        Ok(v) => v,
        Err(code) => return respond(&mut stream, code, None),
    };
    let value = match wire::parse(&data) {
        Ok(v) => v,
        Err(e) => return respond(&mut stream, 400, Some(e)),
    };
    if !version && value["method"] != "initialize" {
        return respond(&mut stream, 400, None);
    }
    let reply = host.registry.dispatch(&prefix, &value);
    if !host.active() || host.registry.is_stopped() {
        return respond(&mut stream, 401, None);
    }
    respond(&mut stream, if reply.is_some() { 200 } else { 202 }, reply)
}
