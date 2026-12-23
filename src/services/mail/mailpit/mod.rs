//! Nexus's own Mailpit, for when no other mail server is running.
//!
//! It isn't bundled. The user downloads it from Settings, then chooses whether Nexus runs it or it
//! starts at login.

mod download;
mod login;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use laravel::model::update;
use tokio::task::JoinHandle;

pub use download::{VERSION, download};

use crate::config::Nexus;
use crate::models::{MailpitMode, Setting};
use crate::services::process::Process;

/// The one this process started. Aborting the task kills Mailpit.
static RUNNING: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn directory() -> PathBuf {
    laravel::config().app.storage_path("app").join("mailpit")
}

fn downloaded() -> PathBuf {
    directory().join(format!("mailpit{}", std::env::consts::EXE_SUFFIX))
}

/// `NEXUS_MAILPIT_PATH`, or the one that was downloaded.
pub fn installed() -> Option<PathBuf> {
    let own = laravel::config()
        .section::<Nexus>()
        .mailpit_path
        .clone()
        .map(PathBuf::from);

    [own, Some(downloaded())]
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
}

/// The command line that runs it on the configured ports.
fn command(binary: &Path) -> Vec<String> {
    let config = laravel::config().section::<Nexus>().clone();

    vec![
        binary.to_string_lossy().into_owned(),
        "--smtp".into(),
        format!("{}:{}", config.mailpit_host, config.mailpit_smtp_port),
        "--listen".into(),
        format!("{}:{}", config.mailpit_host, config.mailpit_http_port),
    ]
}

/// Starts it when the settings say so, and waits for it to answer. Only called when no other mail
/// server is running, so the user's own always comes first.
pub(super) async fn start_if_wanted(setting: &Setting) -> bool {
    if setting.mailpit_mode != MailpitMode::Nexus {
        return false;
    }
    let Some(binary) = installed() else {
        return false;
    };
    {
        let mut running = RUNNING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if running.as_ref().is_none_or(JoinHandle::is_finished) {
            *running = Some(laravel::task::spawn(run(binary)));
        }
    }

    let config = laravel::config().section::<Nexus>().clone();
    let address = format!("{}:{}", config.mailpit_host, config.mailpit_http_port);
    for _ in 0..30 {
        if tokio::net::TcpStream::connect(&address).await.is_ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    false
}

async fn run(binary: PathBuf) {
    let args = command(&binary).split_off(1);
    match Process::new(&binary, directory()).args(args).run().await {
        Ok(done) => tracing::warn!(output = done.stderr.trim(), "Mailpit exited"),
        Err(error) => tracing::error!(%error, "Mailpit didn't run"),
    }
}

/// Stops the one Nexus started, if it did, and waits until it's gone.
pub async fn stop() {
    let running = RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(running) = running {
        running.abort();
        let _ = running.await;
    }
}

/// Saves the mode and makes it so.
pub async fn set_mode(mode: MailpitMode) -> laravel::Result<()> {
    let mut setting = Setting::current().await?;
    if mode != setting.mailpit_mode {
        let was = setting.mailpit_mode;
        match mode {
            MailpitMode::Login => {
                let binary =
                    installed().ok_or_else(|| std::io::Error::other("Download Mailpit first."))?;
                // Both would want the same ports...
                stop().await;
                login::enable(&command(&binary)).await?;
            }
            MailpitMode::Off | MailpitMode::Nexus => {
                if was == MailpitMode::Login {
                    login::disable().await?;
                }
                stop().await;
            }
        }
        update!(setting { mailpit_mode: mode }).await?;
    }

    Ok(())
}

/// Deletes the downloaded Mailpit.
pub async fn remove() -> laravel::Result<()> {
    set_mode(MailpitMode::Off).await?;
    // Windows can't delete a program that's still shutting down...
    let mut attempts = 0;
    loop {
        match std::fs::remove_dir_all(directory()) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if attempts < 20 => attempts += 1,
            Err(error) => return Err(error.into()),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
