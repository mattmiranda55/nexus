# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Nexus is a native desktop app for Laravel developers: a graphical tinker, a live log viewer and an inbox for local mail, for Laravel apps in PHP, Rust and Go, plus a read-only MCP server for agents. It is one binary, written in Blood (`anomalyco/blood`, 0.0.20, alpha). This branch is an experiment; `master` has the Rust version it was ported from.

**The app is deliberately small.** Don't add the features earlier versions had beyond the core (a command palette, a workbench for routes/models/databases, snippets, a dump receiver) unless asked. `FEATURE_ROADMAP.md` and `FABLE_JOURNAL.md` are history from the PHP app. So are most of the skills in `.claude/skills`: ignore the PHP, Vue, Tailwind, CodeMirror and NativePHP ones here.

Blood is newer than your training. Read its skill (`skills/blood` in its repository) and `blood guide` before writing any.

## Commands

```bash
scripts/install-blood                            # Blood, and on Linux what the window needs
blood pkg fetch                                  # after a clone
export BLOOD_CC="$PWD/scripts/cc-linux" CLANG=clang-19   # Linux only, or `ui` doesn't compile

blood check app                                  # both packages, in seconds
blood build app --dev -o nexus && ./nexus        # the window
./nexus mcp:serve                                # the MCP server, on stdio
./nexus projects:add <path>                      # register a project from a terminal
blood test src --skip-tag live                   # everything that needs no other tools
blood test app -k "the log is followed"          # one test, by a part of its name
blood lint app                                   # its warnings are worth reading: some are crashes

# Against real apps, whose tools must be installed:
NEXUS_TEST_PHP_APP=<path> blood test src --tag live-php     # also _RUST_APP live-rust, _GO_APP live-go
NEXUS_TEST_MAILPIT=<release archive> blood test src --tag live-mail
blood test src --tag live-download               # downloads Mailpit

# Draws the window to a picture without a screen (it also clicks and types a little by itself):
./nexus --headless-render out.png --frames 60
```

Set `NEXUS_DATA_DIR` to a scratch folder when you run the program, or it uses your own projects.

## Hard rules

- **Windows compatibility is a hard requirement for every change.** Development is on macOS, but Windows is the primary test target. Accept both path separators, don't assume POSIX tools exist, and start programs only through `nexus.process` / `nexus.tools` (Windows needs `.exe`/`.bat` lookup, no console window, and grandchildren ended too).
- **Never block the window's thread.** `App` and everything that draws run on it. I/O, processes and the database go to `app/worker.blood` as a `Job`; only what the system allows on that thread alone is an `Ask`.
- **`mcp:serve` owns stdout.** Never print there.
- **The MCP server only reads.** No tool may change a project, mark mail as read or start a mail server.
- **Don't read `.env` from the working directory.** Nexus is often started inside a project, whose `.env` isn't Nexus's. Settings come from `NEXUS_*` variables, through `nexus.Machine`.
- **Mail and logs are untrusted.** HTML mail is shown as Markdown or opened in the browser as a page that can't run scripts; only `http`, `https` and `mailto` links open; attachment names lose their folders.
- **Never write into a user's project**, apart from the `MAIL_*` lines of `.env` when they press Connect, `LOG_CHANNEL` when they ask for the daily file, and emptying a log when they confirm it.

## Architecture

Two packages in `workspace.blood`: `src` (`nexus`) does everything without a window, `app` (`nexus.app`) is the program and the window. `app/main.blood`: an argument that names a command runs `src/console`, anything else opens the window. Each folder of `src` is a namespace. Files in one are not separate modules.

### `src`

It knows nothing of the window; its tests and the MCP server use it too. State is three SQLite tables, the same as the Rust version's: `projects`, `runs` (the last 100 per project) and a one-row `settings`, which also holds the active project (`src/store`).

**Tinker** (`src/tinker`). `run()` dispatches on the project's language and returns an `Outcome`: the raw output, an `Envelope` (value tree, optional table, queries, timing) and the log entries written meanwhile. No envelope means the run failed.

- `php.blood` pipes the code to `php artisan tinker`. PsySH only keeps the last statement's value, so the last expression is assigned to a variable that `resources/tinker/serializer.php` turns into the envelope. That file runs in *someone else's* app: keep it dependency-free, global and capped (`NEXUS_MAX_*`). The PHP binary comes from `src/projects/php.blood`.
- `rust.blood` compiles the snippet into a small package in Nexus's data directory that depends on the project, using the project's lock file and `target`.
- `go.blood` compiles it as a `main` package that Go's `-overlay` places inside the module, so nothing is written there.
- Blood can't embed files, so `resources.blood` holds a copy of `resources/tinker`. A test fails when they differ: change both.
- A run ends, with everything it started, when its `stop` closure says so.

**Logs** (`src/logs`). `file.blood` finds the newest log, `follow.blood` polls it for appended bytes and survives rotation and truncation, `parse.blood` recognises Monolog, `tracing`, `slog` and JSON lines by shape.

**Mail** (`src/mail`, `src/mailpit`). Mail is global, not per project. `detect.blood` finds a running smtp4dev, Mailpit or MailHog by fingerprint, `server.blood` hides their APIs behind `Server`, and message bodies are parsed from the raw source. `watch.blood` listens for new mail over their sockets. `wiring.blood` tells which projects send there. `src/mailpit` is the opt-in download: update `VERSION` and its SHA-256 digests together.

### `app`

`App` (`app.blood`) is all the state. `App.on(msg)` changes it, `shell.blood`'s `draw` draws it, and neither does I/O: they push to `s.jobs` and `s.asks`. `window.blood` is the loop: it draws, sends jobs to the threads in `worker.blood`, and gives their `Reply`s to `App.got`. What a long-lived thread should be doing (which log, which mail server, which runs weren't stopped) is in `Wanted`, set every turn.

- Check in `App.got` that the answer is still wanted: replies carry a serial or an id.
- Each feature has a file with its state (`tinker`, `logs`, `mail`, `settings`) and one that draws it (`output` and `code_view`, `logs_view`, `mail_view`, `dialogs`).
- Colours come from `Look`, never literals. Look in `theme.blood` before drawing a control.
- The editor is our own (`code.blood`, `code_view.blood`, `highlight.blood`), as Blood's can't be typed in from an app and draws in one colour.
- `app_tests.blood` drives the real window with clicks and keys, without a screen. Add to it when a feature gains behaviour.

### Traps in Blood 0.0.20

- A closure with closures inside that capture is refused, unless the function it goes to is `@inline` and calls it directly. That's why helpers taking a body open their groups by hand.
- `std.text.push_byte` and `str.push_byte` crash on a byte past 127. Collect bytes in `std.bytes.Bytes` when text may not be English.
- Opening a SQLite file fails at once with `Busy` when another process is opening it. The window shares one connection, and the rest retry with `nexus.store.wait_for`.
- A control can take the keyboard only after it was drawn, so set `s.focus` rather than asking for it.
- The Space key arrives as a key, not as text.

### CI

`.github/workflows/ci.yml` tests and builds on Linux and macOS. Blood has no compiler for Windows to download, so one job on Linux compiles for Windows as far as LLVM's language, and a Windows job finishes, runs its commands and keeps the program. When `ui` gains a system library, add it to the list there. No tests run on Windows.
