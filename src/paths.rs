//! Where Nexus keeps its own files.

use std::env;
use std::path::PathBuf;

/// `NEXUS_DATA_DIR`, or the platform's per-user data directory.
pub fn data_dir() -> PathBuf {
    if let Some(path) = env_path("NEXUS_DATA_DIR") {
        return path;
    }

    let home = home().unwrap_or_else(env::temp_dir);
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Nexus")
    } else if cfg!(windows) {
        env_path("LOCALAPPDATA")
            .unwrap_or_else(|| home.join("AppData").join("Local"))
            .join("Nexus")
    } else {
        env_path("XDG_DATA_HOME")
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"))
            .join("nexus")
    }
}

pub fn home() -> Option<PathBuf> {
    env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}
