use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::time::{Instant, interval_at, sleep, sleep_until, timeout};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as Frame;

use super::{Kind, Server};

/// A queued job may send ten messages at once, which should refresh the inbox once.
const QUIET: Duration = Duration::from_millis(250);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// smtp4dev drops a client that's silent for about 30 seconds.
const PING: Duration = Duration::from_secs(15);
/// SignalR ends each JSON message with this.
const SEPARATOR: char = '\u{1e}';

/// Calls `changed` when the inbox may have changed, until it returns `false`.
///
/// It's also called after every connection, because mail may have arrived in between.
pub async fn watch(server: Server, mut changed: impl FnMut() -> bool) {
    let mut wait = Duration::from_secs(1);

    loop {
        let connected = Instant::now();
        if !listen(&server, &mut changed).await {
            return;
        }
        // One that lasted was a good one, so start over...
        if connected.elapsed() > LONGEST_WAIT {
            wait = Duration::from_secs(1);
        }
        sleep(wait).await;
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// Returns `false` when `changed` did.
async fn listen(server: &Server, changed: &mut impl FnMut() -> bool) -> bool {
    let Ok(Ok((mut socket, _))) =
        timeout(Duration::from_secs(5), connect_async(server.events_url())).await
    else {
        return true;
    };
    let signalr = server.kind == Kind::Smtp4dev;
    if signalr
        && socket
            .send(Frame::text(format!(
                "{{\"protocol\":\"json\",\"version\":1}}{SEPARATOR}"
            )))
            .await
            .is_err()
    {
        return true;
    }

    let mut ping = interval_at(Instant::now() + PING, PING);
    let mut report_at = Some(Instant::now());
    loop {
        tokio::select! {
            () = sleep_until(report_at.unwrap_or_else(Instant::now)), if report_at.is_some() => {
                report_at = None;
                if !changed() {
                    return false;
                }
            }
            _ = ping.tick(), if signalr => {
                if socket.send(Frame::text(format!("{{\"type\":6}}{SEPARATOR}"))).await.is_err() {
                    return true;
                }
            }
            frame = socket.next() => match frame {
                Some(Ok(Frame::Text(text))) => {
                    if !signalr || announces_messages(&text) {
                        report_at = Some(Instant::now() + QUIET);
                    }
                }
                Some(Ok(Frame::Close(_)) | Err(_)) | None => return true,
                Some(Ok(_)) => {}
            }
        }
    }
}

fn announces_messages(text: &str) -> bool {
    text.split(SEPARATOR)
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .any(|frame| {
            frame["type"] == 1
                && frame["target"]
                    .as_str()
                    .is_some_and(|target| target.eq_ignore_ascii_case("messagesChanged"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_message_changes_count() {
        assert!(announces_messages(
            "{}\u{1e}{\"type\":1,\"target\":\"messageschanged\",\"arguments\":[]}\u{1e}"
        ));
        assert!(!announces_messages(
            "{\"type\":1,\"target\":\"serverchanged\"}\u{1e}"
        ));
        assert!(!announces_messages("{\"type\":6}\u{1e}"));
    }
}
