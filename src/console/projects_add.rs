use std::path::PathBuf;

use laravel::console::{Console, command};

use crate::services::projects;

/// Add a Laravel project to Nexus and open it there.
#[command("projects:add")]
pub async fn projects_add(
    /// The project's folder.
    #[arg(default_value = ".")]
    path: PathBuf,
    console: &mut Console,
) -> laravel::Result<()> {
    let project = projects::add(&path).await?;
    console.success(format!(
        "Added {}, a {} project.",
        project.name,
        project.language.label()
    ));

    Ok(())
}
