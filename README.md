# Nexus

A desktop companion for Laravel development. Point it at your Laravel apps, in
**PHP, Rust or Go**, and get a graphical tinker, a live log viewer and an inbox
for the mail they send. AI agents can read the same logs and mail over
[MCP](#mcp-server).

One native program, written in [Blood](https://github.com/anomalyco/blood).

> [!WARNING]
> This branch is an experiment: Nexus rewritten from Rust to Blood, which is in alpha.
> [What differs](#what-differs-from-the-rust-version) lists what it can't do yet.

![Tinker with a query's result as a table](docs/tinker.png)

![The log viewer](docs/logs.png)

## What works where

| | PHP | Rust | Go |
| --- | --- | --- | --- |
| Tinker | the project's own `php artisan tinker` | compiled against your app by Cargo | compiled against your app by `go build` |
| Result as table and tree, SQL queries | ✓ | ✓ | ✓ |
| Logs | ✓ | ✓ | ✓ |
| Mail inbox | ✓ | ✓ | ✓ |
| Connect to the mail server in one click | ✓ | – | – |

Laravel for Rust and Laravel for Go have no tinker of their own, so Nexus
provides one. They also have no SMTP mailer yet: their mail shows up once you
give the app a mailer that sends over SMTP.

## Features

### Tinker

- Runs code inside your project, with its own `.env` and database. For PHP it
  also picks the project's PHP version, Herd's included.
- Shows lists of records as a table to sort, filter and export (CSV, JSON),
  other values as a tree, and every SQL query, with likely N+1 queries flagged.
  The raw output is one tab away.
- ⌘↵ / Ctrl+Enter runs the selection, or everything when nothing is selected.
- Keeps each project's code between restarts, and its last 100 runs.
- Shows what a run wrote to the log.

In Rust, end with an expression: `User::query().get().await?`. In Go, the last
expression is the result: `model.Query[models.User]().Get(ctx)`. The first run
compiles your app; later ones only compile the snippet.

### Logs

- Follows the newest Laravel log, `laravel.log` or daily files, text or JSON.
- Levels to filter by, search, repeats folded together, stack traces to expand.
- Opens a stack frame in your editor: VS Code, VSCodium, Cursor, Zed, PhpStorm,
  RustRover, GoLand, Sublime Text or TextMate.
- Can notify you when an error is logged.

### Mail

- Shows the mail of the server you already run: smtp4dev, Mailpit or MailHog.
- One inbox for every project, with a filter by project.
- Text, HTML and source, attachments, and the real layout in your browser.
- Shows which projects send mail there and connects the PHP ones that don't.
- No mail server? **Settings → Mail** downloads Mailpit (checksum verified) and
  starts it with Nexus or at login, without admin rights.

## MCP server

`nexus mcp:serve` lets an agent read your logs and mail over stdio. It works
whether or not the window is open, and only reads: messages stay unread.

| Tool | |
| --- | --- |
| `list_projects` | The projects in Nexus |
| `list_log_files` | A project's log files, newest first |
| `read_logs` | A project's newest entries, by level or text |
| `list_emails` | The newest emails, by project or text |
| `read_email` | One email as text, HTML or source |

With Claude Code:

```bash
claude mcp add nexus -- nexus mcp:serve
```

Other clients take a command and arguments:

```json
{ "mcpServers": { "nexus": { "command": "nexus", "args": ["mcp:serve"] } } }
```

Use the program's full path if `nexus` isn't on your `PATH`. On macOS that's
`/Applications/Nexus.app/Contents/MacOS/nexus`.

An agent sees everything in those logs and emails, and whatever it reads goes
to the model it uses.

## Install

There are no installers. CI keeps the program it built for Linux, macOS (Apple
silicon) and Windows with each run.

To build it yourself on Ubuntu 24.04 or an Apple silicon Mac, this installs Blood
0.0.20 in `~/.blood`, and on Linux also Clang 19, the libraries the window needs
and [wgpu-native](https://github.com/gfx-rs/wgpu-native):

```bash
scripts/install-blood
```

```bash
export PATH="$HOME/.blood/bin:$PATH"
```

```bash
blood pkg fetch
```

On Linux only, use the wrapper that gets Blood's own window library to compile:

```bash
export BLOOD_CC="$PWD/scripts/cc-linux" CLANG=clang-19
```

```bash
blood build app --release -o nexus
```

Blood has no compiler to download for Windows, so the Windows program is compiled
on Linux and finished on Windows. `.github/workflows/ci.yml` shows how.

To run code in a project you also need its language's tools: PHP, Cargo or Go.

Add projects with **+** in the sidebar, or from a terminal:

```bash
nexus projects:add path/to/project
```

## What differs from the Rust version

- On Linux, Blood has no file dialogs and no notifications. You type paths instead.
- A project's menu is a button, as Blood doesn't report right clicks.
- Text in results, logs and mail can't be selected. There are buttons to copy it.
- The theme is dark or light, without following the system.
- Fonts are the system's, as Blood can't bring its own.
- Downloading Mailpit shows no progress.

### Environment variables

All optional.

| Variable | Purpose |
| --- | --- |
| `NEXUS_DATA_DIR` | Where Nexus keeps its database, logs and Mailpit |
| `NEXUS_PHP_PATH` | PHP to use when a project doesn't bring its own (also in Settings) |
| `NEXUS_SMTP4DEV_URL` | Where smtp4dev listens (default `http://127.0.0.1:5000`) |
| `NEXUS_MAILPIT_PATH` | A Mailpit to run instead of downloading one |
| `NEXUS_MAILPIT_HOST`, `NEXUS_MAILPIT_SMTP_PORT`, `NEXUS_MAILPIT_HTTP_PORT` | Where Nexus's own Mailpit listens (default `127.0.0.1`, 1025, 8025) |

Without `NEXUS_DATA_DIR`, data lives in `~/Library/Application Support/Nexus`,
`%LOCALAPPDATA%\Nexus` or `~/.local/share/nexus`.

## Development

```bash
blood test src --skip-tag live
```

```bash
blood test app
```

```bash
blood lint app
```

[CLAUDE.md](CLAUDE.md) explains the architecture and the rules a change has to
follow.

## License

[MIT](LICENSE).
