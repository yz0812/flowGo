//! Workspace steps: data-only references to reviewed launch IDs.
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum When {
    #[default]
    Always,
    Success,
    Failure,
    Skipped,
    AllSucceeded,
    AnyFailure,
    Running,
    Absent,
}
#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Binding {
    #[default]
    None,
    Input,
    Profile,
    Folder,
}
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub when: When,
    /// One-based index of a prior step. None means previous.
    pub after: Option<usize>,
    pub skip_errors: bool,
    #[serde(skip_serializing_if = "default_binding")]
    pub binding: Binding,
    #[serde(skip_serializing_if = "default_timeout")]
    pub timeout_secs: u32,
    pub monitor: u32,
    pub right: bool,
}
fn default_binding(b: &Binding) -> bool {
    *b == Binding::None
}
fn default_timeout(t: &u32) -> bool {
    *t == 0
}
impl Step {
    pub fn timeout(&self) -> u32 {
        if self.timeout_secs == 0 {
            8
        } else {
            self.timeout_secs
        }
    }
}
