use laravel::time::Timestamp;
use laravel::time::tz::TimeZone;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    ScrollBar, glyphs,
};

use super::{App, Dialog, Tab, theme};
use crate::models::Run;

/// The runs of the project whose history is open.
#[derive(Default)]
pub struct History {
    runs: Vec<Run>,
    loaded: bool,
}

impl App {
    pub fn open_history(&mut self) {
        let Some(id) = self.settings.active_project_id else {
            return;
        };
        self.dialog = Some(Dialog::History);
        self.history = History::default();
        self.bridge
            .latest("history", Run::history(id), |s, runs| match runs {
                Ok(runs) => s.history = History { runs, loaded: true },
                Err(error) => s.fail("The history didn't load", error),
            });
    }

    fn clear_history(&mut self) {
        let Some(id) = self.settings.active_project_id else {
            return;
        };
        self.bridge
            .latest("history", Run::clear(id), |s, cleared| match cleared {
                Ok(()) => s.history.runs.clear(),
                Err(error) => s.fail("The history wasn't cleared", error),
            });
    }

    fn reuse_run(&mut self, id: i64) {
        let run = self.history.runs.iter().find(|run| run.id == id);
        if let Some(code) = run.map(|run| run.code.clone()) {
            self.use_code(&code);
            self.tab = Tab::Tinker;
            self.dialog = None;
        }
    }
}

pub fn view(s: &App, k: &Kit, layer: &mut Vec<El>) {
    let runs = &s.history.runs;
    let body = if runs.is_empty() && s.history.loaded {
        col().w_full().h(220.0).child(theme::blank(
            k,
            &glyphs::CLOCK,
            "No runs yet",
            "The last 100 runs of each project are kept here.",
            [],
        ))
    } else {
        col()
            .key("history-list")
            .w_full()
            .h(420.0)
            .scroll(ScrollSpec::default())
            .child(runs.iter().fold(col().w_full().gap(2.0), |list, run| {
                list.child(run_row(k, run))
            }))
            .scroll_bar(k)
    };
    let mut footer = row().w_full().gap(8.0);
    if !runs.is_empty() {
        footer = footer.child(
            Button::new("Clear history")
                .variant(ButtonVariant::GhostMuted)
                .on_press(App::clear_history)
                .build(k)
                .key("clear-history"),
        );
    }
    let footer = footer.child(spacer()).child(
        Button::new("Close")
            .on_press(|s: &mut App| s.dialog = None)
            .build(k)
            .key("close-history"),
    );

    rune_kit::Dialog::new("history-dialog", "Run history")
        .open(true)
        .width(640.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut App| s.dialog = None)
        .build(k, layer);
}

fn run_row(k: &Kit, run: &Run) -> El {
    let id = run.id;
    let code = run.code.clone();
    let (status, variant) = if run.ok {
        ("OK", BadgeVariant::Success)
    } else {
        ("Failed", BadgeVariant::Danger)
    };

    row()
        .key(format!("run-{id}"))
        .w_full()
        .gap(4.0)
        .center_y()
        .child(
            row()
                .key("reuse")
                .grow(1.0)
                .min_w(0.0)
                .h(34.0)
                .px(8.0)
                .gap(10.0)
                .radius(k.radius.sm)
                .center_y()
                .role("button")
                .label(format!("Put this in the editor: {}", preview(&run.code)))
                .focusable(true)
                .hover(k.c.hover)
                .on_press(move |s: &mut App| s.reuse_run(id))
                .child(
                    col()
                        .w(52.0)
                        .items_start()
                        .child(Badge::new(status).variant(variant).build(k)),
                )
                .child(
                    text(preview(&run.code))
                        .font(theme::CODE_SMALL)
                        .color(k.c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(theme::muted(k, format!("{} ms", run.duration_ms)))
                .child(theme::muted(k, when(run.created_at))),
        )
        .child(
            IconButton::new(&glyphs::COPY)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Copy the code")
                .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(code.clone()))
                .build(k)
                .key("copy-run"),
        )
}

/// The time today, or the day before that, where the user is.
pub fn when(at: Timestamp) -> String {
    let zone = TimeZone::system();
    let (then, now) = (
        at.to_zoned_datetime(zone.clone()),
        Timestamp::now().to_zoned_datetime(zone),
    );
    let format = if then.date() == now.date() {
        "%H:%M"
    } else if then.year() == now.year() {
        "%-d %b, %H:%M"
    } else {
        "%-d %b %Y"
    };

    then.strftime(format).to_string()
}

/// The first line that says something: not blank, and not a comment.
fn preview(code: &str) -> String {
    const LONGEST: usize = 80;

    let lines = || {
        code.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && *line != "<?php")
    };
    let line = lines()
        .find(|line| {
            !["//", "/*", "*", "# "]
                .iter()
                .any(|mark| line.starts_with(mark))
        })
        .or_else(|| lines().next())
        .unwrap_or_default();

    if line.chars().count() > LONGEST {
        line.chars().take(LONGEST - 1).chain(['…']).collect()
    } else {
        line.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_skip_blank_lines_and_comments() {
        assert_eq!(
            preview("\n// Count them\nUser::count();\nx"),
            "User::count();"
        );
        assert_eq!(preview("<?php\n/* a\n * b\n */\n$a = 1;"), "$a = 1;");
        assert_eq!(preview("// only a comment"), "// only a comment");
        assert_eq!(preview(""), "");
    }

    #[test]
    fn long_previews_are_cut_between_characters() {
        let cut = preview(&"é".repeat(200));
        assert_eq!(cut.chars().count(), 80);
        assert!(cut.ends_with('…'));
    }
}
