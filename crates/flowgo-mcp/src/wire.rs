//! One JSON-RPC endpoint. HTTP requests are stateless. A pipe has its own request IDs.
use crate::{Client, Registry, VERSION};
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
    pub(crate) fn dispatch(&self, client: Client, prefix: &str, value: &Value) -> Option<Value> {
        let method = value["method"].as_str()?;
        let id = &value["id"];
        let params = &value["params"];
        if value.get("id").is_none() && method.starts_with("notifications/") {
            if method == "notifications/cancelled" && valid_id(&params["requestId"]) {
                self.cancel(client, &format!("{prefix}{}", params["requestId"]));
            }
            return None;
        }
        if !valid_id(id) || value["jsonrpc"] != "2.0" {
            return Some(problem(-32600, "INVALID_REQUEST"));
        }
        let Some(grant) = self.grant(client) else {
            return Some(error(id, -32001, "UNAUTHORIZED"));
        };
        let invalid = || error(id, -32602, "INVALID_PARAMS");
        Some(match method {
            "initialize" if params["protocolVersion"] != VERSION => {
                error(id, -32602, "UNSUPPORTED_PROTOCOL_VERSION")
            }
            "initialize" => result(
                id,
                json!({"protocolVersion":VERSION,"capabilities":{"tools":{"listChanged":false}},
                "serverInfo":{"name":"flowGo","version":env!("CARGO_PKG_VERSION")}}),
            ),
            "ping" => result(id, json!({})),
            "tools/list" => result(
                id,
                json!({"tools":crate::all_tools().into_iter()
                .filter(|t|grant.enabled(t["name"].as_str().unwrap())).collect::<Vec<_>>()}),
            ),
            "tools/call" => {
                let Some(name) = params["name"].as_str() else {
                    return Some(invalid());
                };
                let empty = json!({});
                let arguments = params.get("arguments").unwrap_or(&empty);
                let operation = flowgo_core::diagnostics::Operation::begin();
                let start = std::time::Instant::now();
                let outcome = self.call(client, &format!("{prefix}{id}"), name, arguments);
                self.report(client, operation, start, outcome.as_ref().err().copied());
                let (data, body, is_error) = match outcome {
                    Ok(out) => (out.data, out.body, false),
                    Err("INVALID_PARAMS" | "UNKNOWN_TOOL") => return Some(invalid()),
                    Err("CANCELLED") => return Some(error(id, -32800, "CANCELLED")),
                    Err(code) => (json!({"code":code,"operation":operation.id()}), None, true),
                };
                let mut blocks = vec![json!({"type":"text","text":data.to_string()})];
                if let Some(text) = body {
                    blocks.push(json!({"type":"text","text":text}));
                }
                result(
                    id,
                    json!({"content":blocks,"structuredContent":data,"isError":is_error}),
                )
            }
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
