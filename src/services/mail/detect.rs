use laravel::http::client::PendingRequest;
use laravel::time::ToSpan;
use serde_json::Value;

use super::{Kind, Server};
use crate::config::Nexus;
use crate::models::Setting;

/// The servers that are running.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The one to read.
    pub active: Option<Server>,
    pub all: Vec<Server>,
    /// The settings name a server that isn't running.
    pub pin_missing: bool,
}

/// Looks at the address in the settings and at the ports each server uses by default.
pub async fn detect(setting: &Setting) -> Found {
    let config = laravel::config().section::<Nexus>().clone();
    let smtp_port = config.mailpit_smtp_port;
    let mailpit = format!(
        "http://{}:{}",
        config.mailpit_host, config.mailpit_http_port
    );

    let own = setting
        .mail_url
        .as_deref()
        .map(normalized)
        .filter(|url| !url.is_empty());
    let mut urls = vec![normalized(&config.smtp4dev_url), normalized(&mailpit)];
    urls.extend(own);
    urls.sort();
    urls.dedup();

    // All at once: each that's down takes its whole time limit...
    let mut found: Vec<Server> =
        futures_util::future::join_all(urls.iter().map(|url| identify(url, smtp_port)))
            .await
            .into_iter()
            .flatten()
            .collect();
    found.sort_by_key(|server| (server.kind as u8, server.url.clone()));

    let pinned = setting
        .mail_pin
        .as_deref()
        .map(|pin| found.iter().find(|server| server.key() == pin));

    Found {
        active: pinned.flatten().or(found.first()).cloned(),
        pin_missing: matches!(pinned, Some(None)),
        all: found,
    }
}

fn normalized(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');

    if url.is_empty() || url.starts_with("http://") || url.starts_with("https://") {
        url.to_owned()
    } else {
        format!("http://{url}")
    }
}

/// Tells the servers apart by endpoints only they have. Something else may be listening: on macOS
/// port 5000 is AirPlay's.
async fn identify(url: &str, smtp_port: u16) -> Option<Server> {
    let host = laravel::http::client::reqwest::Url::parse(url)
        .ok()?
        .host_str()?
        .to_owned();
    let (smtp4dev, mailpit, mailhog) = tokio::join!(
        json(url, "/api/version"),
        json(url, "/api/v1/info"),
        json(url, "/api/v2/messages?limit=1")
    );

    let has = |value: &Option<Value>, keys: [&str; 2]| {
        value
            .as_ref()
            .is_some_and(|value| keys.iter().all(|key| value.get(key).is_some()))
    };
    let (kind, smtp_port) = if has(&smtp4dev, ["version", "infoVersion"]) {
        let server = json(url, "/api/server").await;
        let port = server
            .as_ref()
            .and_then(|server| server.get("port")?.as_u64())
            .and_then(|port| port.try_into().ok());
        (Kind::Smtp4dev, port.unwrap_or(25))
    } else if has(&mailpit, ["Version", "Database"]) {
        (Kind::Mailpit, smtp_port)
    } else if has(&mailhog, ["items", "total"]) {
        (Kind::Mailhog, smtp_port)
    } else {
        return None;
    };

    Some(Server {
        kind,
        url: url.to_owned(),
        smtp_host: host,
        smtp_port,
    })
}

async fn json(url: &str, path: &str) -> Option<Value> {
    let request: PendingRequest = laravel::http::client::get(format!("{url}{path}"));

    request
        .accept_json()
        .timeout(750.milliseconds())
        .ensure_successful()
        .await
        .ok()?
        .json()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_accepted_the_way_people_type_them() {
        assert_eq!(normalized(" localhost:8025/ "), "http://localhost:8025");
        assert_eq!(normalized("https://mail.test"), "https://mail.test");
        assert_eq!(normalized("  "), "");
    }
}
