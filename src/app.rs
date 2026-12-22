use std::path::Path;

use laravel::Application;
use laravel::config::Env;
use laravel::foundation::ApplicationBuilder;

use crate::paths;

laravel::db::migrations!(fn migrations = "database/migrations");

/// The application, keeping its database and logs in the user's data directory.
pub fn configure() -> ApplicationBuilder {
    configure_in(&paths::data_dir())
}

pub fn create() -> Application {
    configure().create()
}

/// The application with its files in `data`.
///
/// The environment is built here rather than read from a `.env` file: Nexus is often started from
/// inside one of the projects it looks at, whose `.env` belongs to that project.
pub fn configure_in(data: &Path) -> ApplicationBuilder {
    for directory in ["storage/logs", "storage/app", "database"] {
        // The database and log errors that follow a failure here say more than this one would...
        let _ = std::fs::create_dir_all(data.join(directory));
    }

    let mut vars = vec![
        ("APP_NAME".to_owned(), "Nexus".to_owned()),
        ("APP_ENV".to_owned(), "local".to_owned()),
        ("APP_DEBUG".to_owned(), "false".to_owned()),
        (
            "APP_BASE_PATH".to_owned(),
            data.to_string_lossy().into_owned(),
        ),
        // Never the terminal: `mcp:serve` speaks JSON-RPC on stdout...
        ("LOG_CHANNEL".to_owned(), "daily".to_owned()),
        ("LOG_LEVEL".to_owned(), "info".to_owned()),
        ("CACHE_STORE".to_owned(), "memory".to_owned()),
        ("QUEUE_CONNECTION".to_owned(), "sync".to_owned()),
        ("OTEL_SDK_DISABLED".to_owned(), "true".to_owned()),
        ("DB_CONNECTION".to_owned(), "sqlite".to_owned()),
        (
            "DATABASE_URL".to_owned(),
            database_url(&data.join("database/nexus.sqlite")),
        ),
    ];
    vars.extend(std::env::vars().filter(|(key, _)| key.starts_with("NEXUS_")));

    Application::configure()
        .replace_env(Env::from_iter(vars))
        .with_migrations(migrations())
        .booted(async |_| laravel::db::migrate().await.map(|_| ()))
}

/// The window and an agent's MCP server share the file, so readers mustn't block on a writer.
fn database_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'%' | b'?' | b'#' => encoded.push_str(&format!("%{byte:02X}")),
            _ if byte.is_ascii() => encoded.push(byte as char),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }

    format!("sqlite://{encoded}?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_urls_escape_what_a_url_would_split_on() {
        assert_eq!(
            database_url(Path::new("/Users/zoë/a b?/100%/n.sqlite")),
            "sqlite:///Users/zo%C3%AB/a b%3F/100%25/n.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000"
        );
    }

    #[test]
    fn windows_paths_use_forward_slashes() {
        assert!(
            database_url(Path::new(r"C:\Users\me\n.sqlite"))
                .starts_with("sqlite://C:/Users/me/n.sqlite?")
        );
    }
}
