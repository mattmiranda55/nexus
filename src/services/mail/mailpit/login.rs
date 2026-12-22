//! Starting Mailpit when the user logs in, without admin rights.

use std::io;

#[cfg(not(windows))]
use std::path::PathBuf;
#[cfg(not(windows))]
use std::time::Duration;

#[cfg(not(windows))]
use crate::paths;
#[cfg(not(windows))]
use crate::services::process::Process;

/// Runs a system tool, and returns whether it succeeded.
#[cfg(not(windows))]
async fn system(program: &str, args: &[&str]) -> bool {
    Process::new(program, "/")
        .args(args.iter().copied())
        .timeout(Duration::from_secs(15))
        .run()
        .await
        .is_ok_and(|done| done.ok)
}

#[cfg(not(windows))]
fn home() -> io::Result<PathBuf> {
    paths::home().ok_or_else(|| io::Error::other("Couldn't find your home directory."))
}

#[cfg(not(windows))]
fn write(path: &std::path::Path, contents: &str) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }

    std::fs::write(path, contents)
}

#[cfg(not(windows))]
fn delete(path: &std::path::Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(target_os = "macos")]
pub use launch_agent::{disable, enable};
#[cfg(windows)]
pub use run_key::{disable, enable};
#[cfg(all(unix, not(target_os = "macos")))]
pub use systemd::{disable, enable};

/// A LaunchAgent.
#[cfg(any(target_os = "macos", all(test, not(windows))))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod launch_agent {
    use super::*;

    const LABEL: &str = "com.nexus.mailpit";

    fn path() -> io::Result<PathBuf> {
        Ok(home()?
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    }

    fn domain() -> String {
        format!("gui/{}", rustix::process::getuid().as_raw())
    }

    pub async fn enable(command: &[String]) -> io::Result<()> {
        let path = path()?;
        write(&path, &plist(command))?;
        // Loading one that's already loaded fails...
        system("launchctl", &["bootout", &format!("{}/{LABEL}", domain())]).await;
        if system(
            "launchctl",
            &["bootstrap", &domain(), &path.to_string_lossy()],
        )
        .await
        {
            return Ok(());
        }
        delete(&path)?;

        Err(io::Error::other("macOS refused to add the login item."))
    }

    pub async fn disable() -> io::Result<()> {
        system("launchctl", &["bootout", &format!("{}/{LABEL}", domain())]).await;

        delete(&path()?)
    }

    pub(super) fn plist(command: &[String]) -> String {
        let arguments: String = command
            .iter()
            .map(|argument| {
                let argument = argument
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                format!("        <string>{argument}</string>\n")
            })
            .collect();

        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n<dict>\n    <key>Label</key>\n    <string>{LABEL}</string>\n    \
             <key>ProgramArguments</key>\n    <array>\n{arguments}    </array>\n    \
             <key>RunAtLoad</key>\n    <true/>\n</dict>\n</plist>\n"
        )
    }
}

/// A systemd user unit.
#[cfg(all(unix, not(target_os = "macos")))]
mod systemd {
    use super::*;

    const UNIT: &str = "nexus-mailpit.service";

    fn path() -> io::Result<PathBuf> {
        Ok(home()?.join(".config/systemd/user").join(UNIT))
    }

    pub async fn enable(command: &[String]) -> io::Result<()> {
        let path = path()?;
        write(&path, &unit(command))?;
        system("systemctl", &["--user", "daemon-reload"]).await;
        if system("systemctl", &["--user", "enable", "--now", UNIT]).await {
            return Ok(());
        }
        delete(&path)?;

        Err(io::Error::other("systemd refused to add the login item."))
    }

    pub async fn disable() -> io::Result<()> {
        system("systemctl", &["--user", "disable", "--now", UNIT]).await;
        delete(&path()?)?;
        system("systemctl", &["--user", "daemon-reload"]).await;

        Ok(())
    }

    pub(super) fn unit(command: &[String]) -> String {
        // It splits the command like a shell, and expands % and $ itself...
        let command: Vec<String> = command
            .iter()
            .map(|argument| {
                let argument = argument
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('%', "%%")
                    .replace('$', "$$");
                format!("\"{argument}\"")
            })
            .collect();

        format!(
            "[Unit]\nDescription=Mailpit (started by Nexus)\n\n[Service]\nExecStart={}\nRestart=on-failure\n\n\
             [Install]\nWantedBy=default.target\n",
            command.join(" ")
        )
    }
}

/// A value under the user's `Run` key. A real service would need elevation.
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod run_key {
    #[cfg(windows)]
    use super::io;

    #[cfg(windows)]
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    #[cfg(windows)]
    const VALUE: &str = "NexusMailpit";

    #[cfg(windows)]
    pub async fn enable(command: &[String]) -> io::Result<()> {
        use std::os::windows::process::CommandExt;

        let (key, _) =
            winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(KEY)?;
        key.set_value(VALUE, &command_line(command))?;

        // Login items don't run until the next login, so it's started by hand this time. It has to
        // outlive Nexus, which the process runner's children don't...
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(&command[0])
            .args(&command[1..])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;

        Ok(())
    }

    #[cfg(windows)]
    pub async fn disable() -> io::Result<()> {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

        let key = winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(KEY, KEY_READ | KEY_SET_VALUE)?;
        match key.delete_value(VALUE) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }

        // Only ours: the user may run a Mailpit of their own...
        let program = super::super::downloaded();
        let script = format!(
            "Get-Process mailpit -ErrorAction SilentlyContinue | Where-Object Path -eq '{}' | Stop-Process -Force",
            program.to_string_lossy().replace('\'', "''")
        );
        let _ = crate::services::process::Process::new("powershell.exe", std::env::temp_dir())
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .timeout(std::time::Duration::from_secs(15))
            .run()
            .await;

        Ok(())
    }

    /// Mailpit is a console program. conhost hosts it without opening a window at every login.
    pub(super) fn command_line(command: &[String]) -> String {
        ["conhost.exe", "--headless"]
            .into_iter()
            .map(str::to_owned)
            .chain(command.iter().map(|argument| {
                if argument.contains([' ', '\t', '"']) {
                    format!("\"{}\"", argument.replace('"', "\\\""))
                } else {
                    argument.clone()
                }
            }))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[cfg(test)]
mod tests {
    fn command(program: &str) -> Vec<String> {
        [program, "--smtp", "127.0.0.1:1025"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn windows_quotes_only_what_needs_it() {
        assert_eq!(
            super::run_key::command_line(&command(r"C:\Users\Jo Doe\mailpit.exe")),
            r#"conhost.exe --headless "C:\Users\Jo Doe\mailpit.exe" --smtp 127.0.0.1:1025"#
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn the_launch_agent_escapes_xml() {
        let plist = super::launch_agent::plist(&command("/Users/a&b/mailpit"));

        assert!(
            plist.contains(
                "<string>/Users/a&amp;b/mailpit</string>\n        <string>--smtp</string>"
            )
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_unit_quotes_every_argument() {
        let unit = super::systemd::unit(&command("/home/a b/100%/mailpit"));

        assert!(
            unit.contains("ExecStart=\"/home/a b/100%%/mailpit\" \"--smtp\" \"127.0.0.1:1025\"\n")
        );
    }
}
