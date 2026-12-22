//! Runs code in real Laravel apps. Each test needs one, so they only run when asked to:
//!
//!     NEXUS_TEST_PHP_APP=/path/to/app cargo test --test tinker -- --ignored php

use std::path::Path;
use std::sync::{Arc, Mutex};

use app::models::{Project, Run};
use app::services::projects;
use app::services::tinker::{self, Outcome, Stage};
use app::testing::app;

async fn project(variable: &str) -> Project {
    let path = std::env::var(variable)
        .unwrap_or_else(|_| panic!("{variable} is the path of a Laravel app"));

    projects::add(Path::new(&path)).await.unwrap()
}

async fn run(project: &Project, code: &str) -> Outcome {
    let outcome = tinker::run(project, code, |_| ()).await.unwrap();
    println!("--- {code}\n{} ({:?})", outcome.raw, outcome.elapsed);

    outcome
}

#[laravel::test(app = app)]
#[ignore = "needs a PHP app"]
async fn php() {
    let project = project("NEXUS_TEST_PHP_APP").await;

    let users = run(&project, "echo 'hi';\nApp\\Models\\User::all()").await;
    assert!(users.ok);
    assert!(users.raw.starts_with("hi"), "{}", users.raw);
    assert_eq!(users.envelope.unwrap().queries.len(), 1);

    let table = run(&project, "collect([['a' => 1], ['a' => 2]]); // two")
        .await
        .envelope
        .unwrap();
    assert_eq!(table.table.unwrap().columns, ["a"]);

    assert_eq!(
        run(&project, "$x = [1,\n 2];").await.raw,
        "[\n  1,\n  2,\n]"
    );

    let failed = run(&project, "throw new Exception('boom');").await;
    assert!(
        !failed.ok && failed.raw.contains("boom") && !failed.raw.contains("null"),
        "{}",
        failed.raw
    );

    let logged = run(&project, "logger()->error('from tinker'); 1").await;
    assert!(
        logged
            .logs
            .iter()
            .any(|entry| entry.message.contains("from tinker")),
        "{:?}",
        logged.logs
    );

    let history = Run::history(project.id).await.unwrap();
    assert_eq!((history.len(), history[1].ok), (5, false));
}

#[laravel::test(app = app)]
#[ignore = "needs a Rust app"]
async fn rust() {
    let project = project("NEXUS_TEST_RUST_APP").await;
    let stages = Arc::new(Mutex::new(Vec::new()));

    let seen = Arc::clone(&stages);
    let count = tinker::run(&project, "User::query().count().await?;", move |stage| {
        seen.lock().unwrap().push(stage)
    })
    .await
    .unwrap();
    println!("{} ({:?})", count.raw, count.elapsed);
    assert!(count.ok, "{}", count.raw);
    let envelope = count.envelope.unwrap();
    assert_eq!(envelope.queries.len(), 1, "{:?}", envelope.queries);
    assert!(matches!(
        stages.lock().unwrap().first(),
        Some(Stage::Building(_))
    ));
    assert_eq!(stages.lock().unwrap().last(), Some(&Stage::Running));

    let debug = run(
        &project,
        "struct Plain; #[derive(Debug)] struct Shown(i32); println!(\"hi\"); Shown(4)",
    )
    .await;
    assert_eq!(debug.raw, "hi\nShown(\n    4,\n)");
    assert_eq!(debug.envelope.unwrap().meta.type_name, "Shown");

    let mistake = run(&project, "let a = 1;\nnope").await;
    assert!(
        !mistake.ok && mistake.raw.contains("tinker:2:1"),
        "{}",
        mistake.raw
    );

    let error = run(&project, "\"x\".parse::<i32>()?").await;
    assert!(
        !error.ok && error.raw.contains("invalid digit"),
        "{}",
        error.raw
    );

    let logged = run(&project, "tracing::error!(\"from tinker\"); 1").await;
    assert!(
        logged
            .logs
            .iter()
            .any(|entry| entry.message.contains("from tinker")),
        "{:?} {}",
        logged.logs,
        logged.raw
    );
}

#[laravel::test(app = app)]
#[ignore = "needs a Go app"]
async fn go() {
    let project = project("NEXUS_TEST_GO_APP").await;

    let count = run(&project, "model.Query[models.User]().Count(ctx)").await;
    assert!(count.ok, "{}", count.raw);
    assert_eq!(
        (count.raw.as_str(), count.envelope.unwrap().queries.len()),
        ("0", 1)
    );

    let printed = run(&project, "import \"fmt\"\nx, y := 1, 2\nfmt.Sprint(x)").await;
    assert_eq!(
        printed.raw, "\"1\"",
        "an unused variable isn't a mistake here"
    );

    let nothing = run(&project, "os.Clearenv()").await;
    assert!(nothing.ok, "{}", nothing.raw);

    let mistake = run(&project, "a := 1\nnope").await;
    assert_eq!(
        (mistake.ok, mistake.raw.as_str()),
        (false, "tinker:2: undefined: nope")
    );

    let error = run(&project, "strconv.Atoi(\"x\")").await;
    assert!(
        !error.ok && error.raw.contains("invalid syntax"),
        "{}",
        error.raw
    );
    assert!(!Path::new(&project.path).join("nexus_tinker").exists());

    let logged = run(&project, "slog.ErrorContext(ctx, \"from tinker\")").await;
    assert!(
        logged
            .logs
            .iter()
            .any(|entry| entry.message.contains("from tinker")),
        "{:?} {}",
        logged.logs,
        logged.raw
    );
}
