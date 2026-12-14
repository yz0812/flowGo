//! No unverified changelog or publisher-supplied text reaches the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verification {
    pub version: [u32; 3],
    pub size: u64,
    pub trusted: bool,
    pub compatible: bool,
    pub intact: bool,
    pub notes: Option<(String, String)>,
}
impl Verification {
    pub fn accepted(&self) -> bool {
        self.trusted && self.compatible && self.intact
    }
    pub fn label(&self) -> String {
        let [a, b, c] = self.version;
        format!("{a}.{b}.{c}")
    }
}
