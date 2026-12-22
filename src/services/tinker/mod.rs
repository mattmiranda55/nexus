//! Runs a snippet of code inside a project's own Laravel application.

mod envelope;
mod go;
mod php;
mod rust;

use std::path::Path;
use std::time::{Duration, Instant};

pub use envelope::{Entry as NodeEntry, Envelope, Kind, Node, Query, Table};

use super::logs::{self, Mark};
use super::process::Process;
use super::tools;
use crate::models::{Language, Project, Run, Setting};

/// How long the user's code may take. Compiling a Rust or Go project first doesn't count.
const RUN_LIMIT: Duration = Duration::from_secs(60);
const START: &str = "__NEXUS_OUT_START__";
const END: &str = "__NEXUS_OUT_END__";

/// What a run is doing, for the window to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Compiling, with the compiler's latest line.
    Building(String),
    Running,
}

/// What a run left behind.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// Whether the code ran to its end.
    pub ok: bool,
    /// What it printed, then its value as text.
    pub raw: String,
    /// The value, when there was one to look at.
    pub envelope: Option<Envelope>,
    /// The whole run, the project's boot included.
    pub elapsed: Duration,
    /// What the project logged meanwhile.
    pub logs: Vec<logs::Entry>,
}

/// What a language's runner returns.
#[derive(Debug)]
struct Output {
    raw: String,
    envelope: Option<Envelope>,
}

impl Output {
    fn failed(message: impl std::fmt::Display) -> Self {
        Self {
            raw: error_text(message),
            envelope: None,
        }
    }
}

fn error_text(message: impl std::fmt::Display) -> String {
    format!("Error: {message}")
}

/// The code a project's editor starts with.
pub fn starter(language: Language) -> &'static str {
    match language {
        Language::Php => "// Explore your app. Cmd/Ctrl+Enter runs it.\nUser::count();",
        Language::Rust => {
            "// Explore your app. Cmd/Ctrl+Enter runs it.\nUser::query().count().await?"
        }
        Language::Go => {
            "// Explore your app. Cmd/Ctrl+Enter runs it.\nmodel.Query[models.User]().Count(ctx)"
        }
    }
}

/// Runs `code` in the project and records it in the history.
pub async fn run(
    project: &Project,
    code: &str,
    progress: impl Fn(Stage) + Send + Sync + 'static,
) -> laravel::Result<Outcome> {
    let directory = Path::new(&project.path);
    let mark = Mark::now(directory);
    let started = Instant::now();

    let output = if super::projects::detect(directory) == Some(project.language) {
        match project.language {
            Language::Php => {
                progress(Stage::Running);
                php::run(
                    directory,
                    code,
                    Setting::current().await?.php_path.as_deref(),
                )
                .await
            }
            Language::Rust => rust::run(directory, code, &progress).await,
            Language::Go => go::run(directory, code, &progress).await,
        }
    } else {
        Output::failed(format_args!(
            "{} is no longer a Laravel project for {}",
            project.path,
            project.language.label()
        ))
    };

    let outcome = Outcome {
        ok: output.envelope.is_some(),
        raw: output.raw,
        envelope: output.envelope,
        elapsed: started.elapsed(),
        logs: mark.entries_since(directory),
    };
    record(project.id, code, outcome.ok, outcome.elapsed).await?;

    Ok(outcome)
}

/// Records a run, including one that was stopped and so never returned an outcome.
pub async fn record(
    project_id: i64,
    code: &str,
    ok: bool,
    elapsed: Duration,
) -> laravel::Result<()> {
    Run::record(
        project_id,
        code.to_owned(),
        ok,
        i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX),
    )
    .await
}

/// A process in the project's directory, with an environment that's the project's own.
fn process<'a>(program: &Path, directory: &Path) -> Process<'a> {
    let process = Process::new(program, directory).without_env(tools::foreign_variables());

    match tools::path_variable() {
        Some(path) => process.env("PATH", path),
        None => process,
    }
}

/// Splits what a run printed into the payload between the markers and everything else.
fn split_payload(output: &str) -> (Option<&str>, String) {
    // The start is printed before any payload, so the first is ours. The end may also be part of
    // the data, so the last is...
    let Some(start) = output.find(START) else {
        return (None, output.to_owned());
    };
    let after = start + START.len();
    match output.rfind(END).filter(|end| *end >= after) {
        Some(end) => (
            Some(&output[after..end]),
            format!("{}{}", &output[..start], &output[end + END.len()..]),
        ),
        // Cut short, so nothing after the start is the user's...
        None => (None, output[..start].to_owned()),
    }
}

/// What a compiled snippet reports (`resources/tinker/runner.rs` and `runner.go`).
#[derive(serde::Deserialize)]
struct Report {
    #[serde(rename = "type")]
    type_name: String,
    /// Absent when the value can't be turned into JSON, which isn't the same as a `null`.
    #[serde(default, deserialize_with = "present")]
    json: Option<serde_json::Value>,
    #[serde(default)]
    debug: String,
    #[serde(default)]
    queries: Vec<Query>,
    ms: f64,
}

fn present<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde::Deserialize::deserialize(value).map(Some)
}

/// The output of a compiled snippet: its report, and what it printed itself.
fn compiled_output(stdout: &str, stderr: &str) -> Output {
    let (payload, printed) = split_payload(stdout);
    let report: Option<Report> = payload.and_then(|payload| serde_json::from_str(payload).ok());

    let mut parts = vec![printed.trim_matches(['\r', '\n']).to_owned()];
    if let Some(report) = &report {
        parts.push(report.debug.trim_end().to_owned());
    }
    parts.push(stderr.trim_end().to_owned());
    parts.retain(|part| !part.is_empty());

    Output {
        raw: parts.join("\n"),
        envelope: report.map(|report| {
            Envelope::from_json(
                &report.type_name,
                report.json,
                &report.debug,
                report.queries,
                report.ms,
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_payload_is_cut_out_of_the_output() {
        let output = format!("a{START}{{\"x\":\"{END}\"}}{END}b");

        let (payload, rest) = split_payload(&output);

        assert_eq!(payload, Some(format!("{{\"x\":\"{END}\"}}").as_str()));
        assert_eq!(rest, "ab");
    }

    #[test]
    fn a_payload_cut_short_is_dropped() {
        assert_eq!(
            split_payload(&format!("a\n{START}{{\"x\"")),
            (None, "a\n".to_owned())
        );
        assert_eq!(split_payload("plain"), (None, "plain".to_owned()));
    }

    #[test]
    fn a_compiled_snippets_text_is_what_it_printed_then_its_value_then_its_log() {
        let stdout = format!(
            "hello\n{START}{{\"type\":\"i64\",\"json\":3,\"debug\":\"3\",\"ms\":1.5,\"queries\":[{{\"sql\":\"select 1\",\"time\":0.2}}]}}{END}\n"
        );

        let output = compiled_output(&stdout, "INFO app: hi\n");

        assert_eq!(output.raw, "hello\n3\nINFO app: hi");
        let envelope = output.envelope.unwrap();
        assert_eq!(
            (envelope.meta.type_name.as_str(), envelope.queries.len()),
            ("i64", 1)
        );
    }
}
