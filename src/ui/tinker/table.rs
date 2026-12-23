//! Rows of records, to filter, sort and export.

use std::borrow::Cow;
use std::cmp::Ordering;

use rune::{El, TextEdit, Tx, col, row, spacer};
use rune_kit::{
    Button, ButtonVariant, Cell, ControlSize, Kit, SortDir, Table, TableColumn, TableState,
    TextInput, glyphs, natural_cmp,
};
use serde_json::Value;

use crate::services::tinker;
use crate::ui::{App, theme};

pub struct Grid {
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
    /// How many rows the value had. The table may hold fewer.
    count: usize,
    /// The rows on screen, in order.
    order: Vec<usize>,
    filter: TextEdit,
    state: TableState,
}

impl Grid {
    pub fn new(table: tinker::Table) -> Self {
        Self {
            order: (0..table.rows.len()).collect(),
            columns: table.columns,
            rows: table.rows,
            count: table.count,
            filter: TextEdit::new(""),
            state: TableState::new().multi_select(true),
        }
    }

    fn arrange(&mut self) {
        let needle = self.filter.text.trim().to_lowercase();
        self.order = (0..self.rows.len())
            .filter(|row| {
                needle.is_empty()
                    || self.rows[*row]
                        .iter()
                        .any(|cell| cell_text(cell).to_lowercase().contains(&needle))
            })
            .collect();

        let sort = self
            .state
            .sort()
            .and_then(|(id, dir)| Some((id.parse::<usize>().ok()?, dir)));
        if let Some((column, dir)) = sort {
            let rows = &self.rows;
            self.order
                .sort_by(|a, b| compare(&rows[*a][column], &rows[*b][column], dir));
        }
    }

    fn shown(&self) -> impl Iterator<Item = &Vec<Value>> {
        self.order.iter().map(|row| &self.rows[*row])
    }

    fn csv(&self) -> String {
        let line = |cells: Vec<String>| cells.join(",") + "\r\n";
        let mut csv = line(self.columns.iter().map(|name| csv_cell(name)).collect());
        for row in self.shown() {
            csv.push_str(&line(
                row.iter().map(|cell| csv_cell(&cell_text(cell))).collect(),
            ));
        }

        csv
    }

    fn json(&self) -> String {
        let records: Vec<Value> = self
            .shown()
            .map(|row| {
                Value::Object(
                    self.columns
                        .iter()
                        .cloned()
                        .zip(row.iter().cloned())
                        .collect(),
                )
            })
            .collect();

        serde_json::to_string_pretty(&records).unwrap_or_default()
    }
}

/// Nulls go last whichever way the column is sorted.
fn compare(a: &Value, b: &Value, dir: SortDir) -> Ordering {
    match (a.is_null(), b.is_null()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let order = match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        _ => natural_cmp(&cell_text(a), &cell_text(b)),
    };

    dir.apply(order)
}

fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn csv_cell(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

fn grid(s: &App) -> Option<&Grid> {
    s.tinker()?.result.as_ref()?.table.as_ref()
}

fn grid_mut(s: &mut App) -> Option<&mut Grid> {
    s.tinker_mut()?.result.as_mut()?.table.as_mut()
}

pub fn view(s: &App, k: &Kit, table: &Grid) -> El {
    let kit = k.clone();
    let mut grid_view = Table::new_opt(
        |s: &App| grid(s).map(|grid| &grid.state),
        |s: &mut App| grid_mut(s).map(|grid| &mut grid.state),
        |s: &App| grid(s).map_or(0, |grid| grid.order.len()),
        |s: &App, i| {
            Cow::Owned(grid(s).map_or_else(String::new, |grid| format!("row-{}", grid.order[i])))
        },
    )
    .name("Result")
    .cell(move |s: &App, i, id| {
        let value = grid(s)
            .zip(id.parse::<usize>().ok())
            .and_then(|(grid, column)| grid.rows.get(*grid.order.get(i)?)?.get(column));
        match value {
            None | Some(Value::Null) => Cell::text("null").mono().color(kit.c.text_faint),
            Some(value) => {
                // A cell is one line, and a long text would only be measured to be cut off...
                let text: String = cell_text(value).chars().take(300).collect();
                Cell::text(text.replace(['\n', '\r'], " ")).mono()
            }
        }
    })
    .on_sort(|s: &mut App, _, _, _| {
        if let Some(grid) = grid_mut(s) {
            grid.arrange();
        }
    })
    .scroll_wide(true)
    .scroll_bar(true);
    for (index, name) in table.columns.iter().enumerate() {
        grid_view = grid_view.column(
            TableColumn::new(index.to_string(), name.clone())
                .width(column_width(table, index))
                .min(60.0)
                .max(900.0)
                .sortable(),
        );
    }

    let mut filter = TextInput::new(&table.filter)
        .width(None)
        .placeholder("Filter rows")
        .leading_icon(&glyphs::SEARCH)
        .on_edit_opt(|s: &mut App| grid_mut(s).map(|grid| &mut grid.filter))
        .on_change(|s: &mut App, _| {
            if let Some(grid) = grid_mut(s) {
                grid.arrange();
            }
        });
    if !table.filter.text.is_empty() {
        filter = filter.clear_button();
    }
    let filter = filter.build(k).key("filter-rows");
    let count = match (table.order.len(), table.rows.len(), table.count) {
        (shown, held, _) if shown < held => format!("{shown} of {held} rows"),
        (shown, _, all) if shown < all => format!("The first {shown} of {all} rows"),
        (1, ..) => "1 row".to_owned(),
        (shown, ..) => format!("{shown} rows"),
    };
    let export = |label: &str, extension: &'static str, write: fn(&Grid) -> String| {
        Button::new(label)
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut App, tx: &mut Tx| {
                if let Some(text) = grid(s).map(write) {
                    s.save_as(format!("nexus-result.{extension}"), text.into_bytes(), tx);
                }
            })
            .build(k)
            .key(format!("export-{extension}"))
    };
    let bar = row()
        .key("table-bar")
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .child(col().w(200.0).child(filter))
        .child(theme::muted(k, count))
        .child(spacer())
        .child(export("Export CSV", "csv", Grid::csv))
        .child(export("Export JSON", "json", Grid::json));

    col()
        .key("table-view")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(bar)
        .child(grid_view.build(s, k).grow(1.0).min_h(0.0))
}

/// Wide enough for the header and most of the first rows' values.
fn column_width(table: &Grid, column: usize) -> f32 {
    let widest = table
        .rows
        .iter()
        .take(30)
        .map(|row| cell_text(&row[column]).chars().take(40).count())
        .chain([table.columns[column].chars().count() + 2])
        .max()
        .unwrap_or(0);

    (widest as f32 * 7.5 + 24.0).clamp(70.0, 320.0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn grid() -> Grid {
        Grid::new(tinker::Table {
            columns: vec!["id".into(), "name".into()],
            rows: vec![
                vec![json!(10), json!("Ada \"L\"")],
                vec![json!(9), json!(null)],
                vec![json!(2), json!("item 10")],
                vec![json!(1), json!("item 9, new")],
            ],
            count: 4,
        })
    }

    fn sorted(column: &str, dir: SortDir) -> Vec<usize> {
        let mut grid = grid();
        grid.state.set_sort(column, dir);
        grid.arrange();

        grid.order
    }

    #[test]
    fn numbers_sort_as_numbers() {
        assert_eq!(sorted("0", SortDir::Ascending), [3, 2, 1, 0]);
        assert_eq!(sorted("0", SortDir::Descending), [0, 1, 2, 3]);
    }

    #[test]
    fn nulls_go_last_both_ways() {
        assert_eq!(sorted("1", SortDir::Ascending), [0, 3, 2, 1]);
        assert_eq!(sorted("1", SortDir::Descending), [2, 3, 0, 1]);
    }

    #[test]
    fn exports_hold_what_the_filter_left() {
        let mut grid = grid();
        grid.filter = TextEdit::new("ITEM");
        grid.arrange();

        assert_eq!(grid.csv(), "id,name\r\n2,item 10\r\n1,\"item 9, new\"\r\n");
        assert_eq!(
            serde_json::from_str::<Value>(&grid.json()).unwrap(),
            json!([{"id": 2, "name": "item 10"}, {"id": 1, "name": "item 9, new"}])
        );
    }

    #[test]
    fn quotes_double_in_csv() {
        assert_eq!(csv_cell("Ada \"L\""), "\"Ada \"\"L\"\"\"");
        assert_eq!(csv_cell("plain"), "plain");
    }
}
