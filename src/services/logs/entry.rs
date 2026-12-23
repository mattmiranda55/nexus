use std::path::{Path, PathBuf};

use serde::Serialize;

/// Monolog's levels, which the Rust and Go loggers' levels are a subset of (plus `trace`), from
/// least to most severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Trace,
    Debug,
    Info,
    Notice,
    Warning,
    Error,
    Critical,
    Alert,
    Emergency,
}

impl Level {
    pub const ALL: [Self; 9] = [
        Self::Emergency,
        Self::Alert,
        Self::Critical,
        Self::Error,
        Self::Warning,
        Self::Notice,
        Self::Info,
        Self::Debug,
        Self::Trace,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "trace" => Self::Trace,
            "debug" => Self::Debug,
            "info" => Self::Info,
            "notice" => Self::Notice,
            "warn" | "warning" => Self::Warning,
            "error" => Self::Error,
            "critical" => Self::Critical,
            "alert" => Self::Alert,
            "emergency" => Self::Emergency,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Notice => "notice",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
            Self::Alert => "alert",
            Self::Emergency => "emergency",
        }
    }

    pub fn is_error(self) -> bool {
        self >= Self::Error
    }
}

/// A place in the source that a log line names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub file: String,
    pub line: u32,
}

impl Frame {
    /// Rust's locations are relative to the project; PHP's and Go's are absolute.
    pub fn path(&self, project: &Path) -> PathBuf {
        project.join(&self.file)
    }
}

/// One log record, with the lines (a stack trace, structured fields) that belong to it.
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    /// Stays with the entry while older ones are dropped, unlike its position.
    #[serde(skip)]
    pub id: u64,
    pub time: String,
    pub level: Level,
    /// PHP's environment, or the Rust target or span the record came from.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<Frame>,
}

impl Entry {
    pub fn matches(&self, needle: &str) -> bool {
        let needle = needle.trim().to_lowercase();

        needle.is_empty()
            || [&self.message, &self.source, &self.time]
                .into_iter()
                .chain(&self.details)
                .any(|text| text.to_lowercase().contains(&needle))
    }

    /// The entry as text, for the clipboard.
    pub fn text(&self) -> String {
        let mut text = format!(
            "[{}] {}: {}",
            self.time,
            self.level.name().to_uppercase(),
            self.message
        );
        for line in &self.details {
            text.push('\n');
            text.push_str(line);
        }

        text
    }
}

/// The time a set of entries covers, to find them again among the others. Timestamps from one log
/// share a format that sorts as text, which keeps this free of time zones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeWindow {
    pub from: String,
    pub to: String,
}

impl TimeWindow {
    pub fn of(entries: &[Entry]) -> Option<Self> {
        let times = || {
            entries
                .iter()
                .map(|entry| &entry.time)
                .filter(|time| !time.is_empty())
        };

        Some(Self {
            from: times().min()?.clone(),
            to: times().max()?.clone(),
        })
    }

    pub fn contains(&self, entry: &Entry) -> bool {
        !entry.time.is_empty() && entry.time >= self.from && entry.time <= self.to
    }
}
