//! Runs a program to completion, killing everything it started when it runs too long or the caller
//! stops waiting.
//!
//! Laravel's own process runner opens a console window for every child on Windows and leaves
//! grandchildren (what `go run` built, say) alive there, so Nexus has its own.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use std::{fmt, io};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;

/// Everything a child prints is kept in memory, so there is a ceiling.
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

type OnLine<'a> = Box<dyn Fn(&str) + Send + Sync + 'a>;

pub struct Process<'a> {
    program: PathBuf,
    args: Vec<OsString>,
    dir: PathBuf,
    env: Vec<(String, Option<OsString>)>,
    input: Vec<u8>,
    timeout: Option<Duration>,
    on_stderr: Option<OnLine<'a>>,
}

#[derive(Debug, Default)]
pub struct Finished {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug)]
pub enum Failure {
    Start(PathBuf, io::Error),
    Io(io::Error),
    TimedOut(Duration),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(program, error) => {
                write!(f, "Could not start {}: {error}", program.display())
            }
            Self::Io(error) => write!(f, "Lost the process: {error}"),
            Self::TimedOut(limit) => write!(f, "Execution timed out ({}s limit)", limit.as_secs()),
        }
    }
}

impl std::error::Error for Failure {}

impl<'a> Process<'a> {
    pub fn new(program: impl Into<PathBuf>, dir: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            dir: dir.into(),
            env: Vec::new(),
            input: Vec::new(),
            timeout: None,
            on_stderr: None,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<A: Into<OsString>>(mut self, args: impl IntoIterator<Item = A>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), Some(value.into())));
        self
    }

    pub fn without_env(mut self, keys: impl IntoIterator<Item = String>) -> Self {
        self.env.extend(keys.into_iter().map(|key| (key, None)));
        self
    }

    pub fn input(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.input = input.into();
        self
    }

    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }

    /// Calls `line` with each line the program writes to its error output, as it does.
    pub fn on_stderr(mut self, line: impl Fn(&str) + Send + Sync + 'a) -> Self {
        self.on_stderr = Some(Box::new(line));
        self
    }

    pub async fn run(self) -> Result<Finished, Failure> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &self.env {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        detach(&mut command);

        let mut child = Tree(
            command
                .spawn()
                .map_err(|error| Failure::Start(self.program.clone(), error))?,
        );
        let (stdin, stdout, stderr) = (
            child.0.stdin.take(),
            child.0.stdout.take(),
            child.0.stderr.take(),
        );
        let (input, on_stderr) = (self.input, self.on_stderr);

        let work = async {
            // Written while the output is read: a child that fills its output pipe stops reading...
            let write = async {
                if let Some(mut stdin) = stdin {
                    // A child that exits without reading its input closes the pipe...
                    let _ = stdin.write_all(&input).await;
                    let _ = stdin.shutdown().await;
                }
            };
            let ((), stdout, stderr) = tokio::join!(
                write,
                read(stdout, None),
                read(stderr, on_stderr.as_deref())
            );
            let status = child.0.wait().await.map_err(Failure::Io)?;

            Ok(Finished {
                ok: status.success(),
                stdout: stdout.map_err(Failure::Io)?,
                stderr: stderr.map_err(Failure::Io)?,
            })
        };

        match self.timeout {
            Some(limit) => tokio::time::timeout(limit, work)
                .await
                .unwrap_or(Err(Failure::TimedOut(limit))),
            None => work.await,
        }
    }
}

async fn read(
    pipe: Option<impl tokio::io::AsyncRead + Unpin>,
    on_line: Option<&(dyn Fn(&str) + Send + Sync + '_)>,
) -> io::Result<String> {
    let mut bytes = Vec::new();
    let mut reported = 0;
    if let Some(mut pipe) = pipe {
        let mut buffer = vec![0; 16 * 1024];
        loop {
            let count = pipe.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            let room = MAX_OUTPUT - bytes.len();
            bytes.extend_from_slice(&buffer[..count.min(room)]);
            if let Some(on_line) = on_line
                && let Some(end) = bytes[reported..].iter().rposition(|byte| *byte == b'\n')
            {
                String::from_utf8_lossy(&bytes[reported..=reported + end])
                    .lines()
                    .for_each(on_line);
                reported += end + 1;
            }
        }
    }

    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Its own process group, so a kill reaches the whole tree, and no console window on Windows.
fn detach(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A child that takes its descendants with it when it's dropped before exiting.
struct Tree(Child);

impl Drop for Tree {
    fn drop(&mut self) {
        // `id` is `None` once the child has been waited for...
        let Some(id) = self.0.id() else { return };

        #[cfg(unix)]
        if let Some(group) = i32::try_from(id)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &id.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.0.start_kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn it_feeds_input_and_captures_both_streams() {
        let done = Process::new("sh", "/")
            .args(["-c", "cat; echo oops >&2; exit 3"])
            .input("hello")
            .run()
            .await
            .unwrap();

        assert!(!done.ok);
        assert_eq!(
            (done.stdout.as_str(), done.stderr.as_str()),
            ("hello", "oops\n")
        );
    }

    #[tokio::test]
    async fn a_timeout_kills_grandchildren_too() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("alive");
        let script = format!("(sleep 1; touch '{}') & wait", marker.display());

        let error = Process::new("sh", "/")
            .args(["-c", &script])
            .timeout(Duration::from_millis(200))
            .run()
            .await
            .unwrap_err();
        tokio::time::sleep(Duration::from_millis(1200)).await;

        assert!(matches!(error, Failure::TimedOut(_)));
        assert!(!marker.exists(), "the grandchild outlived the timeout");
    }

    #[tokio::test]
    async fn environment_variables_can_be_removed() {
        let done = Process::new("sh", "/")
            .args(["-c", "echo ${HOME-unset}-$ADDED"])
            .without_env(["HOME".to_owned()])
            .env("ADDED", "yes")
            .run()
            .await
            .unwrap();

        assert_eq!(done.stdout, "unset-yes\n");
    }

    #[tokio::test]
    async fn a_missing_program_says_which_one() {
        let error = Process::new("/nope/php", "/").run().await.unwrap_err();

        assert!(error.to_string().starts_with("Could not start /nope/php"));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    fn batch(dir: &tempfile::TempDir, name: &str, lines: &[&str]) {
        std::fs::write(dir.path().join(name), lines.join("\r\n")).unwrap();
    }

    fn cmd(dir: &tempfile::TempDir, script: &str) -> Process<'static> {
        Process::new("cmd.exe", dir.path()).args(["/D", "/C", script])
    }

    #[tokio::test]
    async fn it_feeds_input_and_captures_both_streams() {
        let dir = tempfile::tempdir().unwrap();
        batch(
            &dir,
            "echo.bat",
            &["@echo off", "findstr .", "echo oops>&2", "exit 3"],
        );

        let done = cmd(&dir, "echo.bat")
            .input("hello\r\n")
            .run()
            .await
            .unwrap();

        assert!(!done.ok);
        assert_eq!((done.stdout.trim(), done.stderr.trim()), ("hello", "oops"));
    }

    #[tokio::test]
    async fn a_timeout_kills_grandchildren_too() {
        let dir = tempfile::tempdir().unwrap();
        // `ping` waits a second between tries, and `timeout` refuses to run without a console...
        batch(
            &dir,
            "inner.bat",
            &[
                "@echo off",
                "echo started> started.txt",
                "ping -n 6 127.0.0.1 >nul",
                "echo alive> alive.txt",
            ],
        );
        batch(&dir, "outer.bat", &["@echo off", "cmd.exe /D /C inner.bat"]);

        let error = cmd(&dir, "outer.bat")
            .timeout(Duration::from_secs(2))
            .run()
            .await
            .unwrap_err();
        tokio::time::sleep(Duration::from_secs(6)).await;

        assert!(matches!(error, Failure::TimedOut(_)));
        assert!(dir.path().join("started.txt").exists(), "it never started");
        assert!(
            !dir.path().join("alive.txt").exists(),
            "the grandchild outlived the timeout"
        );
    }

    #[tokio::test]
    async fn environment_variables_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let script = [
            "@echo off",
            "if defined USERNAME (echo set) else (echo unset)",
            "echo %ADDED%",
        ];
        batch(&dir, "env.bat", &script);

        let done = cmd(&dir, "env.bat")
            .without_env(["USERNAME".to_owned()])
            .env("ADDED", "yes")
            .run()
            .await
            .unwrap();

        let lines: Vec<&str> = done.stdout.lines().collect();
        assert_eq!(lines, ["unset", "yes"]);
    }
}
