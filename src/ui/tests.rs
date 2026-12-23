//! The whole window, without a screen: real clicks and keys, a real backend and database.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use rune::{Env, Key, Mods, Runtime};

use super::*;
use crate::models::Run;
use crate::testing::data_dir;

struct Window {
    runtime: Runtime<App>,
    backend: Backend,
}

impl Window {
    /// Opens Nexus with these folders added, the last of them active.
    fn open(folders: &[&Path]) -> Self {
        let backend = Backend::start(crate::app::configure_in(&data_dir())).unwrap();
        let folders: Vec<PathBuf> = folders.iter().map(|folder| folder.to_path_buf()).collect();
        backend.block_on(async move {
            for folder in folders {
                projects::add(&folder).await.unwrap();
            }
        });
        let app = App::load(&backend).unwrap();
        let mut runtime = window(app).headless_runtime(SIZE, Env::new(true, 1.0));
        runtime.frame(0.0);

        Self { runtime, backend }
    }

    fn app(&self) -> &App {
        &self.runtime.state
    }

    /// Lets the backend answer until `done`.
    fn wait(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done(&self.runtime.state) {
            assert!(Instant::now() < deadline, "still waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.runtime.update(|s, _| {
                Bridge::drain(s, |s| &s.bridge);
            });
            self.runtime.frame(0.016);
        }
    }

    fn click(&mut self, key: &str) {
        self.runtime.click(key);
    }

    fn command(&mut self, key: Key) {
        let mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        self.runtime.key(KeyEvent { key, mods });
        self.runtime.frame(0.016);
    }

    fn shows(&self, key: &str) -> bool {
        self.runtime.find(key).is_some()
    }

    fn code(&self) -> &str {
        self.app().active_code().unwrap()
    }

    fn write(&mut self, code: &str) {
        self.runtime.update(|s, _| s.use_code(code));
        self.runtime.frame(0.016);
    }
}

/// A folder that looks like a PHP app, whose `artisan` does nothing.
fn php_project() -> PathBuf {
    let folder = data_dir();
    std::fs::write(folder.join("artisan"), "").unwrap();
    std::fs::create_dir_all(folder.join("storage/logs")).unwrap();
    std::fs::canonicalize(&folder).unwrap()
}

fn log(folder: &Path, line: &str) {
    let path = folder.join("storage/logs/laravel.log");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

#[test]
fn without_projects_it_asks_for_one() {
    let window = Window::open(&[]);

    assert!(window.shows("welcome-add"));
    assert!(!window.shows("tabs"));
}

#[test]
fn typed_code_is_saved_and_each_project_keeps_its_own() {
    let (first, second) = (php_project(), php_project());
    let mut window = Window::open(&[&first, &second]);
    let ids: Vec<i64> = [&first, &second]
        .iter()
        .map(|folder| {
            let folder = std::fs::canonicalize(folder).unwrap();
            let is_it =
                |project: &&Project| std::fs::canonicalize(&project.path).unwrap() == folder;
            window.app().projects.iter().find(is_it).unwrap().id
        })
        .collect();

    let starter = window.code().to_owned();
    window.click(&format!("editor-{}", ids[1]));
    window.runtime.key(KeyEvent {
        key: Key::Text("7".into()),
        mods: Mods::default(),
    });
    window.runtime.frame(0.016);
    let typed = window.code().to_owned();
    assert_eq!(typed.replacen('7', "", 1), starter);

    window.click(&format!("project-{}", ids[0]));
    assert_eq!(window.code(), starter);
    window.click(&format!("project-{}", ids[1]));
    assert_eq!(window.code(), typed);

    window.wait("the save", |s| s.unsaved_code().is_empty());
    let saved = window.backend.block_on(projects::all()).unwrap();
    let scratch = |id| saved.iter().find(|p| p.id == id).unwrap().scratch.clone();
    assert_eq!(scratch(ids[1]).as_deref(), Some(&*typed));
    assert_eq!(scratch(ids[0]), None);
}

#[test]
fn closing_the_window_saves_what_was_just_typed() {
    let mut window = Window::open(&[&php_project()]);
    window.write("$last = 'words';");

    window.runtime.update(|s, _| s.finish());

    let saved = window.backend.block_on(projects::all()).unwrap();
    assert_eq!(saved[0].scratch.as_deref(), Some("$last = 'words';"));
}

/// The project isn't a real app, so the run fails; what matters is that it ends and is recorded.
#[test]
fn the_shortcut_runs_the_code() {
    let mut window = Window::open(&[&php_project()]);
    let id = window.app().projects[0].id;
    window.write("1 + 1");
    window.click(&format!("editor-{id}"));

    window.command(Key::Enter);
    assert!(window.shows("stop"));

    window.wait("the run", |s| !s.is_running());
    assert!(window.shows("run"));
    let ran = !window.app().notices.is_empty() || window.app().has_result();
    assert!(ran, "neither a result nor an error is shown");
    assert_eq!(window.code(), "1 + 1");
}

#[test]
fn the_log_is_followed() {
    let folder = php_project();
    log(&folder, "[2026-01-02 03:04:05] local.ERROR: The first one");
    let mut window = Window::open(&[&folder]);
    window.command(Key::Command('2'));
    window.wait("the log", |s| s.logs.shown() == 1);

    log(&folder, "[2026-01-02 03:04:06] local.INFO: The second one");
    window.wait("the new line", |s| s.logs.shown() == 2);
}

#[test]
fn a_project_is_only_removed_after_confirming() {
    let folder = php_project();
    let mut window = Window::open(&[&folder]);
    let id = window.app().projects[0].id;

    window
        .runtime
        .update(|s, _| s.dialog = Some(Dialog::RemoveProject(id)));
    window.runtime.frame(0.016);
    window.click("cancel");
    assert_eq!(window.app().projects.len(), 1);

    window
        .runtime
        .update(|s, _| s.dialog = Some(Dialog::RemoveProject(id)));
    window.runtime.frame(0.016);
    window.click("confirm");
    window.wait("the removal", |s| s.projects.is_empty());
    assert!(window.shows("welcome-add"));
    assert!(folder.join("artisan").exists());
    let runs = window.backend.block_on(Run::history(id));
    assert!(runs.unwrap().is_empty());
}

#[test]
fn shortcuts_open_every_place() {
    let mut window = Window::open(&[&php_project()]);

    window.command(Key::Command('3'));
    assert_eq!(window.app().place, Place::Mail);
    window.command(Key::Command('2'));
    assert_eq!(
        (window.app().place, window.app().tab),
        (Place::Project, Tab::Logs)
    );
    window.command(Key::Command('1'));
    assert_eq!(window.app().tab, Tab::Tinker);
    window.command(Key::Command(','));
    assert_eq!(window.app().dialog, Some(Dialog::Settings));
}
