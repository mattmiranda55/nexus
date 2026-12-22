//! Rust: Laravel for Rust has no tinker, so the snippet is compiled into a small program that
//! depends on the project's library and boots its application.
//!
//! The program lives in Nexus's data directory, not in the project, but builds with the project's
//! lock file, profiles, patches and `target` directory. That way only the snippet is compiled when
//! the project already is.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use proc_macro2::Span;
use serde::Deserialize;
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::{Block, Stmt};
use toml_edit::{DocumentMut, Item, Table, value};

use super::{Output, RUN_LIMIT, Stage, compiled_output, compiler_errors, process};
use crate::services::process::Failure;
use crate::services::tools;

const RUNNER: &str = include_str!("../../../resources/tinker/runner.rs");
const NAME: &str = "nexus-tinker";

pub(super) async fn run(project: &Path, code: &str, progress: &(impl Fn(Stage) + Send + Sync)) -> Output {
    progress(Stage::Building("Reading the project".into()));
    match build(project, code, progress).await {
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

async fn build(project: &Path, code: &str, progress: &(impl Fn(Stage) + Send + Sync)) -> Result<PathBuf, Output> {
    let cargo = tools::find("cargo")
        .ok_or_else(|| Output::failed("Couldn't find cargo. Install Rust from https://rustup.rs to run code in a Rust project."))?;
    let metadata = metadata(&cargo, project).await.map_err(Output::failed)?;
    let app = metadata
        .packages
        .iter()
        .find(|package| same_file(&package.manifest_path, &project.join("Cargo.toml")))
        .ok_or_else(|| Output::failed("Cargo doesn't list this folder as a package"))?;

    let scratch = scratch(project);
    let files = Files::new(app, &metadata.workspace_root, code).map_err(Output::failed)?;
    files.write(&scratch, &metadata.workspace_root).map_err(Output::failed)?;

    progress(Stage::Building("Compiling".into()));
    let done = process(&cargo, project)
        .args(["build", "--manifest-path"])
        .arg(scratch.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &metadata.target_directory)
        .env("CARGO_TERM_COLOR", "never")
        .on_stderr(progress_lines(progress))
        .run()
        .await
        .map_err(Output::failed)?;
    if !done.ok {
        let snippet = scratch.join("src").join("snippet.rs");
        let errors = compiler_errors(&done.stderr).replace(&*snippet.to_string_lossy(), "tinker");
        return Err(Output { raw: errors, envelope: None });
    }

    Ok(metadata.target_directory.join("debug").join(format!("{NAME}{}", std::env::consts::EXE_SUFFIX)))
}

fn progress_lines(progress: &(impl Fn(Stage) + Send + Sync)) -> impl Fn(&str) + Send + Sync {
    move |line: &str| {
        let line = line.trim();
        if ["Compiling", "Downloading", "Downloaded", "Updating", "Blocking", "Locking"]
            .iter()
            .any(|verb| line.starts_with(verb))
        {
            progress(Stage::Building(line.to_owned()));
        }
    }
}

/// One folder for each project, so switching between two doesn't make Cargo resolve again.
fn scratch(project: &Path) -> PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    project.hash(&mut hasher);

    laravel::config().app.storage_path("tinker").join(format!("rust-{:016x}", hasher.finish()))
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    target_directory: PathBuf,
    workspace_root: PathBuf,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    targets: Vec<Target>,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Target {
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    kind: Option<String>,
    source: Option<String>,
    path: Option<PathBuf>,
    features: Vec<String>,
}

async fn metadata(cargo: &Path, project: &Path) -> Result<Metadata, String> {
    let done = process(cargo, project)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .run()
        .await
        .map_err(|error: Failure| error.to_string())?;
    if !done.ok {
        return Err(done.stderr.trim().to_owned());
    }

    serde_json::from_str(&done.stdout).map_err(|error| format!("Couldn't read Cargo's metadata: {error}"))
}

struct Files {
    manifest: String,
    main: String,
    snippet: String,
}

impl Files {
    fn new(app: &Package, workspace: &Path, code: &str) -> Result<Self, String> {
        // Whatever the library is called, the dependency's name makes it `app` in the runner...
        if !app.targets.iter().any(|target| target.kind.iter().any(|kind| kind.ends_with("lib"))) {
            return Err("The project has no library, so there's no application to boot. New Laravel projects have a src/lib.rs.".into());
        }
        let laravel = app
            .dependencies
            .iter()
            .find(|dependency| dependency.name == "laravel-rust" && dependency.kind.is_none())
            .ok_or("The project doesn't depend on laravel-rust")?;
        let project = app.manifest_path.parent().ok_or("The project has no folder")?;
        let root = std::fs::read_to_string(workspace.join("Cargo.toml")).map_err(|error| error.to_string())?;

        Ok(Self {
            manifest: manifest(app, laravel, project, workspace, &root)?,
            main: main(
                project.join("src").join("models.rs").is_file() || project.join("src").join("models").join("mod.rs").is_file(),
                laravel.features.iter().any(|feature| feature.starts_with("database")),
            ),
            snippet: snippet(code),
        })
    }

    fn write(&self, scratch: &Path, workspace: &Path) -> Result<(), String> {
        let write = || {
            std::fs::create_dir_all(scratch.join("src"))?;
            write_if_changed(&scratch.join("Cargo.toml"), &self.manifest)?;
            write_if_changed(&scratch.join("src").join("main.rs"), &self.main)?;
            // The snippet always, so that running the same code twice runs it twice...
            std::fs::write(scratch.join("src").join("snippet.rs"), &self.snippet)?;
            // The project's versions, so nothing it already compiled is compiled again...
            let lock = workspace.join("Cargo.lock");
            if lock.is_file() {
                std::fs::copy(lock, scratch.join("Cargo.lock"))?;
            }
            std::io::Result::Ok(())
        };

        write().map_err(|error| format!("Couldn't prepare the snippet: {error}"))
    }
}

fn write_if_changed(path: &Path, contents: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|current| current == contents) {
        return Ok(());
    }

    std::fs::write(path, contents)
}

fn manifest(
    app: &Package,
    laravel: &Dependency,
    project: &Path,
    workspace: &Path,
    root: &str,
) -> Result<String, String> {
    let mut manifest = DocumentMut::new();
    let mut package = Table::new();
    package["name"] = value(NAME);
    package["version"] = value("0.0.0");
    package["edition"] = value("2024");
    package["publish"] = value(false);
    manifest["package"] = Item::Table(package);
    // Its own workspace: the data directory may be inside someone else's...
    manifest["workspace"] = Item::Table(Table::new());

    let mut dependencies = Table::new();
    let mut own = toml_edit::InlineTable::new();
    own.insert("package", app.name.as_str().into());
    own.insert("path", path_text(project).into());
    dependencies["app"] = value(own);
    dependencies["laravel-rust"] = value(laravel_dependency(laravel)?);
    // Any version: the copied lock file picks the ones the project already uses...
    for name in ["serde", "serde_json", "tokio"] {
        dependencies[name] = value("*");
    }
    manifest["dependencies"] = Item::Table(dependencies);

    // Only the root of a workspace has these...
    let root: DocumentMut = root.parse().map_err(|error| format!("Couldn't read Cargo.toml: {error}"))?;
    if let Some(profile) = root.get("profile") {
        manifest["profile"] = profile.clone();
    }
    if let Some(patch) = root.get("patch") {
        let mut patch = patch.clone();
        absolute_paths(&mut patch, workspace);
        manifest["patch"] = patch;
    }

    Ok(manifest.to_string())
}

/// The same laravel-rust as the project's, whatever it comes from.
fn laravel_dependency(laravel: &Dependency) -> Result<toml_edit::InlineTable, String> {
    let mut table = toml_edit::InlineTable::new();
    // The project's own dependency turns its features on for the whole build...
    table.insert("default-features", false.into());
    if let Some(path) = &laravel.path {
        table.insert("path", path_text(path).into());
    } else if let Some(git) = laravel.source.as_deref().and_then(|source| source.strip_prefix("git+")) {
        let git = git.split('#').next().unwrap_or(git);
        let (url, query) = git.split_once('?').unwrap_or((git, ""));
        table.insert("git", url.into());
        if let Some((key, reference)) = query.split_once('=') {
            if !["rev", "branch", "tag"].contains(&key) {
                return Err(format!("Couldn't tell which version of laravel-rust {git} is"));
            }
            table.insert(key, reference.replace("%2F", "/").into());
        }
    } else {
        table.insert("version", "*".into());
    }

    Ok(table)
}

/// Backslashes would be escapes in TOML's basic strings, and Cargo accepts forward ones anywhere.
fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy();

    if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() }
}

fn absolute_paths(item: &mut Item, base: &Path) {
    let Some(table) = item.as_table_like_mut() else { return };
    for (key, item) in table.iter_mut() {
        if key == "path" && let Some(path) = item.as_str() {
            *item = value(path_text(&base.join(path)));
        } else {
            absolute_paths(item, base);
        }
    }
}

fn main(models: bool, database: bool) -> String {
    let models = if models { "use app::models::*;" } else { "" };
    let queries = if database {
        "laravel::db::listen(|query| {\n                \
         let ms = query.elapsed.as_secs_f64() * 1000.0;\n                \
         nexus::QUERIES.lock().unwrap().push(serde_json::json!({ \"sql\": query.sql, \"time\": ms }));\n            \
         });"
    } else {
        ""
    };

    RUNNER.replace("/* MODELS */", models).replace("/* QUERIES */", queries)
}

/// The code as a block whose value is its last expression.
///
/// A last expression with a semicolon would make the value `()`, and leaving it out is easy to
/// forget in a console, so it's dropped. The braces share a line with the code, which keeps the
/// compiler's line numbers those of the editor.
fn snippet(code: &str) -> String {
    let mut code = code.trim_end().to_owned();
    if let Ok(statements) = Block::parse_within.parse_str(&code)
        && let Some(Stmt::Expr(_, Some(semicolon))) = statements.last()
        && let Some(offset) = byte_offset(&code, semicolon.span())
        && code[offset..].starts_with(';')
    {
        code.replace_range(offset..=offset, "");
    }

    let mut block = String::with_capacity(code.len() + 4);
    let _ = write!(block, "{{ {code}\n}}");
    block
}

fn byte_offset(code: &str, span: Span) -> Option<usize> {
    let start = span.start();
    let line_start: usize = code.split_inclusive('\n').take(start.line.checked_sub(1)?).map(str::len).sum();
    let line = code.get(line_start..)?;

    line.char_indices().nth(start.column).map(|(index, _)| line_start + index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_expression_loses_its_semicolon() {
        assert_eq!(snippet("let a = 1;\na + 1;"), "{ let a = 1;\na + 1\n}");
        assert_eq!(snippet("\"é;\".len(); // done;"), "{ \"é;\".len() // done;\n}");
        assert_eq!(snippet("User::query().count().await?"), "{ User::query().count().await?\n}");
    }

    #[test]
    fn statements_and_mistakes_are_left_for_the_compiler() {
        for code in ["let a = 1;", "let x = ;", "", "use std::fs;"] {
            assert_eq!(snippet(code), format!("{{ {code}\n}}"));
        }
    }

    fn dependency(source: Option<&str>, path: Option<&str>) -> Dependency {
        Dependency {
            name: "laravel-rust".into(),
            kind: None,
            source: source.map(Into::into),
            path: path.map(Into::into),
            features: vec!["database-sqlite".into()],
        }
    }

    #[test]
    fn the_manifest_follows_the_projects() {
        let app = Package {
            name: "shop".into(),
            manifest_path: "/shop/Cargo.toml".into(),
            targets: Vec::new(),
            dependencies: Vec::new(),
        };
        let root = "[profile.dev]\ndebug = 0\n[patch.crates-io]\nfoo = { path = \"../foo\" }\n[dependencies]\nx = \"1\"\n";

        let text = manifest(
            &app,
            &dependency(Some("registry+https://github.com/rust-lang/crates.io-index"), None),
            Path::new("/shop"),
            Path::new("/shop"),
            root,
        )
        .unwrap();

        let manifest: DocumentMut = text.parse().unwrap();
        assert_eq!(manifest["dependencies"]["app"]["path"].as_str(), Some("/shop"));
        assert_eq!(manifest["dependencies"]["laravel-rust"]["version"].as_str(), Some("*"));
        assert_eq!(manifest["profile"]["dev"]["debug"].as_integer(), Some(0));
        assert!(manifest["patch"]["crates-io"]["foo"]["path"].as_str().unwrap().ends_with("foo"));
        assert!(manifest["dependencies"].get("x").is_none());
    }

    #[test]
    fn laravel_comes_from_where_the_project_gets_it() {
        let git = dependency(Some("git+https://github.com/laravel/rust-framework?branch=a%2Fb#abc"), None);
        let table = laravel_dependency(&git).unwrap();
        assert_eq!(table.get("git").and_then(|url| url.as_str()), Some("https://github.com/laravel/rust-framework"));
        assert_eq!(table.get("branch").and_then(|branch| branch.as_str()), Some("a/b"));

        let local = laravel_dependency(&dependency(None, Some("/src/laravel"))).unwrap();
        assert_eq!(local.get("path").and_then(|path| path.as_str()), Some("/src/laravel"));
    }
}
