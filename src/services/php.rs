//! Which PHP runs a project's tinker.

use std::path::{Path, PathBuf};
use std::{env, fmt};

use super::tools;
use crate::paths;

#[derive(Debug)]
pub struct NoPhp;

impl fmt::Display for NoPhp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Couldn't find PHP. Set its path in Settings, or with NEXUS_PHP_PATH.")
    }
}

impl std::error::Error for NoPhp {}

/// The project's own PHP (Herd or vendored) first, then Herd's, then the configured one, then
/// whatever is on the `PATH`.
pub fn resolve(project: &Path, configured: &[Option<&str>]) -> Result<PathBuf, NoPhp> {
    candidates(project, configured, paths::home().as_deref())
        .into_iter()
        .find(|candidate| candidate.is_file())
        .or_else(|| tools::find("php"))
        .ok_or(NoPhp)
}

fn candidates(project: &Path, configured: &[Option<&str>], home: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for local in [".herd/bin/php", ".config/herd/bin/php", "vendor/bin/php"] {
        candidates.extend(tools::executables(&project.join(local)));
    }
    if let Some(home) = home {
        candidates.extend(tools::executables(&home.join(".config/herd/bin/php")));
    }
    if cfg!(target_os = "macos") {
        candidates.push("/Applications/Herd.app/Contents/Resources/bin/php".into());
    } else if cfg!(windows) {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join(r"Herd\bin\php.exe"));
        }
        candidates.push(r"C:\Program Files\Herd\bin\php.exe".into());
    }
    candidates.extend(
        configured
            .iter()
            .flatten()
            .map(|path| path.trim())
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    );

    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn a_projects_own_php_beats_the_configured_one() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "php.exe" } else { "php" };
        let configured = dir.path().join("elsewhere").join(name);
        touch(&configured);
        let setting = configured.to_string_lossy().into_owned();
        let project = dir.path().join("app");

        // On a machine with Herd installed, Herd comes before the setting...
        assert!(candidates(&project, &[Some(&setting)], None).contains(&configured));

        let own = project.join("vendor").join("bin").join(name);
        touch(&own);
        assert_eq!(resolve(&project, &[Some(&setting)]).unwrap(), own);
    }

    #[test]
    fn blank_settings_are_ignored() {
        let found = candidates(Path::new("app"), &[Some("  "), None], None);

        assert!(found.iter().all(|path| !path.as_os_str().is_empty()));
    }
}
