use laravel::model::{create, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    System,
}

/// The editor that stack frames open in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "lowercase")]
pub enum Editor {
    #[default]
    Vscode,
    Vscodium,
    Cursor,
    Zed,
    Phpstorm,
    Rustrover,
    Goland,
    Sublime,
    Textmate,
}

/// What Nexus does with the Mailpit it downloaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum MailpitMode {
    /// Never start it.
    #[default]
    Off,
    /// Run it while Nexus is open, unless another mail server is already running.
    Nexus,
    /// Run it from login, whether or not Nexus is open.
    Login,
}

/// The single row of settings.
#[model]
pub struct Setting {
    pub id: i64,
    pub active_project_id: Option<i64>,
    #[default]
    pub theme: Theme,
    #[default]
    pub editor: Editor,
    pub php_path: Option<String>,
    #[default]
    pub notify_errors: bool,
    #[default]
    pub notify_mail: bool,
    /// A mail server on an address Nexus doesn't look at by itself.
    pub mail_url: Option<String>,
    /// The server to prefer while it runs, as `kind|url`.
    pub mail_pin: Option<String>,
    #[default]
    pub mailpit_mode: MailpitMode,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Setting {
    pub async fn current() -> laravel::Result<Self> {
        match Self::query().first().await? {
            Some(setting) => Ok(setting),
            None => create!(Setting {}).await,
        }
    }
}
