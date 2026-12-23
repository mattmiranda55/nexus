use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::entry::{Entry, Level};
use super::parse::parse;
use crate::services::env_file::EnvFile;

/// How much of the end of a log a search reads.
const SEARCHED: u64 = 8 * 1024 * 1024;
/// The most log a single tinker run shows.
const DELTA: u64 = 200_000;

#[derive(Clone, Debug)]
pub struct LogFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
}

/// The project's Laravel logs, newest first: `laravel.log` and the daily files of all three
/// languages, whose names differ in one character (`laravel-2026-01-31.log`, or
/// `laravel.2026-01-31.log` from Rust).
pub fn files(project: &Path) -> Vec<LogFile> {
    let mut files: Vec<LogFile> = ["storage/logs", "app/storage/logs"]
        .into_iter()
        .filter_map(|directory| std::fs::read_dir(project.join(directory)).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.starts_with("laravel") && name.ends_with(".log")
        })
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some(LogFile {
                path: entry.path(),
                size: metadata.len(),
                modified: metadata.modified().ok()?,
            })
        })
        .collect();
    files.sort_by(|a, b| (b.modified, &b.path).cmp(&(a.modified, &a.path)));

    files
}

/// Up to `limit` of the newest entries at `level` or worse that contain `search`, oldest first.
pub fn read_recent(
    file: &Path,
    level: Option<Level>,
    search: &str,
    limit: usize,
) -> io::Result<Vec<Entry>> {
    let length = std::fs::metadata(file)?.len();
    let text = read_range(file, length.saturating_sub(SEARCHED), length)?;
    let mut entries = parse(from_first_header(&text, length > SEARCHED));
    entries.retain(|entry| level.is_none_or(|least| entry.level >= least) && entry.matches(search));
    entries.drain(..entries.len().saturating_sub(limit));

    Ok(entries)
}

/// `text` without the part of an entry it starts in the middle of.
pub(super) fn from_first_header(text: &str, cut: bool) -> &str {
    if !cut {
        return text;
    }
    let mut rest = text.split_once('\n').map_or("", |(_, rest)| rest);
    while !rest.is_empty() {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        if parse(line)
            .first()
            .is_some_and(|entry| !entry.time.is_empty())
        {
            return rest;
        }
        rest = after;
    }

    text
}

pub(super) fn read_range(path: &Path, from: u64, to: u64) -> io::Result<String> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(to.saturating_sub(from)).read_to_end(&mut bytes)?;

    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Where the project's log ended at some moment, to read what was written since.
#[derive(Debug)]
pub struct Mark(Option<(PathBuf, u64)>);

impl Mark {
    pub fn now(project: &Path) -> Self {
        Self(
            files(project)
                .into_iter()
                .next()
                .map(|file| (file.path, file.size)),
        )
    }

    pub fn entries_since(&self, project: &Path) -> Vec<Entry> {
        let Some(newest) = files(project).into_iter().next() else {
            return Vec::new();
        };
        let from = match &self.0 {
            Some((path, size)) if *path == newest.path => *size,
            // The first line of a new day, or of a project that hadn't logged before...
            _ => 0,
        };
        // A log that shrank was cleared or replaced, and what it holds now can't be told apart...
        if newest.size <= from {
            return Vec::new();
        }

        read_range(&newest.path, from, newest.size.min(from + DELTA))
            .map_or_else(|_| Vec::new(), |text| parse(&text))
    }
}

/// Empties a log without replacing it, so the app that writes to it carries on.
pub fn clear(file: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(file)?
        .set_len(0)
}

/// Rust and Go projects log to the terminal alone by default. This adds the daily file to the
/// channels in the project's `.env`, and returns whether that changed anything.
pub fn enable_daily_file(project: &Path) -> io::Result<bool> {
    let Some(mut env) = EnvFile::open(project)? else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The project has no .env file",
        ));
    };
    let current = env
        .get("LOG_CHANNEL")
        .filter(|value| !value.is_empty())
        .unwrap_or("stderr");
    if current.split(',').any(|channel| channel.trim() == "daily") {
        return Ok(false);
    }
    let channels = format!("{current},daily");
    env.set(&[("LOG_CHANNEL", channels)])?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("storage").join("logs");
        fs::create_dir_all(&logs).unwrap();
        (dir, logs)
    }

    fn write(path: &Path, text: &str, age: u64) {
        fs::write(path, text).unwrap();
        let time = SystemTime::now() - Duration::from_secs(age);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    #[test]
    fn the_newest_laravel_log_comes_first() {
        let (dir, logs) = project();
        write(&logs.join("laravel.log"), "x", 50);
        write(&logs.join("laravel-2026-01-02.log"), "x", 10);
        write(&logs.join("laravel.2026-01-01.log"), "x", 90);
        write(&logs.join("worker.log"), "x", 0);

        let names: Vec<_> = files(dir.path())
            .iter()
            .map(|file| {
                file.path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();

        assert_eq!(
            names,
            [
                "laravel-2026-01-02.log",
                "laravel.log",
                "laravel.2026-01-01.log"
            ]
        );
    }

    #[test]
    fn recent_entries_are_filtered_then_limited() {
        let (_dir, logs) = project();
        let log = logs.join("laravel.log");
        let lines = [
            ("ERROR", "a order"),
            ("INFO", "b order"),
            ("ERROR", "c order"),
            ("ERROR", "d"),
            ("CRITICAL", "e Order"),
        ];
        let text: String = lines
            .iter()
            .map(|(level, message)| format!("[2026-01-01 00:00:00] local.{level}: {message}\n"))
            .collect();
        fs::write(&log, text).unwrap();

        let found = read_recent(&log, Some(Level::Error), "order", 2).unwrap();

        assert_eq!(
            found
                .iter()
                .map(|entry| entry.message.as_str())
                .collect::<Vec<_>>(),
            ["c order", "e Order"]
        );
    }

    #[test]
    fn text_cut_mid_entry_starts_at_the_next_one() {
        let text = "ace\n#1 /a.php(1)\n[2026-01-01 00:00:00] local.INFO: ok\nmore\n";

        assert_eq!(
            from_first_header(text, true),
            "[2026-01-01 00:00:00] local.INFO: ok\nmore\n"
        );
        assert_eq!(from_first_header(text, false), text);
        assert_eq!(from_first_header("plain\ntext\n", true), "plain\ntext\n");
    }

    #[test]
    fn a_mark_sees_only_what_was_logged_after_it() {
        let (dir, logs) = project();
        let log = logs.join("laravel.log");
        write(&log, "[2026-01-01 00:00:00] local.INFO: before\n", 10);
        let mark = Mark::now(dir.path());
        assert!(mark.entries_since(dir.path()).is_empty());

        write(
            &log,
            "[2026-01-01 00:00:00] local.INFO: before\n[2026-01-01 00:00:01] local.INFO: after\n",
            5,
        );
        assert_eq!(mark.entries_since(dir.path())[0].message, "after");

        write(&log, "", 0);
        assert!(
            mark.entries_since(dir.path()).is_empty(),
            "a cleared log has nothing new"
        );

        write(
            &logs.join("laravel-2026-01-02.log"),
            "[2026-01-02 00:00:00] local.INFO: tomorrow\n",
            0,
        );
        fs::remove_file(&log).unwrap();
        assert_eq!(mark.entries_since(dir.path())[0].message, "tomorrow");
    }

    #[test]
    fn the_daily_file_joins_the_channels_already_set() {
        let (dir, _logs) = project();
        assert!(enable_daily_file(dir.path()).is_err());

        let env = dir.path().join(".env");
        fs::write(&env, "LOG_CHANNEL=stdout\n").unwrap();
        assert!(enable_daily_file(dir.path()).unwrap());
        assert!(!enable_daily_file(dir.path()).unwrap());

        assert_eq!(
            fs::read_to_string(&env).unwrap(),
            "LOG_CHANNEL=stdout,daily\n"
        );
    }
}
