use std::time::Duration;

use app::models::{Language, Project, Run, Setting};
use app::services::projects;
use app::testing::{app, data_dir};

fn laravel_project() -> std::path::PathBuf {
    let directory = data_dir();
    std::fs::write(directory.join("artisan"), "").unwrap();
    directory
}

#[laravel::test(app = app)]
async fn adding_a_project_makes_it_active_and_adding_it_twice_does_not_copy_it() {
    let directory = laravel_project();

    let first = projects::add(&directory).await.unwrap();
    let again = projects::add(&directory.join("")).await.unwrap();

    assert_eq!(first.id, again.id);
    assert_eq!(
        (first.language, projects::all().await.unwrap().len()),
        (Language::Php, 1)
    );
    assert_eq!(
        Setting::current().await.unwrap().active_project_id,
        Some(first.id)
    );
}

#[laravel::test(app = app)]
async fn a_folder_without_a_laravel_app_is_refused() {
    let error = projects::add(&data_dir()).await.unwrap_err();

    assert!(
        error.to_string().contains("isn't a Laravel project"),
        "{error}"
    );
}

#[laravel::test(app = app)]
async fn a_project_that_was_rewritten_changes_language() {
    let directory = laravel_project();
    projects::add(&directory).await.unwrap();
    std::fs::remove_file(directory.join("artisan")).unwrap();
    std::fs::write(
        directory.join("go.mod"),
        "module app\nrequire go.laravel.com v0.4.0\n",
    )
    .unwrap();

    assert_eq!(
        projects::add(&directory).await.unwrap().language,
        Language::Go
    );
}

#[laravel::test(app = app)]
async fn removing_a_project_takes_its_history_and_leaves_its_files() {
    let directory = laravel_project();
    let project = projects::add(&directory).await.unwrap();
    Run::record(project.id, "1;".into(), true, 5).await.unwrap();

    projects::remove(project.id).await.unwrap();

    assert!(projects::all().await.unwrap().is_empty());
    assert!(Run::history(project.id).await.unwrap().is_empty());
    assert_eq!(Setting::current().await.unwrap().active_project_id, None);
    assert!(directory.join("artisan").exists());
}

#[laravel::test(app = app)]
async fn history_keeps_the_newest_hundred_of_each_project() {
    let one = projects::add(&laravel_project()).await.unwrap();
    let other = projects::add(&laravel_project()).await.unwrap();
    Run::record(other.id, "other".into(), true, 1)
        .await
        .unwrap();
    for index in 0..103 {
        app::services::tinker::record(one.id, &index.to_string(), true, Duration::from_millis(2))
            .await
            .unwrap();
    }

    let history = Run::history(one.id).await.unwrap();

    assert_eq!(
        (
            history.len(),
            history[0].code.as_str(),
            history[99].code.as_str()
        ),
        (100, "102", "3")
    );
    assert_eq!(Run::history(other.id).await.unwrap().len(), 1);
}

#[laravel::test(app = app)]
async fn scratch_code_is_kept_as_it_was_typed() {
    let project = projects::add(&laravel_project()).await.unwrap();

    projects::save_scratch(project.id, "  $a;\n\n".into())
        .await
        .unwrap();

    assert_eq!(
        Project::find(project.id)
            .await
            .unwrap()
            .unwrap()
            .scratch
            .as_deref(),
        Some("  $a;\n\n")
    );
}
