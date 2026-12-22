// A release build is a windowed program on Windows, so no console opens beside it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

/// `nexus` opens the window, and `nexus <command>` runs a console command, such as `mcp:serve`.
fn main() -> ExitCode {
    let command = std::env::args().nth(1).is_some_and(|argument| {
        !argument.starts_with('-') || ["--help", "-h", "--version", "-V"].contains(&&*argument)
    });

    if command {
        app::create().run()
    } else {
        app::ui::run()
    }
}
