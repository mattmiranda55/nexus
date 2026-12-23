//! The queries a run made, and the shapes that repeat.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Badge, BadgeVariant, Callout, Kit, ScrollBar};

use crate::services::tinker::Query;
use crate::ui::theme;

/// A shape that runs more often than this is probably an N+1.
const REPEATS: usize = 3;
/// More would only slow the view down: by then the callout above has the answer.
const SHOWN: usize = 300;

/// The query without its literals, so that ones differing only by an id look the same.
pub fn shape(sql: &str) -> String {
    static LITERAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"'[^']*'|\$\d+|\b\d+\b").expect("a valid pattern"));
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("a valid pattern"));

    SPACE
        .replace_all(&LITERAL.replace_all(sql, "?"), " ")
        .trim()
        .to_owned()
}

/// Every query's shape, and the shapes that repeat too often, the worst first.
fn repeated(queries: &[Query]) -> (Vec<usize>, Vec<(String, usize)>) {
    let shapes: Vec<String> = queries.iter().map(|query| shape(&query.sql)).collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for shape in &shapes {
        *counts.entry(shape).or_default() += 1;
    }
    let mut suspects: Vec<(String, usize)> = counts
        .iter()
        .filter(|(_, count)| **count > REPEATS)
        .map(|(shape, count)| ((*shape).to_owned(), *count))
        .collect();
    suspects.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    (
        shapes.iter().map(|shape| counts[shape.as_str()]).collect(),
        suspects,
    )
}

pub fn view(k: &Kit, queries: &[Query]) -> El {
    let (counts, suspects) = repeated(queries);
    let total: f64 = queries.iter().filter_map(|query| query.time).sum();
    let mut list = col()
        .key("queries")
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .child(theme::muted(
            k,
            format!(
                "{} {} · {total:.2} ms in total",
                queries.len(),
                if queries.len() == 1 {
                    "query"
                } else {
                    "queries"
                }
            ),
        ));

    if !suspects.is_empty() {
        let shapes = suspects
            .iter()
            .take(5)
            .fold(col().gap(4.0), |shapes, (shape, count)| {
                shapes.child(
                    text(format!("{count}× {shape}"))
                        .font(theme::CODE_SMALL)
                        .color(k.c.text_base)
                        .wrap(),
                )
            });
        list = list.child(
            Callout::warning()
                .title("Possible N+1")
                .description(
                    "The same query ran many times. Eager loading may replace them with one.",
                )
                .child(shapes)
                .build(k)
                .key("n-plus-one"),
        );
    }

    for (index, (query, count)) in queries.iter().zip(counts).take(SHOWN).enumerate() {
        let mut facts = row().gap(8.0).center_y();
        if let Some(time) = query.time {
            facts = facts.child(theme::muted(k, format!("{time:.2} ms")));
        }
        if count > 1 {
            let variant = if count > REPEATS {
                BadgeVariant::Warning
            } else {
                BadgeVariant::Subtle
            };
            facts = facts.child(Badge::new(format!("×{count}")).variant(variant).build(k));
        }
        let mut item = col()
            .key(format!("query-{index}"))
            .w_full()
            .gap(4.0)
            .pb(10.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
            .child(
                text(query.sql.clone())
                    .font(theme::CODE_SMALL)
                    .color(k.c.text_base)
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            );
        if !query.bindings.is_empty() {
            let bindings: Vec<String> = query.bindings.iter().map(ToString::to_string).collect();
            item = item.child(
                text(format!("with {}", bindings.join(", ")))
                    .font(theme::CODE_SMALL)
                    .color(k.c.text_faint)
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        list = list.child(item.child(facts));
    }
    if queries.len() > SHOWN {
        list = list.child(theme::muted(k, format!("The first {SHOWN} are shown.")));
    }

    col()
        .key("queries-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list)
        .scroll_bar(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(sql: &str) -> Query {
        Query {
            sql: sql.into(),
            bindings: Vec::new(),
            time: Some(1.0),
        }
    }

    #[test]
    fn literals_and_spacing_dont_change_a_shape() {
        assert_eq!(
            shape("select *\n from users  where id = 42 and name = 'O 1'"),
            "select * from users where id = ? and name = ?"
        );
        assert_eq!(
            shape("select * from t where a = $1"),
            "select * from t where a = ?"
        );
        assert_eq!(shape("select * from table2"), "select * from table2");
    }

    #[test]
    fn a_shape_is_suspect_after_three() {
        let queries: Vec<Query> = (0..4)
            .map(|id| query(&format!("select * from posts where user_id = {id}")))
            .chain([query("select * from users")])
            .collect();
        let (counts, suspects) = repeated(&queries);

        assert_eq!(counts, [4, 4, 4, 4, 1]);
        assert_eq!(
            suspects,
            [("select * from posts where user_id = ?".to_owned(), 4)]
        );
        assert!(repeated(&queries[1..]).1.is_empty());
    }
}
