// A release build is a windowed program on Windows, so no console opens beside it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

/// `nexus` opens the window, and `nexus <command>` runs a console command, such as `mcp:serve`.
fn main() -> ExitCode {
    let command = std::env::args().nth(1).is_some_and(|argument| {
        !argument.starts_with('-') || ["--help", "-h", "--version", "-V"].contains(&&*argument)
    });

    if command {
        #[cfg(windows)]
        attach_console();
        app::create().run()
    } else {
        app::ui::run()
    }
}

/// Lets a windowed program print in the terminal it was started from. Piped output, which is what
/// an agent reads, works either way.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

    // SAFETY: it takes no pointers, and failing means there's no terminal to print in.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
