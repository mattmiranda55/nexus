use std::collections::VecDeque;
use std::path::PathBuf;

use laravel::http::client::{self, PendingRequest};
use laravel::time::{Timestamp, ToSpan};
use serde::{Deserialize, Deserializer};

use super::message::{Message, Person};
use super::{SHOWN, Summary, message};

/// How many opened MailHog messages are remembered.
const REMEMBERED: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Smtp4dev,
    Mailpit,
    Mailhog,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Smtp4dev => "smtp4dev",
            Self::Mailpit => "Mailpit",
            Self::Mailhog => "MailHog",
        }
    }
}

/// A running mail server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub kind: Kind,
    /// Its web interface, without a trailing slash.
    pub url: String,
    pub smtp_host: String,
    pub smtp_port: u16,
}

impl Server {
    /// What identifies it in the settings.
    pub fn key(&self) -> String {
        format!("{}|{}", self.kind.label().to_lowercase(), self.url)
    }

    /// The newest messages.
    pub async fn messages(&self) -> laravel::Result<Vec<Summary>> {
        match self.kind {
            Kind::Smtp4dev => {
                let page: Smtp4devPage = self
                    .get("/api/messages")
                    .query([
                        ("mailboxName", self.mailbox().await.as_str()),
                        ("folderName", "INBOX"),
                        ("sortColumn", "receivedDate"),
                        ("sortIsDescending", "true"),
                        ("page", "1"),
                        ("pageSize", &SHOWN.to_string()),
                    ])
                    .await?
                    .json()?;
                let (Smtp4devPage::List(messages) | Smtp4devPage::Page { results: messages }) =
                    page;
                Ok(messages.into_iter().map(Summary::from).collect())
            }
            Kind::Mailpit => {
                let page: MailpitPage = self
                    .get("/api/v1/messages")
                    .query([("limit", SHOWN)])
                    .await?
                    .json()?;
                Ok(page.messages.into_iter().map(Summary::from).collect())
            }
            Kind::Mailhog => {
                let page: MailhogPage = self
                    .get("/api/v2/messages")
                    .query([("start", 0), ("limit", SHOWN)])
                    .await?
                    .json()?;
                let read = read_ids();
                Ok(page
                    .items
                    .into_iter()
                    .map(|message| message.summary(&read))
                    .collect())
            }
        }
    }

    /// One message, parsed from its source. It isn't marked as read.
    pub async fn message(&self, id: &str) -> laravel::Result<Message> {
        Ok(message::parse(&self.source(id).await?))
    }

    async fn source(&self, id: &str) -> laravel::Result<Vec<u8>> {
        let id = encoded(id);
        let path = match self.kind {
            Kind::Smtp4dev => format!("/api/messages/{id}/raw"),
            Kind::Mailpit => format!("/api/v1/message/{id}/raw"),
            Kind::Mailhog => format!("/api/v1/messages/{id}/download"),
        };

        Ok(self.get(&path).accept("*/*").await?.bytes().to_vec())
    }

    pub async fn mark_read(&self, id: &str) -> laravel::Result<()> {
        match self.kind {
            Kind::Smtp4dev => {
                self.request(client::post(
                    self.at(&format!("/api/messages/{}/markRead", encoded(id))),
                ))
                .await?;
            }
            Kind::Mailpit => {
                let body = serde_json::json!({ "IDs": [id], "Read": true });
                self.request(client::put(self.at("/api/v1/messages")))
                    .json(body)
                    .await?;
            }
            // MailHog has no such thing, so Nexus remembers what was opened...
            Kind::Mailhog => remember_read(id)?,
        }

        Ok(())
    }

    pub async fn delete_all(&self) -> laravel::Result<()> {
        let path = match self.kind {
            Kind::Smtp4dev => format!(
                "/api/messages/*?mailboxName={}",
                encoded(&self.mailbox().await)
            ),
            Kind::Mailpit | Kind::Mailhog => "/api/v1/messages".to_owned(),
        };
        self.request(client::delete(self.at(&path))).await?;

        Ok(())
    }

    /// Where it announces changes, over a WebSocket.
    pub(super) fn events_url(&self) -> String {
        let path = match self.kind {
            Kind::Smtp4dev => "/hubs/notifications",
            Kind::Mailpit => "/api/events",
            Kind::Mailhog => "/api/v2/websocket",
        };

        // http becomes ws, and https wss...
        format!(
            "ws{}{path}",
            self.url.strip_prefix("http").unwrap_or(&self.url)
        )
    }

    /// `Default` when there is one, which there usually is, or else the first.
    async fn mailbox(&self) -> String {
        #[derive(Deserialize)]
        struct Mailbox {
            name: String,
        }

        let names: Vec<Mailbox> = match self
            .get("/api/mailboxes")
            .await
            .map(|response| response.json())
        {
            Ok(Ok(names)) => names,
            _ => Vec::new(),
        };
        if names.iter().any(|mailbox| mailbox.name == "Default") {
            return "Default".into();
        }

        names
            .into_iter()
            .next()
            .map_or_else(|| "Default".into(), |mailbox| mailbox.name)
    }

    fn at(&self, path: &str) -> String {
        format!("{}{path}", self.url)
    }

    fn get(&self, path: &str) -> PendingRequest {
        self.request(client::get(self.at(path)))
    }

    fn request(&self, request: PendingRequest) -> PendingRequest {
        request.timeout(5.seconds()).ensure_successful()
    }
}

fn encoded(segment: &str) -> String {
    segment
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'@' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn read_list() -> PathBuf {
    laravel::config()
        .app
        .storage_path("app")
        .join("mailhog-read.json")
}

fn read_ids() -> VecDeque<String> {
    std::fs::read(read_list())
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

fn remember_read(id: &str) -> laravel::Result<()> {
    let mut ids = read_ids();
    if !ids.iter().any(|read| read == id) {
        ids.push_front(id.to_owned());
        ids.truncate(REMEMBERED);
        std::fs::write(read_list(), serde_json::to_vec(&ids)?)?;
    }

    Ok(())
}

/// Go servers send `null` for an empty list.
fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(value: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::deserialize(value)?.unwrap_or_default())
}

fn date(text: &str) -> Option<Timestamp> {
    // smtp4dev leaves the zone out, and means UTC...
    text.parse().or_else(|_| format!("{text}Z").parse()).ok()
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Smtp4devPage {
    List(Vec<Smtp4devMessage>),
    Page { results: Vec<Smtp4devMessage> },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Smtp4devMessage {
    id: String,
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<Recipients>,
    #[serde(default)]
    received_date: String,
    #[serde(default)]
    is_unread: bool,
}

/// Older versions join them into one string.
#[derive(Deserialize)]
#[serde(untagged)]
enum Recipients {
    One(String),
    Many(Vec<String>),
}

impl From<Smtp4devMessage> for Summary {
    fn from(message: Smtp4devMessage) -> Self {
        let to = match message.to {
            None => String::new(),
            Some(Recipients::One(to)) => to,
            Some(Recipients::Many(to)) => to.join(", "),
        };

        Self {
            id: message.id,
            subject: message.subject.unwrap_or_default(),
            from: message::people(&message.from.unwrap_or_default())
                .into_iter()
                .next()
                .unwrap_or_default(),
            to: message::people(&to),
            date: date(&message.received_date),
            read: !message.is_unread,
        }
    }
}

#[derive(Deserialize)]
struct MailpitPage {
    #[serde(default, deserialize_with = "list")]
    messages: Vec<MailpitMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MailpitMessage {
    #[serde(rename = "ID")]
    id: String,
    #[serde(default)]
    subject: String,
    from: Option<MailpitPerson>,
    #[serde(default, deserialize_with = "list")]
    to: Vec<MailpitPerson>,
    #[serde(default)]
    created: String,
    #[serde(default)]
    read: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[derive(Default)]
struct MailpitPerson {
    name: String,
    address: String,
}

impl From<MailpitPerson> for Person {
    fn from(person: MailpitPerson) -> Self {
        Self {
            name: person.name,
            address: person.address,
        }
    }
}

impl From<MailpitMessage> for Summary {
    fn from(message: MailpitMessage) -> Self {
        Self {
            id: message.id,
            subject: message.subject,
            from: message.from.unwrap_or_default().into(),
            to: message.to.into_iter().map(Person::from).collect(),
            date: date(&message.created),
            read: message.read,
        }
    }
}

#[derive(Deserialize)]
struct MailhogPage {
    #[serde(default, deserialize_with = "list")]
    items: Vec<MailhogMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MailhogMessage {
    #[serde(rename = "ID")]
    id: String,
    from: Option<MailhogPath>,
    #[serde(default, deserialize_with = "list")]
    to: Vec<MailhogPath>,
    #[serde(default)]
    created: String,
    content: MailhogContent,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[derive(Default)]
struct MailhogPath {
    mailbox: String,
    domain: String,
}

#[derive(Deserialize)]
struct MailhogContent {
    #[serde(rename = "Headers", default)]
    headers: serde_json::Map<String, serde_json::Value>,
}

impl From<MailhogPath> for Person {
    fn from(path: MailhogPath) -> Self {
        Self {
            name: String::new(),
            address: format!("{}@{}", path.mailbox, path.domain),
        }
    }
}

impl MailhogMessage {
    fn summary(self, read: &VecDeque<String>) -> Summary {
        // It returns headers undecoded, so they're put back together and parsed like a message...
        let header = |name: &str| -> String {
            let values = self
                .content
                .headers
                .get(name)
                .and_then(|values| values.as_array());
            values
                .into_iter()
                .flatten()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let source = format!(
            "Subject: {}\r\nFrom: {}\r\nTo: {}\r\n\r\n",
            header("Subject"),
            header("From"),
            header("To")
        );
        let parsed = message::parse(source.as_bytes());

        Summary {
            read: read.contains(&self.id),
            id: self.id,
            subject: parsed.subject,
            from: if parsed.from.address.is_empty() {
                self.from.unwrap_or_default().into()
            } else {
                parsed.from
            },
            to: if parsed.to.is_empty() {
                self.to.into_iter().map(Person::from).collect()
            } else {
                parsed.to
            },
            date: date(&self.created),
        }
    }
}
