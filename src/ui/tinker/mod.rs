//! The code editor, and running what's in it.

mod output;
mod sql;
mod table;

use std::time::{Duration, Instant};

use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, CodeEditor, ControlSize, IndentStyle, Kit, ScrollBar, SplitAxis,
    SplitPane,
};

use super::{App, icons, theme};
use crate::models::{Language, Project};
use crate::services::projects;
use crate::services::tinker::{self, Outcome, Stage};
pub use output::View;

/// How long after the last keystroke the code is saved.
const SAVE_AFTER: Duration = Duration::from_millis(600);

/// What Tinker has open for one project.
pub struct Tinker {
    language: Language,
    code: TextEdit,
    unsaved: bool,
    running: Option<Running>,
    result: Option<output::Shown>,
    /// The view the user last picked, for results that have it.
    preferred: Option<output::View>,
    /// How much of the pane the editor takes.
    split: f32,
}

struct Running {
    code: String,
    stage: Stage,
    started: Instant,
}

impl Tinker {
    pub fn new(project: &Project) -> Self {
        let code = project
            .scratch
            .clone()
            .unwrap_or_else(|| tinker::starter(project.language).to_owned());

        Self {
            language: project.language,
            code: TextEdit::new(code),
            unsaved: false,
            running: None,
            result: None,
            preferred: None,
            split: 0.42,
        }
    }

    /// The selection, or everything when nothing is selected.
    fn to_run(&self) -> &str {
        let selected = self.code.selected();

        if selected.trim().is_empty() {
            &self.code.text
        } else {
            selected
        }
    }
}

pub fn run_key(project_id: i64) -> String {
    format!("run-{project_id}")
}

pub fn save_key(project_id: i64) -> String {
    format!("save-{project_id}")
}

impl App {
    fn tinker(&self) -> Option<&Tinker> {
        self.tinkers.get(&self.settings.active_project_id?)
    }

    fn tinker_mut(&mut self) -> Option<&mut Tinker> {
        self.tinkers.get_mut(&self.settings.active_project_id?)
    }

    /// Runs `code`, or what the editor would run.
    pub fn run_code(&mut self, code: Option<String>) {
        let Some(project) = self.active().cloned() else {
            return;
        };
        let id = project.id;
        let Some(tinker) = self.tinkers.get_mut(&id) else {
            return;
        };
        let code = code.unwrap_or_else(|| tinker.to_run().to_owned());
        if tinker.running.is_some() || code.trim().is_empty() {
            return;
        }
        tinker.running = Some(Running {
            code: code.clone(),
            stage: Stage::Running,
            started: Instant::now(),
        });

        let emitter = self.bridge.emitter();
        let work = async move {
            tinker::run(&project, &code, move |stage| {
                emitter.emit(move |s| {
                    if let Some(running) = s.tinkers.get_mut(&id).and_then(|t| t.running.as_mut()) {
                        running.stage = stage;
                    }
                });
            })
            .await
        };
        self.bridge
            .latest(run_key(id), work, move |s, outcome| s.ran(id, outcome));
    }

    /// Runs the editor's code and shows the result in this view.
    pub fn run_for(&mut self, view: View) {
        if let Some(tinker) = self.tinker_mut() {
            tinker.preferred = Some(view);
        }
        self.run_code(None);
    }

    fn ran(&mut self, project_id: i64, outcome: laravel::Result<Outcome>) {
        let Some(tinker) = self.tinkers.get_mut(&project_id) else {
            return;
        };
        tinker.running = None;
        match outcome {
            Ok(outcome) => tinker.result = Some(output::Shown::new(outcome, tinker.preferred)),
            Err(error) => self.fail("The code didn't run", error),
        }
    }

    /// Ends the run, and whatever processes it started.
    fn stop_code(&mut self) {
        let Some(id) = self.settings.active_project_id else {
            return;
        };
        let Some(running) = self
            .tinkers
            .get_mut(&id)
            .and_then(|tinker| tinker.running.take())
        else {
            return;
        };
        self.bridge.cancel(&run_key(id));

        let elapsed = running.started.elapsed();
        if let Some(tinker) = self.tinkers.get_mut(&id) {
            tinker.result = Some(output::Shown::stopped(elapsed));
        }
        let record = async move { tinker::record(id, &running.code, false, elapsed).await };
        self.bridge.call(record, |_, recorded| {
            if let Err(error) = recorded {
                tracing::warn!(%error, "The stopped run isn't in the history");
            }
        });
    }

    /// Puts code from the history in the editor, where undo brings back what it replaced.
    pub fn use_code(&mut self, code: &str) {
        if let Some(tinker) = self.tinker_mut() {
            tinker.code.replace_text_recorded(code);
            self.code_changed();
        }
    }

    fn code_changed(&mut self) {
        let Some(id) = self.settings.active_project_id else {
            return;
        };
        let Some(tinker) = self.tinkers.get_mut(&id) else {
            return;
        };
        tinker.unsaved = true;
        let code = tinker.code.text.clone();
        self.bridge.debounce(
            save_key(id),
            SAVE_AFTER,
            projects::save_scratch(id, code),
            move |s, saved| match saved {
                Ok(()) => {
                    if let Some(tinker) = s.tinkers.get_mut(&id) {
                        tinker.unsaved = false;
                    }
                }
                Err(error) => s.fail("The code wasn't saved", error),
            },
        );
    }

    /// The code that a save hasn't reached yet, by project.
    pub fn unsaved_code(&self) -> Vec<(i64, String)> {
        self.tinkers
            .iter()
            .filter(|(_, tinker)| tinker.unsaved)
            .map(|(id, tinker)| (*id, tinker.code.text.clone()))
            .collect()
    }
}

pub fn view(s: &App, k: &Kit, project: &Project) -> El {
    let Some(tinker) = s.tinker() else {
        return rune::el();
    };
    let axis = if s.settings.side_by_side {
        SplitAxis::Horizontal
    } else {
        SplitAxis::Vertical
    };

    SplitPane::new(
        axis,
        tinker.split,
        editor(k, project, tinker),
        output::view(s, k, tinker),
    )
    .key("tinker")
    .min_sizes(140.0, 140.0)
    .label("Resize the editor and the result")
    .on_change(|s: &mut App, split| {
        if let Some(tinker) = s.tinker_mut() {
            tinker.split = split;
        }
    })
    .on_double_press(|s: &mut App| {
        if let Some(tinker) = s.tinker_mut() {
            tinker.split = 0.42;
        }
    })
    .build(k)
}

fn editor(k: &Kit, project: &Project, tinker: &Tinker) -> El {
    let (syntax, indent) = match tinker.language {
        Language::Php => ("php", IndentStyle::Spaces(4)),
        Language::Rust => ("rust", IndentStyle::Spaces(4)),
        Language::Go => ("go", IndentStyle::Tabs),
    };
    // The line numbers are only as tall as the code, so a colour of their own would end midway...
    let mut plain = k.clone();
    plain.c.layer_01 = Color::TRANSPARENT;
    plain.c.border_muted = Color::TRANSPARENT;
    let editor = CodeEditor::new(&tinker.code)
        .key(format!("editor-{}", project.id))
        .language(syntax)
        .style(theme::CODE)
        .label("Code to run")
        .indent(indent)
        .auto_close_pairs(true)
        .plain()
        .on_edit_opt(|s: &mut App| s.tinker_mut().map(|tinker| &mut tinker.code))
        .on_change(|s: &mut App, _| s.code_changed())
        .on_key(|s: &mut App, event: &KeyEvent, _: &mut Tx| {
            let run = event.key == Key::Enter && event.mods.cmd;
            if run {
                s.run_code(None);
            }
            run
        })
        .build(&plain)
        .min_h_frac(1.0);
    let editor = col()
        .key("editor-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(editor)
        .scroll_bar(k);

    let selection = !tinker.code.selected().trim().is_empty();
    let shortcut = if cfg!(target_os = "macos") {
        "⌘↩"
    } else {
        "Ctrl+Enter"
    };
    let mut bar = row()
        .key("run-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted);
    bar = match &tinker.running {
        Some(running) => bar
            .child(
                Button::new("Stop")
                    .control_size(ControlSize::Small)
                    .leading_with(|color| rune::icon(&icons::STOP, 14.0).color(color))
                    .on_press(App::stop_code)
                    .build(k)
                    .key("stop"),
            )
            .child(rune_kit::Spinner::new().size(14.0).build(k))
            .child(
                text(match &running.stage {
                    Stage::Running => "Running…".to_owned(),
                    Stage::Building(line) if line.trim().is_empty() => "Building…".to_owned(),
                    Stage::Building(line) => line.trim().to_owned(),
                })
                .key("stage")
                .font(theme::CODE_SMALL)
                .color(k.c.text_muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
            ),
        None => bar
            .child(
                Button::new(if selection { "Run selection" } else { "Run" })
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .leading_with(|color| rune::icon(&icons::PLAY, 14.0).color(color))
                    .on_press(|s: &mut App| s.run_code(None))
                    .build(k)
                    .key("run"),
            )
            .child(theme::muted(k, shortcut)),
    };

    col()
        .key("editor-pane")
        .w_full()
        .h_full()
        .child(editor)
        .child(
            bar.child(spacer())
                .child(theme::muted(k, tinker.language.label())),
        )
}

#[cfg(test)]
impl App {
    pub fn active_code(&self) -> Option<&str> {
        self.tinker().map(|tinker| tinker.code.text.as_str())
    }

    pub fn is_running(&self) -> bool {
        self.tinker().is_some_and(|tinker| tinker.running.is_some())
    }

    pub fn has_result(&self) -> bool {
        self.tinker().is_some_and(|tinker| tinker.result.is_some())
    }
}
