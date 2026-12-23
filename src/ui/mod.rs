//! The window, drawn with Rune.
//!
//! [`App`] is everything on screen. It lives on the UI thread, which must never wait: work goes to
//! the backend through [`Bridge`], and its answer comes back as a change to `App`.

mod history;
mod icons;
mod logs;
mod mail;
mod notify;
mod settings;
mod sidebar;
#[cfg(test)]
mod tests;
mod theme;
mod tinker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use rune::{AppSpec, Chrome, Cx, El, FileDialogOptions, KeyEvent, PointerPress, Tx};
use rune_kit::shell::{self, PaneState, SplitView, Toolbar};
use rune_kit::{
    Button, ButtonVariant, IconButton, IconButtonVariant, Kit, SegmentedControl, glyphs,
};
use rune_laravel::{Backend, Bridge};

use crate::models::{Project, Setting};
use crate::services::{mail as mail_service, projects};

const APP_ID: &str = "com.mattmiranda.nexus";
const SIZE: (f32, f32) = (1180.0, 760.0);

pub struct App {
    bridge: Bridge<App>,
    settings: Setting,
    projects: Vec<Project>,
    place: Place,
    tab: Tab,
    sidebar: PaneState,
    /// The select or popover that's open. Only one can be.
    open: Option<&'static str>,
    dialog: Option<Dialog>,
    project_menu: Option<(i64, PointerPress)>,
    /// Each project keeps its code and its last result while Nexus is open.
    tinkers: HashMap<i64, tinker::Tinker>,
    logs: logs::Logs,
    mail: mail::Mail,
    history: history::History,
    form: settings::Form,
    notices: Vec<notify::Notice>,
    next_notice: u64,
    /// Whether the window is in front.
    focused: bool,
    fonts_added: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Project,
    Mail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Tinker,
    Logs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Dialog {
    Settings,
    History,
    RemoveProject(i64),
    EmptyLog(PathBuf),
    DeleteMail,
}

/// Opens the window and stays until it's closed.
pub fn run() -> ExitCode {
    notify::register();
    let backend = match Backend::start(crate::configure()) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("Nexus couldn't start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let _logging = backend.app().init_logging();
    let app = match App::load(&backend) {
        Ok(app) => app,
        Err(error) => {
            tracing::error!(%error, "Nexus couldn't read its database");
            eprintln!("Nexus couldn't read its database: {error:#}");
            return ExitCode::FAILURE;
        }
    };

    let scheme = theme::scheme(app.settings.theme);
    window(app).color_scheme(scheme).run();
    backend.shutdown(Duration::from_secs(1));

    ExitCode::SUCCESS
}

fn window(app: App) -> rune::App<App> {
    let spec = AppSpec {
        min_size: Some((760.0, 480.0)),
        families: theme::FAMILIES,
        setup: Some(|s: &mut App, waker| s.bridge.attach(waker)),
        poll: Some(poll),
        on_key: Some(on_key),
        scenes: SCENES,
        ..AppSpec::without_init("Nexus", SIZE, view)
    };

    spec.with_state(app)
        .chrome(Chrome {
            full_size_content: true,
            traffic_lights: None,
            drag_regions: true,
        })
        .standard_menus()
        .on_focus(|s, focused, _| s.focused = focused)
        .on_quit(|s, _| s.finish())
        // What `--settle` waits for before it takes a picture...
        .settle_ready(Duration::from_secs(120), |s| {
            !s.logs.is_opening() && s.bridge.pending() <= s.watchers()
        })
}

type Scene = (&'static str, fn(&mut App));

/// States to look at with `--snap picture.png --scene name`.
const SCENES: &[Scene] = &[
    ("tinker", |s| s.tab = Tab::Tinker),
    ("run", |s| s.run_code(None)),
    ("tree", |s| s.run_for(tinker::View::Tree)),
    ("sql", |s| s.run_for(tinker::View::Sql)),
    ("logs", |s| s.tab = Tab::Logs),
    ("mail", |s| s.place = Place::Mail),
    ("settings", App::open_settings),
    ("history", App::open_history),
];

impl App {
    fn load(backend: &Backend) -> laravel::Result<Self> {
        let (settings, projects) = backend.block_on(async {
            Ok::<_, laravel::Error>((Setting::current().await?, projects::all().await?))
        })?;

        let mut app = Self {
            bridge: Bridge::new(backend.clone()),
            form: settings::Form::new(&settings),
            settings,
            projects,
            place: Place::Project,
            tab: Tab::Tinker,
            sidebar: PaneState::new(240.0).range(190.0, 420.0),
            open: None,
            dialog: None,
            project_menu: None,
            tinkers: HashMap::new(),
            logs: logs::Logs::default(),
            mail: mail::Mail::default(),
            history: history::History::default(),
            notices: Vec::new(),
            next_notice: 0,
            focused: true,
            fonts_added: false,
        };
        app.start();

        Ok(app)
    }

    /// Starts what runs for as long as the window is open.
    fn start(&mut self) {
        notify::listen(self.bridge.emitter());
        self.open_project();
        self.find_mail();
    }

    /// The calls that never end by themselves: following a log, and watching for mail.
    fn watchers(&self) -> usize {
        usize::from(self.active().is_some()) + self.mail.watchers() + self.notices.len()
    }

    /// Saves what's still unsaved. The window is closing, so this may wait.
    fn finish(&mut self) {
        let unsaved = self.unsaved_code();
        for id in self.tinkers.keys() {
            self.bridge.cancel(&tinker::run_key(*id));
        }
        self.bridge.backend().block_on(async move {
            for (id, code) in unsaved {
                if let Err(error) = projects::save_scratch(id, code).await {
                    tracing::error!(%error, "The last code wasn't saved");
                }
            }
            mail_service::mailpit::stop().await;
        });
    }

    fn project(&self, id: i64) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// The project that Tinker and Logs are about.
    fn active(&self) -> Option<&Project> {
        self.project(self.settings.active_project_id?)
    }

    fn select_project(&mut self, id: i64) {
        self.place = Place::Project;
        if self.settings.active_project_id == Some(id) || self.project(id).is_none() {
            return;
        }
        self.settings.active_project_id = Some(id);
        self.bridge.latest(
            "projects.activate",
            projects::activate(Some(id)),
            |s, saved| {
                if let Err(error) = saved {
                    s.fail("The project wasn't remembered", error);
                }
            },
        );
        self.open_project();
    }

    /// Loads the active project's code and follows its log.
    fn open_project(&mut self) {
        if let Some(project) = self.active() {
            let (id, tinker) = (project.id, tinker::Tinker::new(project));
            self.tinkers.entry(id).or_insert(tinker);
        }
        self.follow_log();
    }

    fn add_project(&mut self, folder: PathBuf) {
        let work = async move {
            let project = projects::add(&folder).await?;
            Ok::<_, laravel::Error>((project.id, projects::all().await?))
        };
        self.bridge.call(work, |s, added| match added {
            Ok((id, projects)) => {
                s.projects = projects;
                s.settings.active_project_id = Some(id);
                s.place = Place::Project;
                s.open_project();
                s.check_wiring();
            }
            Err(error) => s.fail("The project wasn't added", error),
        });
    }

    fn remove_project(&mut self, id: i64) {
        self.bridge.cancel(&tinker::run_key(id));
        self.bridge.cancel(&tinker::save_key(id));
        self.bridge.call(projects::remove(id), move |s, removed| {
            if let Err(error) = removed {
                return s.fail("The project wasn't removed", error);
            }
            s.projects.retain(|project| project.id != id);
            s.tinkers.remove(&id);
            if s.settings.active_project_id == Some(id) {
                s.settings.active_project_id = None;
                match s.projects.first().map(|project| project.id) {
                    Some(next) => s.select_project(next),
                    None => s.open_project(),
                }
            }
            s.check_wiring();
        });
    }

    /// Opens or closes a select or popover, closing the one that was open.
    fn toggle_open(&mut self, key: &'static str) {
        self.open = (self.open != Some(key)).then_some(key);
    }

    /// Asks where to save a file, and writes it there.
    fn save_as(&mut self, name: String, contents: Vec<u8>, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: format!("Save {name}"),
            file_name: Some(name),
            ..FileDialogOptions::default()
        };
        tx.save_file(options, |s: &mut App, chosen, _: &mut Tx| match chosen {
            Ok(Some(path)) => {
                let write = async move { tokio::fs::write(&path, contents).await };
                s.bridge.call(write, |s, written| {
                    if let Err(error) = written {
                        s.fail("The file wasn't saved", error);
                    }
                });
            }
            Ok(None) => {}
            Err(error) => s.fail("The save dialog didn't open", error),
        });
    }

    /// Saves the settings as they are now.
    fn store_settings(&mut self) {
        let settings = self.settings.clone();
        self.bridge
            .latest("settings", settings.store(), |s, saved| {
                if let Err(error) = saved {
                    s.fail("The settings weren't saved", error);
                }
            });
    }
}

fn poll(s: &mut App, _: f64, tx: &mut Tx) -> bool {
    if !s.fonts_added {
        s.fonts_added = true;
        tx.add_static_font(theme::PAPER_MONO);
    }

    Bridge::drain(s, |s| &s.bridge)
}

fn on_key(s: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if s.dialog.is_some() {
        return false;
    }
    if shell::is_sidebar_toggle(event) {
        s.sidebar.toggle();
    } else if event.is_command(',') {
        s.open_settings();
    } else if event.is_command('1') {
        (s.place, s.tab) = (Place::Project, Tab::Tinker);
    } else if event.is_command('2') {
        (s.place, s.tab) = (Place::Project, Tab::Logs);
    } else if event.is_command('3') {
        s.place = Place::Mail;
    } else {
        return false;
    }

    true
}

fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = theme::kit(s.settings.theme, cx.system_dark());
    let mut layer = Vec::new();

    let main = match (s.place, s.active()) {
        (Place::Mail, _) => mail::view(s, &k, &mut layer),
        (Place::Project, None) => welcome(&k),
        (Place::Project, Some(project)) => match s.tab {
            Tab::Tinker => tinker::view(s, &k, project),
            Tab::Logs => logs::view(s, &k, project, &mut layer),
        },
    };
    let body = SplitView::new(main)
        .sidebar(
            &s.sidebar,
            |s: &mut App| &mut s.sidebar,
            sidebar::view(s, &k, &mut layer),
        )
        .toolbar(toolbar(s, &k, &mut layer))
        .titlebar_inset(cx.titlebar_inset())
        .main_min_width(420.0)
        .flat_main(true)
        .reduced_motion(cx.is_reduced_motion())
        .build(&k);

    dialog(s, &k, &mut layer);
    layer.extend(notify::view(s, &k));

    rune_kit::root(body, layer)
}

fn toolbar(s: &App, k: &Kit, layer: &mut Vec<El>) -> Toolbar {
    if s.place == Place::Mail {
        return mail::toolbar(s, k, layer);
    }
    let Some(project) = s.active() else {
        return Toolbar::new();
    };

    let selected = match s.tab {
        Tab::Tinker => 0,
        Tab::Logs => 1,
    };
    let tabs = SegmentedControl::new(&["Tinker", "Logs"], Some(selected))
        .key("tabs")
        .label("Project views")
        .as_tabs()
        .fit()
        .on_pick(|s: &mut App, tab, _| s.tab = if tab == 0 { Tab::Tinker } else { Tab::Logs })
        .build(k);
    let toolbar = Toolbar::new().title(project.name.clone()).center(tabs);
    if s.tab == Tab::Logs {
        return toolbar;
    }

    let beside = s.settings.side_by_side;
    toolbar
        .trailing(
            IconButton::new(if beside {
                &icons::BELOW
            } else {
                &icons::BESIDE
            })
            .variant(IconButtonVariant::GhostMuted)
            .label(if beside {
                "Put the result below"
            } else {
                "Put the result beside"
            })
            .on_press(|s: &mut App| {
                s.settings.side_by_side = !s.settings.side_by_side;
                s.store_settings();
            })
            .build(k)
            .key("layout"),
        )
        .trailing(
            IconButton::new(&glyphs::CLOCK)
                .variant(IconButtonVariant::GhostMuted)
                .label("Run history")
                .on_press(App::open_history)
                .build(k)
                .key("history"),
        )
}

fn welcome(k: &Kit) -> El {
    let add = Button::new("Add a project…")
        .variant(ButtonVariant::Contrast)
        .on_press(|_: &mut App, tx: &mut Tx| sidebar::pick_project(tx))
        .build(k)
        .key("welcome-add");

    theme::blank(
        k,
        &glyphs::FOLDER,
        "Add a Laravel project",
        "Nexus works with Laravel apps in PHP, Rust and Go. Choose a project's folder to tinker with it and read its logs.",
        [add],
    )
}

fn dialog(s: &App, k: &Kit, layer: &mut Vec<El>) {
    match &s.dialog {
        None => {}
        Some(Dialog::Settings) => settings::view(s, k, layer),
        Some(Dialog::History) => history::view(s, k, layer),
        Some(Dialog::RemoveProject(id)) => {
            let id = *id;
            let name = s
                .project(id)
                .map_or("this project", |project| &project.name);
            notify::confirm(
                k,
                layer,
                &format!("Remove {name}?"),
                "Nexus forgets the project, its saved code and its run history. The project's own files stay as they are.".into(),
                "Remove",
                move |s, _| s.remove_project(id),
            );
        }
        Some(Dialog::EmptyLog(path)) => {
            let path = path.clone();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            notify::confirm(
                k,
                layer,
                &format!("Empty {name}?"),
                "This deletes everything in the log file, not only what's shown here.".into(),
                "Empty the log",
                move |s, _| s.empty_log(path.clone()),
            );
        }
        Some(Dialog::DeleteMail) => notify::confirm(
            k,
            layer,
            "Delete all mail?",
            "This deletes every message on the mail server, from all projects.".into(),
            "Delete all",
            |s, _| s.delete_mail(),
        ),
    }
}
