//! What a run returned.

use std::time::Duration;

use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, CodeView, ControlSize, IconButton,
    IconButtonVariant, Kit, ScrollBar, SegmentedControl, Tree, TreeItem, TreeModel, TreeStyle,
    glyphs,
};
use serde_json::Value;

use super::table::Grid;
use super::{Tinker, sql, table};
use crate::services::logs::TimeWindow;
use crate::services::tinker::Outcome;
use crate::services::tinker::{Kind, Node, Query};
use crate::ui::{App, icons, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Table,
    Tree,
    Sql,
    Raw,
}

impl View {
    fn label(self) -> &'static str {
        match self {
            Self::Table => "Table",
            Self::Tree => "Tree",
            Self::Sql => "SQL",
            Self::Raw => "Raw",
        }
    }
}

/// An outcome, laid out for the views.
pub struct Shown {
    state: State,
    raw: String,
    type_name: Option<String>,
    timing: String,
    pub table: Option<Grid>,
    tree: Option<TreeModel<Leaf>>,
    queries: Vec<Query>,
    logged: usize,
    log_window: Option<TimeWindow>,
    view: View,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Finished,
    Failed,
    Stopped,
}

/// One line of the tree.
struct Leaf {
    key: Option<String>,
    value: String,
    kind: Kind,
    /// The whole text of a string that its line cuts short.
    full: Option<String>,
}

impl Shown {
    pub fn new(outcome: Outcome, preferred: Option<View>) -> Self {
        let mut shown = Self {
            state: if outcome.ok {
                State::Finished
            } else {
                State::Failed
            },
            type_name: None,
            timing: duration(outcome.elapsed),
            table: None,
            tree: None,
            queries: Vec::new(),
            logged: outcome.logs.len(),
            log_window: TimeWindow::of(&outcome.logs),
            view: View::Raw,
            raw: outcome.raw,
        };
        if let Some(envelope) = outcome.envelope {
            if let Some(ms) = envelope.timing.ms {
                shown.timing = format!(
                    "{} · {} in total",
                    milliseconds(ms),
                    duration(outcome.elapsed)
                );
            }
            // What the code printed is only in the raw output...
            let nothing_returned = envelope.root.kind == Kind::Null && !shown.raw.trim().is_empty();
            shown.type_name = Some(envelope.meta.type_name);
            shown.queries = envelope.queries;
            shown.table = envelope.table.map(Grid::new);
            shown.tree = Some(tree(&envelope.root));
            shown.view = match shown.table {
                Some(_) => View::Table,
                None if nothing_returned => View::Raw,
                None => View::Tree,
            };
        }
        if let Some(view) = preferred.filter(|view| shown.views().contains(view)) {
            shown.view = view;
        }

        shown
    }

    pub fn stopped(elapsed: Duration) -> Self {
        Self {
            state: State::Stopped,
            raw: "Run stopped.".into(),
            type_name: None,
            timing: duration(elapsed),
            table: None,
            tree: None,
            queries: Vec::new(),
            logged: 0,
            log_window: None,
            view: View::Raw,
        }
    }

    fn views(&self) -> Vec<View> {
        [
            (View::Table, self.table.is_some()),
            (View::Tree, self.tree.is_some()),
            (View::Sql, !self.queries.is_empty()),
            (View::Raw, true),
        ]
        .into_iter()
        .filter_map(|(view, there)| there.then_some(view))
        .collect()
    }
}

fn tree(root: &Node) -> TreeModel<Leaf> {
    let mut model = TreeModel::new().key("result-tree");
    grow(&mut model, None, "0".into(), None, root);
    model.set_expanded("0", true);

    model
}

fn grow(
    model: &mut TreeModel<Leaf>,
    parent: Option<&str>,
    id: String,
    key: Option<&str>,
    node: &Node,
) {
    model.insert(parent, id.clone(), leaf(key, node));
    for (index, entry) in node.entries.iter().enumerate() {
        grow(
            model,
            Some(&id),
            format!("{id}.{index}"),
            Some(&entry.key),
            &entry.node,
        );
    }
    if node.truncated && node.kind != Kind::String {
        let hidden = node.count.saturating_sub(node.entries.len());
        let rest = Leaf {
            key: None,
            value: if hidden > 0 {
                format!("… {hidden} more")
            } else {
                "…".into()
            },
            kind: Kind::Opaque,
            full: None,
        };
        model.insert(Some(&id), format!("{id}.rest"), rest);
    }
}

fn leaf(key: Option<&str>, node: &Node) -> Leaf {
    const LINE: usize = 160;

    let mut full = None;
    let value = match node.kind {
        Kind::Null => "null".to_owned(),
        Kind::Bool | Kind::Number => match &node.value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        },
        Kind::String => {
            let string = node.value.as_str().unwrap_or_default();
            let line = string.replace('\n', "⏎");
            if string.contains('\n') || node.truncated || line.chars().count() > LINE {
                full = Some(string.to_owned());
                let start: String = line.chars().take(LINE).collect();
                format!("\"{start}…\"")
            } else {
                format!("\"{line}\"")
            }
        }
        Kind::List | Kind::Assoc => format!("array({})", node.count),
        Kind::Collection => {
            format!(
                "{} ({})",
                node.class.as_deref().unwrap_or("Collection"),
                node.count
            )
        }
        Kind::Model | Kind::Object | Kind::Opaque => {
            let class = node.class.clone().unwrap_or_default();
            match node
                .preview
                .as_deref()
                .filter(|preview| !preview.is_empty())
            {
                Some(preview) if class.is_empty() => preview.to_owned(),
                Some(preview) => format!("{class} {preview}"),
                None => class,
            }
        }
    };

    Leaf {
        key: key.map(str::to_owned),
        value,
        kind: node.kind,
        full,
    }
}

fn duration(elapsed: Duration) -> String {
    milliseconds(elapsed.as_secs_f64() * 1000.0)
}

fn milliseconds(ms: f64) -> String {
    match ms {
        ms if ms < 10.0 => format!("{ms:.2} ms"),
        ms if ms < 1000.0 => format!("{ms:.0} ms"),
        ms => format!("{:.2} s", ms / 1000.0),
    }
}

pub fn view(s: &App, k: &Kit, tinker: &Tinker) -> El {
    let Some(shown) = &tinker.result else {
        return theme::blank(
            k,
            &icons::TERMINAL,
            "Run some code",
            "The value of the last line appears here, with the queries it made and what it logged.",
            [],
        );
    };

    let body = match shown.view {
        View::Table => shown.table.as_ref().map(|grid| table::view(s, k, grid)),
        View::Tree => shown.tree.as_ref().map(|tree| tree_view(s, k, tree)),
        View::Sql => Some(sql::view(k, &shown.queries)),
        View::Raw => None,
    }
    .unwrap_or_else(|| raw(k, shown));
    // The last result stays while the next one is on its way, but dimmed...
    let body = if tinker.running.is_some() {
        body.opacity(0.5)
    } else {
        body
    };

    let mut pane = col()
        .key("output-pane")
        .w_full()
        .h_full()
        .child(header(k, shown))
        .child(body);
    if shown.logged > 0 {
        pane = pane.child(logged(k, shown));
    }

    pane
}

fn header(k: &Kit, shown: &Shown) -> El {
    let views = shown.views();
    let labels: Vec<String> = views
        .iter()
        .map(|view| match view {
            View::Sql => format!("SQL {}", shown.queries.len()),
            view => view.label().to_owned(),
        })
        .collect();
    let selected = views.iter().position(|view| *view == shown.view);
    let tabs = SegmentedControl::new(&labels, selected)
        .key("output-views")
        .label("Result views")
        .as_tabs()
        .fit()
        .on_pick(move |s: &mut App, picked, _| {
            if let Some(tinker) = s.tinker_mut() {
                tinker.preferred = views.get(picked).copied();
                if let (Some(shown), Some(view)) = (&mut tinker.result, tinker.preferred) {
                    shown.view = view;
                }
            }
        })
        .build(k);

    let (status, variant) = match shown.state {
        State::Finished => ("Finished", BadgeVariant::Success),
        State::Failed => ("Failed", BadgeVariant::Danger),
        State::Stopped => ("Stopped", BadgeVariant::Subtle),
    };
    let mut bar = row()
        .key("output-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(tabs)
        .child(Badge::new(status).variant(variant).build(k).key("status"));
    if let Some(type_name) = &shown.type_name {
        bar = bar.child(
            text(type_name.clone())
                .key("type")
                .font(theme::CODE_SMALL)
                .color(k.c.text_muted)
                .shrink()
                .truncate(),
        );
    }

    bar.child(spacer())
        .child(theme::muted(k, shown.timing.clone()))
        .child(
            IconButton::new(&glyphs::COPY)
                .variant(IconButtonVariant::GhostMuted)
                .label("Copy the raw output")
                .on_press(|s: &mut App, tx: &mut Tx| {
                    if let Some(shown) = s.tinker().and_then(|tinker| tinker.result.as_ref()) {
                        tx.copy(shown.raw.clone());
                    }
                })
                .build(k)
                .key("copy-output"),
        )
}

fn raw(k: &Kit, shown: &Shown) -> El {
    if shown.raw.trim().is_empty() {
        return theme::blank(
            k,
            &icons::TERMINAL,
            "Nothing printed",
            "The code ran without printing anything.",
            [],
        );
    }

    CodeView::new(&shown.raw)
        .key("raw-output")
        .label("Raw output")
        .style(theme::CODE)
        .line_numbers(false)
        .selectable(true)
        .wrap(true)
        .plain()
        .scroll_bar(true)
        .build(k)
        .grow(1.0)
        .min_h(0.0)
}

fn result_tree(s: &App) -> Option<&TreeModel<Leaf>> {
    s.tinker()?.result.as_ref()?.tree.as_ref()
}

fn tree_view(s: &App, k: &Kit, model: &TreeModel<Leaf>) -> El {
    let kit = k.clone();
    let tree = Tree::new(
        |s: &App| result_tree(s).expect("the tree on screen has a model"),
        |s: &mut App| {
            s.tinker_mut()
                .and_then(|tinker| tinker.result.as_mut()?.tree.as_mut())
                .expect("the tree on screen has a model")
        },
        |leaf: &Leaf| leaf.key.as_deref().unwrap_or(&leaf.value),
    )
    .name("Result")
    .row(move |leaf, _| {
        let color = match leaf.kind {
            Kind::Null | Kind::Opaque => kit.c.text_faint,
            Kind::Bool | Kind::Number => kit.c.warning.fg,
            Kind::String => kit.c.success.fg,
            Kind::List | Kind::Assoc | Kind::Collection | Kind::Model | Kind::Object => {
                kit.c.info.fg
            }
        };
        let item = TreeItem::new(leaf.value.clone()).label_color(color);
        match &leaf.key {
            Some(key) => item.leading(
                text(format!("{key}:"))
                    .font(theme::CODE_SMALL)
                    .color(kit.c.text_base),
            ),
            None => item,
        }
    })
    .style(TreeStyle::from_kit(k).label(theme::CODE_SMALL, k.c.text_base, k.c.text_base))
    .scroll_bar(true)
    .build(s, k)
    .grow(1.0)
    .min_h(0.0);

    let mut view = col()
        .key("tree-view")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(tree);
    let full = model.cursor().and_then(|id| model.get(id)?.full.as_deref());
    if let Some(full) = full {
        view = view.child(
            col()
                .key("full-text")
                .w_full()
                .max_h(160.0)
                .scroll(ScrollSpec::default())
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
                .child(
                    text(full.to_owned())
                        .font(theme::CODE_SMALL)
                        .color(k.c.text_base)
                        .padding(12.0)
                        .w_full()
                        .wrap_anywhere()
                        .selectable(true),
                )
                .scroll_bar(k),
        );
    }

    view
}

fn logged(k: &Kit, shown: &Shown) -> El {
    let entries = if shown.logged == 1 {
        "entry"
    } else {
        "entries"
    };
    let window = shown.log_window.clone();

    row()
        .key("logged")
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(theme::muted(
            k,
            format!("{} log {entries} during this run", shown.logged),
        ))
        .child(
            Button::new("Show in Logs")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.show_run_logs(window.clone()))
                .build(k)
                .key("show-logs"),
        )
}
