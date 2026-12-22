use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};

use super::file::{files, from_first_header, read_range};

const POLL: Duration = Duration::from_millis(250);
/// Looking for a newer file reads a directory, so it happens on every eighth poll.
const LOOK_EVERY: u32 = 8;
const BACKFILL: u64 = 256 * 1024;
const CHUNK: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// A log was found, or a newer one took over. Its recent text follows.
    Opened {
        path: PathBuf,
        recent: String,
    },
    /// The log was emptied or replaced.
    Reset,
    /// Whole lines that were appended.
    Text(String),
    Missing,
}

/// Follows the project's newest log until `send` returns `false`.
///
/// It polls: the file is written by another program, often on a mounted or synced folder where
/// change notifications don't arrive, and a 250 ms `stat` costs nothing.
pub async fn follow(project: PathBuf, mut send: impl FnMut(Update) -> bool) {
    let mut current: Option<Open> = None;
    let mut reported_missing = false;

    for tick in 0_u32.. {
        if current.is_none() || tick % LOOK_EVERY == 0 {
            let newest = newest(&project).await;
            if newest != current.as_ref().map(|open| open.path.clone()) {
                match newest {
                    Some(path) => {
                        if let Some((open, recent)) = Open::at_end(&path).await {
                            reported_missing = false;
                            current = Some(open);
                            if !send(Update::Opened { path, recent }) {
                                return;
                            }
                        }
                    }
                    None => current = None,
                }
            }
        }
        if let Some(open) = &mut current {
            match open.read().await {
                Ok(updates) => {
                    for update in updates {
                        if !send(update) {
                            return;
                        }
                    }
                }
                // Deleted, or briefly locked while it's rotated on Windows...
                Err(_) => current = None,
            }
        }
        if current.is_none() && !reported_missing {
            reported_missing = true;
            if !send(Update::Missing) {
                return;
            }
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn newest(project: &Path) -> Option<PathBuf> {
    let project = project.to_path_buf();

    tokio::task::spawn_blocking(move || files(&project).into_iter().next().map(|file| file.path))
        .await
        .ok()?
}

struct Open {
    path: PathBuf,
    offset: u64,
    /// The start of a line whose end hasn't been written.
    partial: Vec<u8>,
}

impl Open {
    async fn at_end(path: &Path) -> Option<(Self, String)> {
        let path = path.to_path_buf();

        tokio::task::spawn_blocking(move || {
            let length = std::fs::metadata(&path).ok()?.len();
            let text = read_range(&path, length.saturating_sub(BACKFILL), length).ok()?;
            // A partial last line is left for the next read, so the text ends where one starts...
            let whole = text.rfind('\n').map_or(0, |end| end + 1);
            let offset = length - (text.len() - whole) as u64;
            let recent = from_first_header(&text[..whole], length > BACKFILL).to_owned();

            Some((
                Self {
                    path,
                    offset,
                    partial: Vec::new(),
                },
                recent,
            ))
        })
        .await
        .ok()?
    }

    async fn read(&mut self) -> std::io::Result<Vec<Update>> {
        let mut updates = Vec::new();
        let length = tokio::fs::metadata(&self.path).await?.len();
        if length < self.offset {
            self.offset = 0;
            self.partial.clear();
            updates.push(Update::Reset);
        }
        if length > self.offset {
            let mut file = File::open(&self.path).await?;
            file.seek(SeekFrom::Start(self.offset)).await?;
            let mut chunk =
                vec![0; CHUNK.min(usize::try_from(length - self.offset).unwrap_or(CHUNK))];
            let count = file.read(&mut chunk).await?;
            self.offset += count as u64;
            self.partial.extend_from_slice(&chunk[..count]);
            if let Some(end) = self.partial.iter().rposition(|byte| *byte == b'\n') {
                let rest = self.partial.split_off(end + 1);
                let lines = std::mem::replace(&mut self.partial, rest);
                updates.push(Update::Text(String::from_utf8_lossy(&lines).into_owned()));
            }
        }

        Ok(updates)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;

    fn start(project: &Path) -> UnboundedReceiver<Update> {
        let (sender, receiver) = unbounded_channel();
        tokio::spawn(follow(project.to_path_buf(), move |update| {
            sender.send(update).is_ok()
        }));
        receiver
    }

    async fn next(updates: &mut UnboundedReceiver<Update>) -> Update {
        tokio::time::timeout(Duration::from_secs(10), updates.recv())
            .await
            .expect("an update")
            .unwrap()
    }

    fn append(path: &Path, text: &[u8]) {
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap()
            .write_all(text)
            .unwrap();
    }

    #[tokio::test]
    async fn it_follows_a_log_from_missing_through_clearing_and_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("storage").join("logs");
        let mut updates = start(dir.path());
        assert_eq!(next(&mut updates).await, Update::Missing);

        fs::create_dir_all(&logs).unwrap();
        let first = logs.join("laravel-2026-01-01.log");
        append(&first, b"one\ntw");
        assert_eq!(
            next(&mut updates).await,
            Update::Opened {
                path: first.clone(),
                recent: "one\n".into()
            }
        );

        // A character split between two writes arrives whole...
        append(&first, b"o \xc3");
        tokio::time::sleep(POLL * 2).await;
        append(&first, b"\xa9\n");
        assert_eq!(next(&mut updates).await, Update::Text("two é\n".into()));

        super::super::clear(&first).unwrap();
        assert_eq!(next(&mut updates).await, Update::Reset);

        tokio::time::sleep(Duration::from_millis(20)).await;
        let second = logs.join("laravel-2026-01-02.log");
        append(&second, b"tomorrow\n");
        assert_eq!(
            next(&mut updates).await,
            Update::Opened {
                path: second,
                recent: "tomorrow\n".into()
            }
        );
    }
}
