//! Turns log text into entries.
//!
//! It recognises each line by its shape rather than by the project's language: Laravel for PHP
//! writes Monolog's lines, Laravel for Rust `tracing`'s, Laravel for Go `slog`'s, and any of them
//! can be set to JSON.

use std::collections::VecDeque;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::entry::{Entry, Frame, Level};

macro_rules! regex {
    ($pattern:literal) => {
        LazyLock::new(|| Regex::new($pattern).expect("the pattern is valid"))
    };
}

static MONOLOG: LazyLock<Regex> = regex!(r"^\[(\d[^\]]*)\]\s+(?:([\w-]+)\.)?([A-Za-z]+):\s*(.*)$");
static TRACING: LazyLock<Regex> =
    regex!(r"^(\d{4}-\d\d-\d\dT\S+)\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+(.*)$");
static SLOG: LazyLock<Regex> = regex!(r"^time=(\S+) level=([A-Z]+)(?:[+-]\d+)? msg=(.*)$");
// Known limit: a path with a space in it isn't recognised...
static FRAME: LazyLock<Regex> =
    regex!(r#"((?:[A-Za-z]:[\\/]|/)?[^\s:()"'=,\[\]]*[\w-]\.(?:php|rs|go))(?::|\()(\d+)"#);

/// The source location a line names, in any of the shapes the three languages use:
/// `/app/Foo.php(12)`, `/app/Foo.php:12`, `src/routes.rs:4:9` and `/app/foo.go:12 +0x1d`.
pub fn frame(text: &str) -> Option<Frame> {
    let found = FRAME.captures(text)?;

    Some(Frame {
        file: found[1].to_owned(),
        line: found[2].parse().ok()?,
    })
}

/// Every entry in complete log text.
pub fn parse(text: &str) -> Vec<Entry> {
    let mut log = Accumulator::new(usize::MAX);
    log.push(text);
    log.finish();

    log.entries.into()
}

/// Builds entries from text as it arrives, reading each line once.
#[derive(Debug)]
pub struct Accumulator {
    entries: VecDeque<Entry>,
    /// What followed the last newline: not a whole line yet.
    pending: String,
    limit: usize,
    next_id: u64,
}

impl Accumulator {
    /// Keeps the newest `limit` entries.
    pub fn new(limit: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            pending: String::new(),
            limit,
            next_id: 0,
        }
    }

    pub fn entries(&self) -> &VecDeque<Entry> {
        &self.entries
    }

    /// Returns the id that the first entry opened by `text` has, or would have.
    pub fn push(&mut self, text: &str) -> u64 {
        let first = self.next_id;
        self.pending.push_str(text);
        let pending = std::mem::take(&mut self.pending);
        let (lines, rest) = pending
            .rsplit_once('\n')
            .map_or(("", pending.as_str()), |(lines, rest)| (lines, rest));
        for line in lines.lines() {
            self.line(line);
        }
        rest.clone_into(&mut self.pending);
        self.trim();

        first
    }

    /// Reads a last line that never got its newline.
    pub fn finish(&mut self) {
        let line = std::mem::take(&mut self.pending);
        self.line(line.trim_end_matches('\r'));
        self.trim();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
    }

    fn trim(&mut self) {
        let excess = self.entries.len().saturating_sub(self.limit);
        self.entries.drain(..excess);
    }

    fn line(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        if let Some(entry) = header(line.trim()) {
            self.open(entry);
        } else if let Some(entry) = self.entries.back_mut() {
            entry.details.push(line.to_owned());
            entry.frames.extend(frame(line));
        } else {
            self.open(Entry {
                message: line.to_owned(),
                ..blank(Level::Info)
            });
        }
    }

    fn open(&mut self, mut entry: Entry) {
        entry.id = self.next_id;
        self.next_id += 1;
        let mut frames: Vec<Frame> = Vec::new();
        for text in std::iter::once(&entry.message).chain(&entry.details) {
            for found in text.lines().filter_map(frame) {
                if !frames.contains(&found) {
                    frames.push(found);
                }
            }
        }
        entry.frames = frames;
        self.entries.push_back(entry);
    }
}

fn blank(level: Level) -> Entry {
    Entry {
        id: 0,
        time: String::new(),
        level,
        source: String::new(),
        message: String::new(),
        details: Vec::new(),
        frames: Vec::new(),
    }
}

/// The entry a line starts, or `None` when it continues the one before.
fn header(line: &str) -> Option<Entry> {
    if line.starts_with('{') {
        return json(line);
    }
    if let Some(found) = MONOLOG.captures(line) {
        return Some(Entry {
            time: found[1].to_owned(),
            source: found
                .get(2)
                .map_or_else(String::new, |env| env.as_str().to_owned()),
            message: found[4].to_owned(),
            ..blank(Level::from_name(&found[3])?)
        });
    }
    if let Some(found) = TRACING.captures(line) {
        let (spans, target, message) = tracing_parts(&found[3]);
        return Some(Entry {
            time: found[1].to_owned(),
            source: target.to_owned(),
            message: message.to_owned(),
            details: if spans.is_empty() {
                Vec::new()
            } else {
                vec![spans.to_owned()]
            },
            ..blank(Level::from_name(&found[2])?)
        });
    }
    if let Some(found) = SLOG.captures(line) {
        let (message, rest) = logfmt_value(&found[3]);
        return Some(Entry {
            time: found[1].to_owned(),
            message,
            details: logfmt_fields(rest),
            ..blank(Level::from_name(&found[2])?)
        });
    }

    None
}

/// Splits `request{id=1 route=/users/{user}}: app::users: Looking` into its spans, its target and
/// its message.
fn tracing_parts(text: &str) -> (&str, &str, &str) {
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut spans = 0;
    loop {
        let mut end = start;
        while let Some(&byte) = bytes.get(end) {
            match byte {
                b':' if bytes.get(end + 1) == Some(&b':') => end += 2,
                _ if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') => end += 1,
                _ => break,
            }
        }
        if end == start {
            return (text[..spans].trim_end_matches(':'), "", &text[start..]);
        }
        match bytes.get(end) {
            Some(b'{') => {
                let Some(close) = closing_brace(&bytes[end..]) else {
                    return ("", "", text);
                };
                end += close + 1;
                if bytes.get(end) != Some(&b':') {
                    return ("", "", text);
                }
            }
            Some(b':') if bytes.get(end + 1) == Some(&b' ') => {
                return (
                    text[..spans].trim_end_matches([':', ' ']),
                    &text[start..end],
                    &text[end + 2..],
                );
            }
            Some(b':') => {}
            _ => {
                return (
                    text[..spans].trim_end_matches([':', ' ']),
                    "",
                    &text[start..],
                );
            }
        }
        end += 1;
        spans = end;
        start = if bytes.get(end) == Some(&b' ') {
            end + 1
        } else {
            end
        };
    }
}

/// The offset of the brace that closes the one `bytes` starts with, ignoring any in quotes.
fn closing_brace(bytes: &[u8]) -> Option<usize> {
    let (mut depth, mut quoted, mut escaped) = (0_usize, false, false);
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'{' if !quoted => depth += 1,
            b'}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }

    None
}

/// The value at the start of `text`, unquoted, and what follows it.
fn logfmt_value(text: &str) -> (String, &str) {
    if text.starts_with('"') {
        let mut values = serde_json::Deserializer::from_str(text).into_iter::<String>();
        if let Some(Ok(value)) = values.next() {
            return (value, &text[values.byte_offset()..]);
        }
    }
    let end = text.find(' ').unwrap_or(text.len());

    (text[..end].to_owned(), &text[end..])
}

/// The `key=value` pairs in `text`, with a value of several lines, such as a stack, on its own.
fn logfmt_fields(mut text: &str) -> Vec<String> {
    let mut fields = Vec::new();
    while let Some((key, rest)) = text.trim_start().split_once('=') {
        let (value, rest) = logfmt_value(rest);
        push_field(&mut fields, key, &value);
        text = rest;
    }

    fields
}

fn push_field(fields: &mut Vec<String>, key: &str, value: &str) {
    if value.trim_end().contains('\n') {
        fields.push(format!("{key}:"));
        fields.extend(value.trim_end().lines().map(str::to_owned));
    } else {
        fields.push(format!("{key}={}", value.trim_end()));
    }
}

fn json(line: &str) -> Option<Entry> {
    let mut fields: Map<String, Value> = serde_json::from_str(line).ok()?;
    let mut take = |keys: &[&str]| {
        keys.iter().find_map(|key| match fields.shift_remove(*key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        })
    };
    // Monolog's JSON has the level's number under `level` and its name under `level_name`...
    let level = take(&["level_name", "level"]).and_then(|name| Level::from_name(&name))?;
    let message = take(&["message", "msg"])?;
    let time = take(&["time", "datetime"]).unwrap_or_default();
    let source = take(&["target", "channel"]).unwrap_or_default();
    fields.shift_remove("level");

    let mut details = Vec::new();
    for (key, value) in &fields {
        json_field(&mut details, key, value);
    }

    Some(Entry {
        time,
        source,
        message,
        details,
        ..blank(level)
    })
}

fn json_field(details: &mut Vec<String>, key: &str, value: &Value) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                json_field(details, &format!("{key}.{name}"), value);
            }
        }
        Value::Array(items) if items.is_empty() => {}
        Value::String(text) => push_field(details, key, text),
        value => details.push(format!("{key}={value}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Entry {
        let mut entries = parse(text);
        assert_eq!(entries.len(), 1, "{entries:#?}");
        entries.remove(0)
    }

    fn at(file: &str, line: u32) -> Frame {
        Frame {
            file: file.into(),
            line,
        }
    }

    #[test]
    fn it_reads_monologs_lines_with_their_stack() {
        let entries = parse(
            "[2026-07-19 12:00:00] local.ERROR: Boom\nStack trace:\n#0 /app/foo.php(12): bar()\n\
             #1 C:\\app\\baz.php(34): qux()\n[previous exception] [object] (X(code: 0): no at /a/b.php:7)\n\
             [2026-07-19 12:00:01] local.INFO: Recovered\n",
        );

        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[0].level, entries[0].source.as_str()),
            (Level::Error, "local")
        );
        assert_eq!(entries[0].message, "Boom");
        assert_eq!(entries[0].details.len(), 4);
        assert_eq!(
            entries[0].frames,
            [
                at("/app/foo.php", 12),
                at(r"C:\app\baz.php", 34),
                at("/a/b.php", 7)
            ]
        );
        assert_eq!(
            (entries[1].level, entries[1].message.as_str()),
            (Level::Info, "Recovered")
        );
    }

    #[test]
    fn it_reads_tracings_lines() {
        let entry = one(
            "2026-11-25T15:02:58.476885Z ERROR request{id=4b method=GET path=/u/1 route=\"/u/{user}\"}: laravel::errors: \
             No such file type=\"core::io::error::Error\" location=src/http/reports.rs:42:31\n",
        );

        assert_eq!(
            (entry.level, entry.source.as_str()),
            (Level::Error, "laravel::errors")
        );
        assert_eq!(entry.time, "2026-11-25T15:02:58.476885Z");
        assert!(entry.message.starts_with("No such file type="));
        assert_eq!(
            entry.details,
            ["request{id=4b method=GET path=/u/1 route=\"/u/{user}\"}"]
        );
        assert_eq!(entry.frames, [at("src/http/reports.rs", 42)]);
    }

    #[test]
    fn tracing_targets_are_found_without_spans_and_behind_several() {
        assert_eq!(
            tracing_parts("app::users: Looking up: x"),
            ("", "app::users", "Looking up: x")
        );
        assert_eq!(
            tracing_parts("job{id=1}:step{n=2}: app: go"),
            ("job{id=1}:step{n=2}", "app", "go")
        );
        assert_eq!(
            tracing_parts("request{route=/u/{user}}: app: go"),
            ("request{route=/u/{user}}", "app", "go")
        );
        assert_eq!(tracing_parts("no target here"), ("", "", "no target here"));
    }

    #[test]
    fn it_reads_slogs_lines() {
        let entry = one(
            "time=2026-11-10T03:54:02.031Z level=ERROR msg=\"panic: index out of range\" method=GET \
             location=/srv/app/reports.go:27 stack=\"goroutine 34 [running]:\\nmain.x()\\n\\t/srv/app/main.go:9 +0x1d\\n\" id=0b\n",
        );

        assert_eq!(
            (entry.level, entry.message.as_str()),
            (Level::Error, "panic: index out of range")
        );
        assert_eq!(
            entry.details[..3],
            ["method=GET", "location=/srv/app/reports.go:27", "stack:"]
        );
        assert_eq!(entry.details.last().unwrap(), "id=0b");
        assert_eq!(
            entry.frames,
            [at("/srv/app/reports.go", 27), at("/srv/app/main.go", 9)]
        );
    }

    #[test]
    fn it_reads_json_lines_from_each_language() {
        let rust = one(
            r#"{"time":"2026-11-26T01:34:45Z","level":"warning","message":"slow","target":"app","request":{"path":"/x"},"fields":{"n":7}}"#,
        );
        assert_eq!((rust.level, rust.source.as_str()), (Level::Warning, "app"));
        assert_eq!(rust.details, ["request.path=/x", "fields.n=7"]);

        let php = one(
            r#"{"message":"hi","context":[],"level":200,"level_name":"INFO","channel":"local","datetime":"2026-01-01T00:00:00Z","extra":[]}"#,
        );
        assert_eq!(
            (php.level, php.source.as_str(), php.time.as_str()),
            (Level::Info, "local", "2026-01-01T00:00:00Z")
        );
        assert!(php.details.is_empty());
    }

    #[test]
    fn a_line_split_between_chunks_waits_for_its_end() {
        let mut log = Accumulator::new(10);

        log.push("[2026-07-19 12:00:00] local.ERR");
        assert!(log.entries().is_empty());
        log.push("OR: Boom\r");
        log.push("\n[2026-07-19 12:00:01] local.INFO: Two\r\n");

        let messages: Vec<_> = log
            .entries()
            .iter()
            .map(|entry| entry.message.as_str())
            .collect();
        assert_eq!(messages, ["Boom", "Two"]);
    }

    #[test]
    fn old_entries_are_dropped_and_ids_stay_with_their_entry() {
        let mut log = Accumulator::new(2);
        for n in 0..4 {
            assert_eq!(
                log.push(&format!("[2026-07-19 12:00:0{n}] local.INFO: {n}\n")),
                n
            );
        }

        assert_eq!(
            log.entries()
                .iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(
            log.push("#0 /app/foo.php(12): bar()\n"),
            4,
            "a continuation opens nothing"
        );
        assert_eq!(log.entries()[1].frames.len(), 1);
    }

    #[test]
    fn frames_need_a_source_file() {
        assert_eq!(frame("no path here"), None);
        assert_eq!(frame("at 12:30 example.com:80"), None);
        assert_eq!(frame("in D:/app/Foo.php:7"), Some(at("D:/app/Foo.php", 7)));
        assert_eq!(frame("location=src/a.rs:1:2"), Some(at("src/a.rs", 1)));
    }
}
