//! Diagnostics accept no free-form payloads.
pub mod report;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Code {
    HotkeyConflict,
    LaunchFailed,
    SourceUnavailable,
    SaveFailed,
    LoadFailed,
    TrayUnavailable,
    IndexFallback,
    AccessDenied,
    SearchFailed,
    WakeFailed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Module {
    Desktop,
    Settings,
    Provider,
    Action,
    Index,
    Mcp,
    Search,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Start,
    Register,
    Scan,
    Query,
    Execute,
    Commit,
    Authorize,
    Finish,
}
#[derive(Clone, Copy, Debug)]
pub struct Operation(Uuid);
impl Operation {
    pub fn begin() -> Self {
        Self(Uuid::new_v4())
    }
    pub fn id(self) -> String {
        self.0.simple().to_string()
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub operation: Operation,
    pub module: Module,
    pub level: Level,
    pub stage: Stage,
    pub elapsed_ms: u64,
    pub code: Option<Code>,
    pub os_error: Option<i32>,
}
impl Event {
    pub fn failure(module: Module, stage: Stage, code: Code, os_error: Option<i32>) -> Self {
        Self {
            operation: Operation::begin(),
            module,
            level: Level::Error,
            stage,
            elapsed_ms: 0,
            code: Some(code),
            os_error,
        }
    }
}

pub trait Diagnostics: Send + Sync {
    fn record(&self, event: Event);
}
impl Diagnostics for () {
    fn record(&self, _: Event) {}
}
