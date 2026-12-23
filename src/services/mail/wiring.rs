use std::path::Path;

use super::Server;
use crate::models::{Language, Project};
use crate::services::env_file::EnvFile;

/// How a project sends its mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wiring {
    /// To the server Nexus reads.
    Connected,
    /// Somewhere else, such as `log` or `smtp to 127.0.0.1:2525`.
    Elsewhere(String),
    /// Its framework can't send over SMTP until the project adds a mailer that does.
    NoSmtp,
    NoEnv,
}

pub fn wiring(project: &Project, server: &Server) -> Wiring {
    let Ok(Some(env)) = EnvFile::open(Path::new(&project.path)) else {
        return Wiring::NoEnv;
    };
    let mailer = env.literal("MAIL_MAILER").unwrap_or("log");
    let port = env.literal("MAIL_PORT");

    if mailer == "smtp" && port == Some(server.smtp_port.to_string().as_str()) {
        Wiring::Connected
    } else if mailer == "smtp" {
        let host = env.literal("MAIL_HOST").unwrap_or("127.0.0.1");
        Wiring::Elsewhere(format!("smtp to {host}:{}", port.unwrap_or("2525")))
    } else if project.language == Language::Php {
        Wiring::Elsewhere(mailer.to_owned())
    } else {
        Wiring::NoSmtp
    }
}

/// Points the project's `.env` at the server, and returns the keys that changed.
pub fn connect(project: &Project, server: &Server) -> std::io::Result<Vec<&'static str>> {
    let Some(mut env) = EnvFile::open(Path::new(&project.path))? else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "The project has no .env file",
        ));
    };

    env.set(&[
        ("MAIL_MAILER", "smtp".into()),
        ("MAIL_HOST", server.smtp_host.clone()),
        ("MAIL_PORT", server.smtp_port.to_string()),
        ("MAIL_USERNAME", "null".into()),
        ("MAIL_PASSWORD", "null".into()),
    ])
}

/// The address the project sends from, which tells its mail apart in a shared inbox.
pub fn sender(project: &Project) -> Option<String> {
    let env = EnvFile::open(Path::new(&project.path)).ok().flatten()?;

    env.literal("MAIL_FROM_ADDRESS").map(str::to_lowercase)
}
