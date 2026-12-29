//! One JSON-RPC endpoint. HTTP requests are stateless. A pipe has its own request IDs.
use crate::{Registry, VERSION};
use serde_json::{Value, json};

fn error(id: &Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
}
fn valid_id(id: &Value) -> bool {
    id.is_i64()
        || id.is_u64()
        || id
            .as_str()
            .is_some_and(|s| s.len() <= 128 && !s.chars().any(char::is_control))
}
fn result(id: &Value, data: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":data})
}
pub(crate) fn problem(code: i64, msg: &str) -> Value {
    error(&Value::Null, code, msg)
}

impl Registry {
    /// Register before the pipe reads the next frame. In particular a
    /// cancellation sent immediately after a write must not overtake it.
    pub(crate) fn prepare_rpc(
        &self,
        prefix: &str,
        value: &Value,
    ) -> impl FnOnce() -> Value + use<> {
        let id = value["id"].clone();
        let params = &value["params"];
        let operation = flowgo_core::diagnostics::Operation::begin();
        let start = std::time::Instant::now();
        let prepared = if valid_id(&id) {
            params["name"]
                .as_str()
                .ok_or("INVALID_PARAMS")
                .and_then(|name| {
                    self.prepare(
                        &format!("{prefix}{id}"),
                        name,
                        params.get("arguments").unwrap_or(&json!({})),
                    )
                })
        } else {
            Err("INVALID_REQUEST")
        };
        let registry = self.clone();
        move || {
            let outcome = prepared.and_then(|execute| execute());
            registry.report(operation, start, outcome.as_ref().err().copied());
            let (data, body, is_error) = match outcome {
                Ok(out) => (out.data, out.body, false),
                Err("INVALID_REQUEST") => return problem(-32600, "INVALID_REQUEST"),
                Err("INVALID_PARAMS" | "UNKNOWN_TOOL") => {
                    return error(&id, -32602, "INVALID_PARAMS");
                }
                Err("CANCELLED") => return error(&id, -32800, "CANCELLED"),
                Err(code) => (json!({"code":code,"operation":operation.id()}), None, true),
            };
            let mut blocks = vec![json!({"type":"text","text":data.to_string()})];
            if let Some(text) = body {
                blocks.push(json!({"type":"text","text":text}));
            }
            result(
                &id,
                json!({"content":blocks,"structuredContent":data,"isError":is_error}),
            )
        }
    }
    pub(crate) fn dispatch(&self, prefix: &str, value: &Value) -> Option<Value> {
        let method = value["method"].as_str()?;
        let id = &value["id"];
        let params = &value["params"];
        if value.get("id").is_none() && method.starts_with("notifications/") {
            if method == "notifications/cancelled" && valid_id(&params["requestId"]) {
                self.cancel(&format!("{prefix}{}", params["requestId"]));
            }
            return None;
        }
        if !valid_id(id) || value["jsonrpc"] != "2.0" {
            return Some(problem(-32600, "INVALID_REQUEST"));
        }
        if self.is_stopped() {
            return Some(error(id, -32001, "UNAUTHORIZED"));
        }
        let grant = self.grant();
        Some(match method {
            "initialize" => match params.get("protocolVersion").and_then(Value::as_str) {
                Some(requested) => {
                    let negotiated = if crate::supports_version(requested) {
                        requested
                    } else {
                        VERSION
                    };
                    result(
                        id,
                        json!({
                            "protocolVersion": negotiated,
                            "capabilities": {"tools": {"listChanged": false}},
                            "serverInfo": {"name": "flowGo", "version": env!("CARGO_PKG_VERSION")},
                            "instructions": crate::INSTRUCTIONS
                        }),
                    )
                }
                None => error(id, -32602, "INVALID_PARAMS"),
            },
            "ping" => result(id, json!({})),
            "tools/list" => result(
                id,
                json!({"tools":crate::all_tools().into_iter()
                .filter(|t|grant.enabled(t["name"].as_str().unwrap())).collect::<Vec<_>>()}),
            ),
            "tools/call" => self.prepare_rpc(prefix, value)(),
            _ => error(id, -32601, "METHOD_NOT_FOUND"),
        })
    }
}

pub(crate) fn parse(bytes: &[u8]) -> std::result::Result<Value, Value> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| problem(-32700, "PARSE_ERROR"))?;
    if v["jsonrpc"] != "2.0"
        || !v["method"].is_string()
        || v.get("params").is_some_and(|p| !p.is_object())
    {
        return Err(problem(-32600, "INVALID_REQUEST"));
    }
    Ok(v)
}
