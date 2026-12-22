//! Go: Laravel for Go has no tinker, so the snippet becomes the body of a `main` package that
//! creates the project's application.
//!
//! That package has to be inside the project's module to see its packages, `internal` ones
//! included. Go's `-overlay` puts it there for the compiler alone, so nothing is written to the
//! project.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::{Output, RUN_LIMIT, Stage, compiled_output, process};
use crate::services::tools;

const REWRITER: &str = include_str!("../../../resources/tinker/rewrite.go");
const RUNNER: &str = include_str!("../../../resources/tinker/runner.go");
/// The folder the package seems to be in.
const PACKAGE: &str = "nexus_tinker";
/// The compiler's complaint when the last expression is a call that returns nothing.
const NO_VALUE: &str = "used as value";

pub(super) async fn run(
    project: &Path,
    code: &str,
    progress: &(impl Fn(Stage) + Send + Sync),
) -> Output {
    let Some(go) = tools::find("go") else {
        return Output::failed(
            "Couldn't find go. Install it from https://go.dev/dl to run code in a Go project.",
        );
    };

    progress(Stage::Building("Compiling".into()));
    let snippet = Snippet {
        go,
        project,
        code,
        directory: laravel::config().app.storage_path("tinker").join("go"),
    };
    let built = match snippet.build(false).await {
        Err(output) if output.raw.contains(NO_VALUE) => snippet.build(true).await,
        built => built,
    };

    match built {
        Ok(program) => {
            progress(Stage::Running);
            match process(&program, project).timeout(RUN_LIMIT).run().await {
                Ok(done) => compiled_output(&done.stdout, &done.stderr),
                Err(error) => Output::failed(error),
            }
        }
        Err(output) => output,
    }
}

struct Snippet<'a> {
    go: PathBuf,
    project: &'a Path,
    code: &'a str,
    directory: PathBuf,
}

impl Snippet<'_> {
    /// Compiles the snippet and returns the program.
    async fn build(&self, no_value: bool) -> Result<PathBuf, Output> {
        let failed = |message: String| Output {
            raw: message,
            envelope: None,
        };
        let module =
            module(self.project).ok_or_else(|| failed("go.mod doesn't name a module".into()))?;
        let file = |name: &str| self.directory.join(name);
        std::fs::create_dir_all(&self.directory)
            .and_then(|()| std::fs::write(file("rewrite.go"), REWRITER))
            .and_then(|()| std::fs::write(file("runner.txt"), RUNNER))
            .map_err(Output::failed)?;

        let rewritten = process(&self.go, self.project)
            .arg("run")
            .arg(file("rewrite.go"))
            .arg(file("runner.txt"))
            .arg(format!("{module}/bootstrap"))
            .args(no_value.then_some("-no-value"))
            .input(self.code)
            .run()
            .await
            .map_err(Output::failed)?;
        if !rewritten.ok {
            return Err(failed(
                rewritten
                    .stderr
                    .trim_end()
                    .trim_end_matches("exit status 1")
                    .trim_end()
                    .to_owned(),
            ));
        }

        let source = self.project.join(PACKAGE).join("main.go");
        let overlay = serde_json::json!({ "Replace": { source.to_string_lossy(): file("main.txt").to_string_lossy() } });
        std::fs::write(file("main.txt"), &rewritten.stdout)
            .and_then(|()| std::fs::write(file("overlay.json"), overlay.to_string()))
            .map_err(Output::failed)?;

        let program = file(&format!("tinker{}", std::env::consts::EXE_SUFFIX));
        let built = process(&self.go, self.project)
            .args(["build", "-buildvcs=false", "-overlay"])
            .arg(file("overlay.json"))
            .arg("-o")
            .arg(&program)
            .arg(format!("./{PACKAGE}"))
            .run()
            .await
            .map_err(Output::failed)?;
        if !built.ok {
            return Err(failed(errors(&built.stderr)));
        }

        Ok(program)
    }
}

fn module(project: &Path) -> Option<String> {
    let text = std::fs::read_to_string(project.join("go.mod")).ok()?;

    text.lines()
        .find_map(|line| line.trim().strip_prefix("module "))
        .map(|name| {
            name.split("//")
                .next()
                .unwrap_or(name)
                .trim()
                .trim_matches('"')
                .to_owned()
        })
}

/// The compiler's errors, without the names of files that aren't there.
fn errors(stderr: &str) -> String {
    static SNIPPET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^.*[/\\](tinker:\d+)").expect("valid"));

    stderr
        .lines()
        .filter(|line| !(line.starts_with("# ") && line.ends_with(PACKAGE)))
        .map(|line| SNIPPET.replace(line, "$1"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_is_read_from_go_mod() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("go.mod"),
            "// shop\nmodule example.com/shop // it\n\ngo 1.27\n",
        )
        .unwrap();

        assert_eq!(module(dir.path()).as_deref(), Some("example.com/shop"));
    }

    #[test]
    fn errors_point_at_the_snippet() {
        assert_eq!(
            errors("# app/nexus_tinker\n../data/tinker/go/tinker:2: undefined: x\n"),
            "tinker:2: undefined: x"
        );
        assert_eq!(
            errors(r"C:\data\tinker:2: undefined: x"),
            "tinker:2: undefined: x"
        );
    }
}
