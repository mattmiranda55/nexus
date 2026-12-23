//! Registering Laravel apps and telling which language they're written in.

use std::fmt;
use std::path::{Path, PathBuf};

use laravel::model::{create, update};

use crate::models::{Language, Project, Setting};

#[derive(Debug)]
pub struct NotLaravel(PathBuf);

impl fmt::Display for NotLaravel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} isn't a Laravel project. Nexus looks for an artisan file, a Cargo.toml that depends on laravel-rust, \
             or a go.mod that requires go.laravel.com.",
            self.0.display()
        )
    }
}

impl std::error::Error for NotLaravel {}

/// The language of the Laravel app in `directory`, or `None` when there isn't one.
pub fn detect(directory: &Path) -> Option<Language> {
    let read = |name| std::fs::read_to_string(directory.join(name)).ok();

    if directory.join("artisan").is_file() {
        Some(Language::Php)
    } else if read("Cargo.toml").is_some_and(|manifest| depends_on_laravel(&manifest)) {
        Some(Language::Rust)
    } else if read("go.mod").is_some_and(|module| requires_laravel(&module)) {
        Some(Language::Go)
    } else {
        None
    }
}

fn depends_on_laravel(manifest: &str) -> bool {
    let Ok(manifest) = manifest.parse::<toml_edit::DocumentMut>() else {
        return false;
    };
    let Some(dependencies) = manifest
        .get("dependencies")
        .and_then(|item| item.as_table_like())
    else {
        return false;
    };

    dependencies.iter().any(|(name, value)| {
        name == "laravel-rust"
            || value.get("package").and_then(|package| package.as_str()) == Some("laravel-rust")
    })
}

fn requires_laravel(module: &str) -> bool {
    module
        .lines()
        .map(|line| line.trim().trim_start_matches("require").trim_start())
        .any(|line| {
            line.split_whitespace().next() == Some("go.laravel.com")
                && !line.contains("// indirect")
        })
}

/// Registers the app in `directory`, or finds it when it already is, and makes it the active one.
pub async fn add(directory: &Path) -> laravel::Result<Project> {
    let path = std::path::absolute(directory).unwrap_or_else(|_| directory.to_path_buf());
    // Components drop a trailing separator, which would register the same folder twice...
    let path: PathBuf = path.components().collect();
    let language = detect(&path).ok_or_else(|| NotLaravel(path.clone()))?;
    let text = path.to_string_lossy().into_owned();

    let project = match Project::query()
        .filter(Project::path.eq(&text))
        .first()
        .await?
    {
        Some(mut project) => {
            if project.language != language {
                update!(project { language }).await?;
            }
            project
        }
        None => {
            let name = path
                .file_name()
                .map_or_else(|| text.clone(), |name| name.to_string_lossy().into_owned());
            create!(Project {
                name,
                path: text,
                language
            })
            .await?
        }
    };
    activate(Some(project.id)).await?;

    Ok(project)
}

pub async fn all() -> laravel::Result<Vec<Project>> {
    Project::query()
        .order_by(Project::name)
        .order_by(Project::id)
        .get()
        .await
}

pub async fn activate(project_id: Option<i64>) -> laravel::Result<()> {
    let mut setting = Setting::current().await?;
    update!(setting {
        active_project_id: project_id
    })
    .await?;

    Ok(())
}

/// Forgets a project and its history. The project's files aren't touched.
pub async fn remove(project_id: i64) -> laravel::Result<()> {
    Project::query()
        .filter(Project::id.eq(project_id))
        .delete()
        .await?;

    Ok(())
}

pub async fn save_scratch(project_id: i64, scratch: String) -> laravel::Result<()> {
    if let Some(mut project) = Project::find(project_id).await? {
        update!(project {
            scratch: Some(scratch)
        })
        .await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(file: &str, contents: &str) -> Option<Language> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(file), contents).unwrap();
        detect(dir.path())
    }

    #[test]
    fn each_languages_marker_is_recognised() {
        assert_eq!(detected("artisan", ""), Some(Language::Php));
        assert_eq!(
            detected("Cargo.toml", "[dependencies]\nlaravel-rust = \"0.4\""),
            Some(Language::Rust)
        );
        assert_eq!(
            detected(
                "Cargo.toml",
                "[dependencies.laravel]\npackage = \"laravel-rust\""
            ),
            Some(Language::Rust)
        );
        assert_eq!(
            detected("go.mod", "module app\n\nrequire go.laravel.com v0.4.0\n"),
            Some(Language::Go)
        );
        assert_eq!(
            detected(
                "go.mod",
                "module app\nrequire (\n\tgo.laravel.com v0.4.0\n)\n"
            ),
            Some(Language::Go)
        );
    }

    #[test]
    fn other_projects_are_not_laravel() {
        assert_eq!(detected("Cargo.toml", "[dependencies]\naxum = \"1\""), None);
        assert_eq!(detected("Cargo.toml", "not toml ["), None);
        assert_eq!(
            detected("go.mod", "module app\nrequire go.laravel.com.evil v1\n"),
            None
        );
        assert_eq!(
            detected(
                "go.mod",
                "module app\nrequire go.laravel.com v0.4.0 // indirect\n"
            ),
            None
        );
        assert_eq!(detected("composer.json", "{}"), None);
    }
}
