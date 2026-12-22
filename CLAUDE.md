# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Nexus is a native desktop app for Laravel developers: a graphical tinker, a live log viewer and an inbox for local mail, for Laravel apps in PHP, Rust and Go, plus a read-only MCP server for agents. It is one Rust binary. Before 0.2 it was a NativePHP (Electron + Vue) app, and before that a Wails one; nothing of either is left in the code.

Stack: Laravel for Rust (crate `laravel-rust`, imported as `laravel`), Rune for the window (`rune`, `rune-kit`), `rune-laravel` to connect the two, `rmcp` for MCP, SQLite.

**The app is deliberately small.** Don't add the features earlier versions had beyond the core (a command palette, a workbench for routes/models/databases, snippets, a dump receiver) unless asked. `FEATURE_ROADMAP.md` and `FABLE_JOURNAL.md` are history from the PHP app. So are most of the skills in `.claude/skills`: ignore the PHP, Vue, Tailwind, CodeMirror and NativePHP ones here.

## Commands

```bash
cargo run                                   # the window
cargo run -- mcp:serve                      # the MCP server, on stdio
cargo run -- projects:add <path>            # register a project from a terminal
cargo test                                  # everything that needs no other tools
cargo test --lib ui::tests                  # one module
cargo clippy --all-targets -- -D warnings   # CI runs this and `cargo fmt --check`

# Against real apps, whose tools must be installed (ignored by default):
NEXUS_TEST_PHP_APP=<path> cargo test --test tinker -- --ignored php    # also _RUST_APP rust, _GO_APP go
cargo test --test mail -- --ignored         # downloads and runs Mailpit; needs its ports free

# Debug builds draw a view to a picture without a screen (scenes: `SCENES` in src/ui/mod.rs):
cargo run -- --snap out.png --scene logs --settle --size 1180x760 --theme light
```

Set `NEXUS_DATA_DIR` to a scratch folder for the last one, or it reads your own projects.

## Hard rules

- **Windows compatibility is a hard requirement for every change.** Development is on macOS, but Windows is the primary test target. Accept both path separators, don't assume POSIX tools exist, and start programs only through `services::process` / `services::tools` (Windows needs `.exe`/`.bat` lookup, no console window, and a job object to kill grandchildren).
- **Never block the UI thread.** Everything in `src/ui` runs on it. I/O, processes and the database go through `Bridge`. Build futures lazily, inside `async {}` or an `async fn`: calling `tokio::time::sleep` or `spawn_blocking` outside one panics, because that thread has no reactor.
- **`mcp:serve` owns stdout.** Never print there; logs go to a file in the data directory.
- **The MCP server only reads.** No tool may change a project, mark mail as read or start a mail server.
- **Don't read `.env` from the working directory.** Nexus is often started inside a project, whose `.env` isn't Nexus's. `configure_in` builds the environment itself and only lets `NEXUS_*` variables through; read them with `laravel::config().section::<Nexus>()`.
- **Mail and logs are untrusted.** HTML mail is shown as Markdown or opened in the browser as a page that can't run scripts; only `http`, `https` and `mailto` links open; attachment names lose their folders.
- **Never write into a user's project**, apart from the `MAIL_*` lines of `.env` when they press Connect and emptying a log when they confirm it.
- `rune`, `rune-kit`, `rune-notify` and the revision `rune-laravel` uses must stay on the same Rune commit, or the types don't match.

## Architecture

`src/main.rs`: an argument that names a command runs Laravel's console (`src/console`), anything else opens the window. `src/app.rs` configures the application for both.

### Backend (`src/services`, `src/models`)

No service knows about the window; the tests in `tests/` and the MCP server use them too. State is three tables: `projects`, `runs` (the last 100 per project) and a one-row `settings` (`Setting::current()`, which also holds the active project).

**Tinker** (`services/tinker`). `run()` dispatches on the project's language and returns an `Outcome`: the raw output, an `Envelope` (value tree, optional table, queries, timing) and the log entries written meanwhile. No envelope means the run failed.

- `php.rs` pipes the code to `php artisan tinker`. PsySH only keeps the last statement's value, so the last expression is assigned to a variable that `resources/tinker/serializer.php` turns into the envelope. That file runs in *someone else's* app: keep it dependency-free, global and capped (`NEXUS_MAX_*`). The PHP binary comes from `services/php.rs` (the project's or Herd's before a global one).
- `rust.rs` compiles the snippet into a small package in Nexus's data directory that depends on the project, using the project's lock file and `target`, so only the snippet is compiled.
- `go.rs` compiles it as a `main` package that Go's `-overlay` places inside the module, so nothing is written there.
- The child gets the environment the project would have in a terminal, without Nexus's own variables. A run ends, with everything it started, when its future is dropped; that is how Stop works.

**Logs** (`services/logs`). `file.rs` finds the newest log, `follow.rs` polls it for appended bytes and survives rotation and truncation, `parse.rs` recognises Monolog, `tracing`, `slog` and JSON lines by shape. No `tail` process.

**Mail** (`services/mail`). Mail is global, not per project. `detect.rs` finds a running smtp4dev, Mailpit or MailHog by fingerprint (the server in Settings first), `server.rs` hides their APIs behind `Server`, and message bodies are parsed from the raw source. `watch.rs` listens for new mail over their sockets. `wiring.rs` tells which projects send there. `mailpit/` is the opt-in download: update `VERSION` and its SHA-256 digests together.

### Window (`src/ui`)

`App` in `src/ui/mod.rs` is all the state, and `view` draws it. Each feature has a file holding its state, its `impl App` actions and its view. Work goes out through `s.bridge` and comes back as a closure that changes `App`:

- `call` for work that always finishes, `latest(key, …)` when a newer call replaces an older one, `debounce(key, …)` for typing, `emitter()` for streams.
- Check in the closure that the answer is still wanted, for example that the project is still the active one.

`rune-kit` has the controls: look there before drawing one. Fonts are Inter and Paper Mono (`resources/fonts`); colours come from `Kit`, never literals, so both themes work. Give anything a test or screen reader needs a `.key()` or `.label()`.

`src/ui/tests.rs` drives the real window with clicks and keys, without a screen. Add to it when a feature gains behaviour.

### CI

`.github/workflows/ci.yml` checks every push on macOS, Windows and Linux. On `master` and `v*` tags it also builds unsigned installers with `rune bundle` (settings in `Cargo.toml`), and a tag gets a draft release.
