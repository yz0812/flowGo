//! Only structural diagnostic fields can enter a report. External JSON is
//! decoded back to this schema instead of being copied into the preview.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    QuarterHour,
    #[default]
    Hour,
    Day,
    Week,
}
impl Period {
    pub fn seconds(self) -> u64 {
        match self {
            Self::QuarterHour => 900,
            Self::Hour => 3600,
            Self::Day => 86_400,
            Self::Week => 604_800,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub period: Period,
    pub module: Option<Module>,
    pub level: Option<Level>,
    pub operation: String,
}
impl Filter {
    pub fn valid(&self) -> bool {
        let id = self.operation.trim();
        id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
    }
    pub fn matches(&self, entry: &Entry) -> bool {
        let id = self.operation.trim();
        self.module.is_none_or(|module| module == entry.module)
            && self.level.is_none_or(|level| level == entry.level)
            && entry
                .operation
                .get(..id.len())
                .is_some_and(|v| v.eq_ignore_ascii_case(id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Success,
    Failure,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub utc_s: u64,
    pub version: String,
    pub level: Level,
    pub module: Module,
    pub event: Option<Code>,
    pub operation: String,
    pub stage: Stage,
    pub elapsed_ms: u64,
    pub result: Outcome,
    pub os_error: Option<i32>,
}
impl Entry {
    pub fn new(e: Event, utc_s: u64) -> Self {
        Self {
            utc_s,
            version: env!("CARGO_PKG_VERSION").into(),
            level: e.level,
            module: e.module,
            event: e.code,
            operation: e.operation.id(),
            stage: e.stage,
            elapsed_ms: e.elapsed_ms,
            result: if e.code.is_some() {
                Outcome::Failure
            } else {
                Outcome::Success
            },
            os_error: e.os_error,
        }
    }
    pub fn valid(&self) -> bool {
        let id = self.operation.as_bytes();
        let mut parts = self.version.split('.');
        id.len() == 32
            && id
                .iter()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && id[12] == b'4'
            && matches!(id[16], b'8' | b'9' | b'a' | b'b')
            && (0..3).all(|_| {
                parts.next().is_some_and(|s| {
                    !s.is_empty() && s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit())
                })
            })
            && parts.next().is_none()
            && self.event.is_some() == (self.result == Outcome::Failure)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub filter: Filter,
    pub start: u64,
    pub end: u64,
    pub entries: Vec<Entry>,
    pub skipped: usize,
    pub bytes: usize,
}
impl Report {
    pub fn empty(filter: Filter, end: u64) -> Self {
        Self {
            start: end.saturating_sub(filter.period.seconds()),
            end,
            filter,
            ..Default::default()
        }
    }
    pub fn includes(&self, entry: &Entry) -> bool {
        (self.start..=self.end).contains(&entry.utc_s) && self.filter.matches(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_operation_prefix_and_typed_fields_are_searchable() {
        let event = Event::failure(
            Module::Desktop,
            Stage::Register,
            Code::HotkeyConflict,
            Some(1409),
        );
        let row = Entry::new(event, 11);
        assert!(row.valid());
        let mut f = Filter {
            operation: row.operation[..7].to_ascii_uppercase(),
            level: Some(Level::Error),
            ..Default::default()
        };
        assert!(f.valid() && f.matches(&row));
        f.level = Some(Level::Warn);
        assert!(!f.matches(&row));
        f.operation = "secret=".into();
        assert!(!f.valid());
        let mut bad = row.clone();
        bad.version = "1.0.0-private".into();
        assert!(!bad.valid());
        bad = row;
        bad.operation = "0".repeat(32);
        assert!(!bad.valid());
    }
}
