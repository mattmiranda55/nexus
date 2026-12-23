//! The mail that local apps send, read from whichever mail server is already running.
//!
//! Mail isn't per project: several apps usually share one server. smtp4dev, Mailpit and MailHog
//! each have their own API, which [`Server`] hides.

mod detect;
pub mod mailpit;
mod message;
mod preview;
mod server;
mod watch;
mod wiring;

use std::fmt;

use laravel::model::update;
use laravel::time::Timestamp;

pub use detect::{Found, detect};
pub use message::{Attachment, Message, Person};
pub use preview::{browser_page, markdown};
pub use server::{Kind, Server};
pub use watch::watch;
pub use wiring::{Wiring, connect, sender, wiring};

use crate::models::Setting;

/// How many messages the inbox shows.
pub const SHOWN: usize = 200;

/// A message in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: String,
    pub subject: String,
    pub from: Person,
    pub to: Vec<Person>,
    pub date: Option<Timestamp>,
    pub read: bool,
}

impl Summary {
    /// Whether the subject, the sender or a recipient contains `needle`, ignoring case.
    pub fn matches(&self, needle: &str) -> bool {
        let needle = needle.trim().to_lowercase();

        std::iter::once(&self.from)
            .chain(&self.to)
            .flat_map(|person| [&person.name, &person.address])
            .chain([&self.subject])
            .any(|text| text.to_lowercase().contains(&needle))
    }
}

#[derive(Debug)]
pub struct NoServer;

impl fmt::Display for NoServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("No mail server is running. Nexus looks for smtp4dev, Mailpit and MailHog.")
    }
}

impl std::error::Error for NoServer {}

/// The server to read, after starting Nexus's own Mailpit when that's what the settings ask for.
pub async fn current() -> laravel::Result<Found> {
    let setting = Setting::current().await?;
    let found = detect(&setting).await;
    if found.active.is_none() && mailpit::start_if_wanted(&setting).await {
        return Ok(detect(&setting).await);
    }

    Ok(found)
}

/// Prefers `server` whenever it's running, or goes back to choosing by itself.
pub async fn pin(server: Option<&Server>) -> laravel::Result<()> {
    let mut setting = Setting::current().await?;
    update!(setting {
        mail_pin: server.map(Server::key)
    })
    .await?;

    Ok(())
}
