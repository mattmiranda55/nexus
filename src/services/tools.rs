//! Finds the command-line tools a project needs.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::paths;

/// The first `name` on the search path.
pub fn find(name: &str) -> Option<PathBuf> {
    search_path()
        .iter()
        .flat_map(|directory| executables(&directory.join(name)))
        .find(|candidate| candidate.is_file())
}

/// `PATH` for the programs Nexus starts.
///
/// An app opened from Finder or a Linux launcher doesn't get the `PATH` a shell sets up, so the
/// places PHP, Cargo and Go install to are added after it.
pub fn path_variable() -> Option<OsString> {
    env::join_paths(search_path()).ok()
}

fn search_path() -> Vec<PathBuf> {
    let mut directories: Vec<PathBuf> = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect())
        .unwrap_or_default();

    let mut extra = Vec::new();
    if let Some(home) = paths::home() {
        extra.extend([
            home.join(".cargo/bin"),
            home.join("go/bin"),
            home.join(".local/bin"),
        ]);
    }
    if cfg!(windows) {
        if let Some(programs) = env::var_os("ProgramFiles") {
            extra.push(PathBuf::from(programs).join("Go").join("bin"));
        }
    } else {
        extra.extend(
            ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin"].map(PathBuf::from),
        );
    }
    for directory in extra {
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }

    directories
}

/// The file names `base` can have. Windows needs the extension spelled out: `php` isn't a file
/// there even when `php.exe` or a Herd `.bat` shim sits right next to it.
pub fn executables(base: &Path) -> Vec<PathBuf> {
    if !cfg!(windows) || base.extension().is_some() {
        return vec![base.to_path_buf()];
    }

    ["exe", "bat", "cmd"]
        .map(|extension| base.with_extension(extension))
        .to_vec()
}

/// What a project's process must not inherit from Nexus.
///
/// Laravel's `.env` loaders, in all three languages, never replace a variable that already exists,
/// so a leaked one would beat the project's own setting. The Cargo and rustup variables are there
/// when Nexus itself was started with `cargo run`, and would pick the wrong toolchain.
pub fn foreign_variables() -> Vec<String> {
    const LARAVEL: [&str; 11] = [
        "APP_ENV",
        "APP_DEBUG",
        "APP_KEY",
        "APP_URL",
        "APP_BASE_PATH",
        "APP_CONFIG_CACHE",
        "APP_ROUTES_CACHE",
        "APP_SERVICES_CACHE",
        "APP_PACKAGES_CACHE",
        "APP_EVENTS_CACHE",
        "LARAVEL_STORAGE_PATH",
    ];
    const PREFIXES: [&str; 5] = [
        "NEXUS_",
        "CARGO_PKG_",
        "CARGO_MANIFEST_",
        "CARGO_BIN_",
        "RUST_RECURSION_",
    ];

    LARAVEL
        .into_iter()
        .chain(["CARGO", "RUSTUP_TOOLCHAIN"])
        .map(str::to_owned)
        .chain(
            env::vars_os()
                .filter_map(|(key, _)| key.into_string().ok())
                .filter(|key| PREFIXES.iter().any(|prefix| key.starts_with(prefix))),
        )
        .collect()
}
