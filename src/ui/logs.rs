use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{El, GrowthSpec, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    ScrollBar, Spinner, TextInput, glyphs,
};
use rune_notify::Notification;

use super::{App, Dialog, icons, theme};
use crate::models::{Language, Project};
use crate::services::logs::{self, Accumulator, Entry, Frame, Level, TimeWindow, Update};

/// How many entries stay on screen.
const KEPT: usize = 2000;
const BETWEEN_ALERTS: Duration = Duration::from_secs(5);

pub struct Logs {
    status: Status,
    has_project: bool,
    entries: Accumulator,
    /// The entries that pass the filters, with repeats folded together.
    rows: Vec<Row>,
    search: TextEdit,
    /// Empty shows every level.
    levels: HashSet<Level>,
    /// Only what was logged during one tinker run.
    window: Option<TimeWindow>,
    expanded: HashSet<u64>,
    at_bottom: bool,
    last_alert: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Opening,
    Following(PathBuf),
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    /// Where the first of them is among the entries.
    index: usize,
    id: String,
    repeats: usize,
}

impl Default for Logs {
    fn default() -> Self {
        Self {
            status: Status::Opening,
            has_project: false,
            entries: Accumulator::new(KEPT),
            rows: Vec::new(),
            search: TextEdit::new(""),
            levels: HashSet::new(),
            window: None,
            expanded: HashSet::new(),
            at_bottom: true,
            last_alert: None,
        }
    }
}

impl Logs {
    pub fn is_opening(&self) -> bool {
        self.status == Status::Opening && self.has_project
    }

    fn refresh(&mut self) {
        let shown = self
            .entries
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                self.window
                    .as_ref()
                    .is_none_or(|window| window.contains(entry))
                    && (self.levels.is_empty() || self.levels.contains(&entry.level))
                    && entry.matches(&self.search.text)
            });
        self.rows = fold_repeats(shown);
    }

    fn apply(&mut self, update: Update) -> Option<u64> {
        let mut first_new = None;
        match update {
            Update::Opened { path, recent } => {
                self.status = Status::Following(path);
                self.entries.clear();
                self.entries.push(&recent);
            }
            Update::Reset => self.entries.clear(),
            Update::Text(text) => first_new = Some(self.entries.push(&text)),
            Update::Missing => {
                self.status = Status::Missing;
                self.entries.clear();
            }
        }
        self.refresh();

        first_new
    }
}

/// One exception thrown in a loop shows as one row with a count.
fn fold_repeats<'a>(entries: impl Iterator<Item = (usize, &'a Entry)>) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut last: Option<&Entry> = None;
    for (index, entry) in entries {
        let same = last.is_some_and(|last| {
            last.level == entry.level
                && last.message == entry.message
                && last.details == entry.details
        });
        match rows.last_mut() {
            Some(row) if same => row.repeats += 1,
            _ => rows.push(Row {
                index,
                id: format!("entry-{}", entry.id),
                repeats: 1,
            }),
        }
        last = Some(entry);
    }

    rows
}

impl App {
    /// Follows the active project's log in place of the last one's.
    pub fn follow_log(&mut self) {
        self.logs = Logs::default();
        self.bridge.cancel("logs");
        let Some(project) = self.active() else {
            return;
        };

        let (id, path) = (project.id, PathBuf::from(&project.path));
        self.logs.has_project = true;
        let emitter = self.bridge.emitter();
        let work = logs::follow(path, move |update| {
            emitter.emit(move |s| {
                // One that was on its way when the project changed...
                if s.settings.active_project_id == Some(id) {
                    s.log_changed(update);
                }
            })
        });
        self.bridge.latest("logs", work, |_, ()| {});
    }

    fn log_changed(&mut self, update: Update) {
        let Some(first_new) = self.logs.apply(update) else {
            return;
        };

        let recently = self
            .logs
            .last_alert
            .is_some_and(|at| at.elapsed() < BETWEEN_ALERTS);
        if !self.settings.notify_errors || recently || self.focused {
            return;
        }
        let failed = self
            .logs
            .entries
            .entries()
            .iter()
            .rev()
            .take_while(|entry| entry.id >= first_new)
            .find(|entry| entry.level.is_error());
        if let (Some(entry), Some(project)) = (failed, self.active()) {
            let notification = Notification::new(
                format!("log-{}", project.id),
                format!("{} in {}", capitalized(entry.level.name()), project.name),
            )
            .body(entry.message.chars().take(200).collect::<String>())
            .info("project", project.id.to_string());
            self.post(notification);
            self.logs.last_alert = Some(Instant::now());
        }
    }

    /// Shows what was logged during a tinker run.
    pub fn show_run_logs(&mut self, window: Option<TimeWindow>) {
        self.tab = super::Tab::Logs;
        self.logs.levels.clear();
        self.logs.search = TextEdit::new("");
        self.logs.window = window;
        self.logs.refresh();
    }

    pub fn empty_log(&mut self, path: PathBuf) {
        let work = async move {
            laravel::task::spawn_blocking(move || logs::clear(&path))
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())
        };
        self.bridge.call(work, |s, emptied: Result<(), String>| {
            if let Err(error) = emptied {
                s.fail("The log wasn't emptied", error);
            }
        });
    }

    fn enable_daily_log(&mut self) {
        let Some(path) = self.active().map(|project| PathBuf::from(&project.path)) else {
            return;
        };
        match logs::enable_daily_file(&path) {
            Ok(true) => self.tell(
                "The daily log file is on",
                "Restart the app for it to read the changed .env file.",
            ),
            Ok(false) => self.tell(
                "The daily log file is already on",
                "The app creates it when it first logs something.",
            ),
            Err(error) => self.fail("The .env file wasn't changed", error),
        }
    }

    pub fn open_in_editor(&mut self, path: &Path, line: u32, tx: &mut Tx) {
        let url = self.settings.editor.url(path, line);
        if let Err(error) = tx.open_url(&url) {
            self.fail(
                &format!("{} didn't open", self.settings.editor.label()),
                error,
            );
        }
    }
}

pub fn view(s: &App, k: &Kit, project: &Project, _: &mut Vec<El>) -> El {
    let body = match &s.logs.status {
        Status::Opening => col()
            .w_full()
            .grow(1.0)
            .center()
            .child(Spinner::new().build(k)),
        Status::Missing => missing(k, project),
        Status::Following(_) if s.logs.rows.is_empty() => {
            if s.logs.entries.entries().is_empty() {
                theme::blank(
                    k,
                    &icons::LOGS,
                    "Nothing logged yet",
                    "New entries appear here as the app writes them.",
                    [],
                )
            } else {
                theme::blank(
                    k,
                    &glyphs::SEARCH,
                    "No entries match",
                    "Try another search, or show every level.",
                    [Button::new("Clear filters")
                        .on_press(|s: &mut App| {
                            s.logs.search = TextEdit::new("");
                            s.logs.levels.clear();
                            s.logs.window = None;
                            s.logs.refresh();
                        })
                        .build(k)
                        .key("clear-filters")],
                )
            }
        }
        Status::Following(_) => list(s, k),
    };

    col().w_full().h_full().child(filters(s, k)).child(body)
}

fn filters(s: &App, k: &Kit) -> El {
    let mut search = TextInput::new(&s.logs.search)
        .width(None)
        .placeholder("Search the log")
        .leading_icon(&glyphs::SEARCH)
        .on_edit(|s: &mut App| &mut s.logs.search)
        .on_change(|s: &mut App, _| s.logs.refresh());
    if !s.logs.search.text.is_empty() {
        search = search.clear_button();
    }
    let search = search.build(k).key("log-search");

    // Only the levels there are, and those being filtered by...
    let present: HashSet<Level> = s
        .logs
        .entries
        .entries()
        .iter()
        .map(|entry| entry.level)
        .collect();
    let levels = Level::ALL
        .into_iter()
        .filter(|level| present.contains(level) || s.logs.levels.contains(level))
        .fold(row().gap(4.0).center_y(), |levels, level| {
            let on = s.logs.levels.contains(&level);
            levels.child(
                Button::new(level.name())
                    .variant(if on {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::GhostMuted
                    })
                    .control_size(ControlSize::Small)
                    .leading(dot(theme::level_color(k, level)))
                    .on_press(move |s: &mut App| {
                        if !s.logs.levels.remove(&level) {
                            s.logs.levels.insert(level);
                        }
                        s.logs.refresh();
                    })
                    .pressed(on)
                    .build(k)
                    .key(format!("level-{}", level.name())),
            )
        });

    let mut bar = row()
        .key("log-filters")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(col().w(220.0).child(search))
        .child(levels);
    if s.logs.window.is_some() {
        bar = bar.child(
            Button::new("During the last run")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .trailing_with(|color| rune::icon(&glyphs::CLOSE, 12.0).color(color))
                .on_press(|s: &mut App| {
                    s.logs.window = None;
                    s.logs.refresh();
                })
                .build(k)
                .key("log-window"),
        );
    }
    bar = bar.child(rune::spacer());

    if let Status::Following(path) = &s.logs.status {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let path = path.clone();
        bar = bar
            .child(dot(k.c.success.icon))
            .child(
                text(name)
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .help(path.display().to_string()),
            )
            .child(
                Button::new("Clear")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut App| {
                        s.logs.entries.clear();
                        s.logs.refresh();
                    })
                    .build(k)
                    .key("clear-view")
                    .help("Clear this view. The file keeps everything."),
            )
            .child(
                IconButton::new(&icons::TRASH)
                    .variant(IconButtonVariant::GhostMuted)
                    .label("Empty the log file…")
                    .on_press(move |s: &mut App| s.dialog = Some(Dialog::EmptyLog(path.clone())))
                    .build(k)
                    .key("empty-log"),
            );
    }

    bar
}

fn missing(k: &Kit, project: &Project) -> El {
    if project.language == Language::Php {
        return theme::blank(
            k,
            &icons::LOGS,
            "No log file yet",
            "Nexus looks for *.log files in storage/logs, and starts following as soon as there is one.",
            [],
        );
    }

    theme::blank(
        k,
        &icons::LOGS,
        "No log file yet",
        &format!(
            "Laravel for {} logs to the terminal unless LOG_CHANNEL names a file. Nexus can add the daily file to it, beside what's there.",
            project.language.label()
        ),
        [Button::new("Add the daily log file")
            .on_press(App::enable_daily_log)
            .build(k)
            .key("enable-daily")],
    )
}

fn list(s: &App, k: &Kit) -> El {
    let kit = k.clone();
    let rows = col()
        .key("log-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            s.logs.rows.len(),
            28.0,
            |s: &App, i| Cow::Borrowed(s.logs.rows[i].id.as_str()),
            move |s: &App, i| {
                let shown = &s.logs.rows[i];
                s.logs
                    .entries
                    .entries()
                    .get(shown.index)
                    .map_or_else(rune::el, |entry| entry_row(s, &kit, entry, shown.repeats))
            },
        );
    let list = col()
        .key("log-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        // Opening an entry would otherwise scroll past it, to the end of its stack trace...
        .scroll(ScrollSpec {
            stick_bottom: s.logs.expanded.is_empty(),
        })
        .on_at_bottom(|s: &mut App, at_bottom| s.logs.at_bottom = at_bottom)
        .child(rows)
        .scroll_bar(k);

    let mut body = col()
        .key("log-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(list);
    if !s.logs.at_bottom {
        body = body.child(
            Button::new("Latest")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .trailing_with(|color| rune::icon(&icons::DOWN, 12.0).color(color))
                .on_press(|_: &mut App, tx: &mut Tx| tx.scroll_to_bottom("log-list"))
                .build(k)
                .key("log-latest")
                .pin(None, None, Some(16.0), Some(16.0)),
        );
    }

    body
}

fn entry_row(s: &App, k: &Kit, entry: &Entry, repeats: usize) -> El {
    let id = entry.id;
    let open = s.logs.expanded.contains(&id);
    // A long message is cut to one line...
    let has_more = !entry.details.is_empty() || entry.message.len() > 80;
    let color = theme::level_color(k, entry.level);
    // The date is the same all the way down, and the full time is in the details...
    let time = entry.time.get(11..19).unwrap_or(&entry.time).to_owned();

    let mut line = row()
        .key("line")
        .w_full()
        .min_h(28.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .child(
            text(time)
                .font(theme::CODE_SMALL)
                .color(k.c.text_faint)
                .help(entry.time.clone()),
        )
        .child(
            text(entry.level.name())
                .font(theme::CODE_SMALL)
                .color(color)
                .w(64.0),
        )
        .child(
            text(entry.message.lines().next().unwrap_or_default().to_owned())
                .font(theme::CODE_SMALL)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if repeats > 1 {
        line = line.child(
            Badge::new(format!("×{repeats}"))
                .variant(BadgeVariant::Subtle)
                .a11y_label(format!("{repeats} times"))
                .build(k),
        );
    }
    if !entry.source.is_empty() {
        line = line.child(theme::muted(k, entry.source.clone()));
    }
    if has_more {
        line = line
            .role("button")
            .label(entry.message.clone())
            .focusable(true)
            .expanded(open)
            .hover(k.c.hover)
            .on_press(move |s: &mut App| {
                if !s.logs.expanded.remove(&id) {
                    s.logs.expanded.insert(id);
                }
            });
    }

    let mut item = col()
        .w_full()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(line);
    if entry.level.is_error() {
        item = item.fill(k.c.danger.bg.alpha(0.35));
    }
    if open && has_more {
        item = item.child(details(s, k, entry));
    }

    item
}

fn details(s: &App, k: &Kit, entry: &Entry) -> El {
    let copy = entry.text();
    let mut shown = copy.clone();
    let mut frames = col().gap(2.0).items_start();
    if let Some(project) = s.active() {
        // Every line of a trace starts with it...
        let relative = |text: &str| {
            ['/', '\\']
                .into_iter()
                .fold(text.to_owned(), |text, separator| {
                    text.replace(&format!("{}{separator}", project.path), "")
                })
        };
        shown = relative(&shown);
        for (index, frame) in own_frames(&entry.frames).into_iter().take(6).enumerate() {
            let path = frame.path(Path::new(&project.path));
            let line = frame.line;
            frames = frames.child(
                Button::new(format!("{}:{line}", relative(&frame.file)))
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .leading_with(|color| rune::icon(&glyphs::FILE_CODE, 14.0).color(color))
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_in_editor(&path, line, tx))
                    .build(k)
                    .key(format!("frame-{index}"))
                    .help(format!("Open in {}", s.settings.editor.label())),
            );
        }
    }

    col()
        .key("details")
        .w_full()
        .pl(12.0)
        .pr(12.0)
        .pb(10.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_start()
                .child(frames)
                .child(
                    IconButton::new(&glyphs::COPY)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("Copy the entry")
                        .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(copy.clone()))
                        .build(k)
                        .key("copy-entry"),
                ),
        )
        .child(
            text(shown)
                .font(theme::CODE_SMALL)
                .color(k.c.text_muted)
                .w_full()
                .wrap_anywhere()
                .selectable(true),
        )
}

/// The frames in the project's own code, or all of them when there are none, without repeats.
fn own_frames(frames: &[Frame]) -> Vec<&Frame> {
    let is_own = |frame: &&Frame| {
        !frame
            .file
            .split(['/', '\\'])
            .any(|part| matches!(part, "vendor" | "registry" | "mod"))
    };
    let mut own: Vec<&Frame> = frames.iter().filter(is_own).collect();
    if own.is_empty() {
        own = frames.iter().collect();
    }
    let mut seen = HashSet::new();
    own.retain(|frame| seen.insert((&frame.file, frame.line)));

    own
}

fn dot(color: rune::Color) -> El {
    rune::el().size(6.0, 6.0).radius(3.0).fill(color)
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();

    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
impl Logs {
    pub fn shown(&self) -> usize {
        self.rows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "[2026-01-01 10:00:00] local.ERROR: Boom\n\
        [2026-01-01 10:00:01] local.ERROR: Boom\n\
        [2026-01-01 10:00:02] local.INFO: Fine\n\
        [2026-01-01 10:00:03] local.ERROR: Boom\n";

    fn logs() -> Logs {
        let mut logs = Logs::default();
        logs.apply(Update::Opened {
            path: "laravel.log".into(),
            recent: LOG.into(),
        });
        logs
    }

    fn shown(logs: &Logs) -> Vec<(&str, usize)> {
        logs.rows
            .iter()
            .map(|row| {
                (
                    logs.entries.entries()[row.index].message.as_str(),
                    row.repeats,
                )
            })
            .collect()
    }

    #[test]
    fn repeats_in_a_row_fold_into_one() {
        assert_eq!(shown(&logs()), [("Boom", 2), ("Fine", 1), ("Boom", 1)]);
    }

    #[test]
    fn filters_apply_before_repeats_fold() {
        let mut logs = logs();
        logs.levels.insert(Level::Error);
        logs.refresh();
        assert_eq!(shown(&logs), [("Boom", 3)]);

        logs.levels.clear();
        logs.window = Some(TimeWindow {
            from: "2026-01-01 10:00:01".into(),
            to: "2026-01-01 10:00:02".into(),
        });
        logs.refresh();
        assert_eq!(shown(&logs), [("Boom", 1), ("Fine", 1)]);
    }

    #[test]
    fn frames_in_the_projects_own_code_come_alone() {
        let frame = |file: &str, line| Frame {
            file: file.into(),
            line,
        };
        let vendor = frame("/app/vendor/laravel/framework/src/Kernel.php", 1);
        let own = frame("/app/app/Models/User.php", 9);

        assert_eq!(
            own_frames(&[vendor.clone(), own.clone(), own.clone()]),
            [&own]
        );
        assert_eq!(own_frames(std::slice::from_ref(&vendor)), [&vendor]);
    }

    #[test]
    fn only_appended_text_counts_as_new() {
        let mut logs = logs();
        assert_eq!(logs.apply(Update::Reset), None);
        assert!(logs.apply(Update::Text(LOG.into())).is_some());
        assert_eq!(logs.apply(Update::Missing), None);
        assert!(logs.rows.is_empty());
    }
}
