use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use app::models::{MailpitMode, Setting};
use app::services::mail::{self, Kind, Server, mailpit};
use app::testing::app;
use laravel::http::client::{self, HttpFake};
use laravel::model::update;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MIME: &str =
    "From: Shop <shop@example.com>\r\nTo: ann@example.com\r\nSubject: Hi\r\n\r\nHello";

fn smtp4dev() -> HttpFake {
    client::fake()
        .with(
            "http://127.0.0.1:5000/api/version",
            json!({ "version": "3.9", "infoVersion": "3.9.1" }),
        )
        .with(
            "http://127.0.0.1:5000/api/server",
            json!({ "port": 2525, "isRunning": true }),
        )
        .with(
            "http://127.0.0.1:5000/api/mailboxes",
            json!([{ "name": "Default" }]),
        )
}

#[laravel::test(app = app)]
async fn smtp4dev_wins_and_brings_its_own_smtp_port() {
    let _fake = smtp4dev()
        .with(
            "http://127.0.0.1:8025/api/v1/info",
            json!({ "Version": "v1", "Database": "x" }),
        )
        .with("*", client::response().status(404));

    let found = mail::detect(&Setting::current().await.unwrap()).await;

    assert_eq!(
        found
            .all
            .iter()
            .map(|server| server.kind)
            .collect::<Vec<_>>(),
        [Kind::Smtp4dev, Kind::Mailpit]
    );
    assert_eq!(found.active.unwrap().smtp_port, 2525);
}

#[laravel::test(app = app)]
async fn a_pinned_server_wins_while_it_runs() {
    let _fake = smtp4dev()
        .with(
            "http://127.0.0.1:8025/api/v1/info",
            json!({ "Version": "v1", "Database": "x" }),
        )
        .with("*", client::response().status(404));
    let all = mail::detect(&Setting::current().await.unwrap()).await.all;

    mail::pin(Some(&all[1])).await.unwrap();
    let found = mail::detect(&Setting::current().await.unwrap()).await;
    assert_eq!(
        (found.active, found.pin_missing),
        (Some(all[1].clone()), false)
    );

    let gone = Server {
        url: "http://127.0.0.1:9".into(),
        ..all[1].clone()
    };
    mail::pin(Some(&gone)).await.unwrap();
    let found = mail::detect(&Setting::current().await.unwrap()).await;
    assert_eq!(
        (found.active, found.pin_missing),
        (Some(all[0].clone()), true)
    );
}

#[laravel::test(app = app)]
async fn something_else_on_the_port_is_not_a_mail_server() {
    let _fake = client::fake().with("*", json!({ "version": "AirTunes" }));

    assert_eq!(
        mail::detect(&Setting::current().await.unwrap()).await,
        mail::Found::default()
    );
}

#[laravel::test(app = app)]
async fn smtp4dev_messages_are_listed_in_both_of_its_shapes() {
    let message = json!({
        "id": "a1", "subject": "Hi", "from": "Shop <shop@example.com>", "to": ["ann@example.com", "Bo <bo@example.com>"],
        "receivedDate": "2026-12-22T10:00:00.123", "isUnread": true,
    });
    let server = Server {
        kind: Kind::Smtp4dev,
        url: "http://127.0.0.1:5000".into(),
        smtp_host: "127.0.0.1".into(),
        smtp_port: 25,
    };
    for page in [
        json!([message]),
        json!({ "results": [message], "rowCount": 1 }),
    ] {
        let _fake = smtp4dev().with("http://127.0.0.1:5000/api/messages*", page);

        let [listed] = server.messages().await.unwrap().try_into().unwrap();

        assert_eq!(
            (listed.from.name.as_str(), listed.to[1].address.as_str()),
            ("Shop", "bo@example.com")
        );
        assert!(!listed.read && listed.date.is_some());
    }
}

#[laravel::test(app = app)]
async fn mailhog_headers_are_decoded_and_what_was_opened_is_remembered() {
    let _fake = client::fake()
        .with("http://127.0.0.1:8025/api/v1/messages/m1/download", MIME)
        .with(
            "http://127.0.0.1:8025/api/v2/messages*",
            json!({ "total": 1, "items": [{
                "ID": "m1", "Created": "2026-12-22T10:00:00.5+01:00",
                "From": { "Mailbox": "shop", "Domain": "example.com" }, "To": [{ "Mailbox": "ann", "Domain": "example.com" }],
                "Content": { "Headers": { "Subject": ["=?utf-8?Q?Caf=C3=A9?="] } },
            }] }),
        );
    let server = Server {
        kind: Kind::Mailhog,
        url: "http://127.0.0.1:8025".into(),
        smtp_host: "127.0.0.1".into(),
        smtp_port: 1025,
    };

    let [listed] = server.messages().await.unwrap().try_into().unwrap();
    assert_eq!(
        (
            listed.subject.as_str(),
            listed.from.address.as_str(),
            listed.read
        ),
        ("Café", "shop@example.com", false)
    );
    assert_eq!(listed.to[0].address, "ann@example.com");

    assert_eq!(
        server.message("m1").await.unwrap().text.as_deref(),
        Some("Hello")
    );
    assert!(
        !server.messages().await.unwrap()[0].read,
        "reading alone doesn't mark it"
    );
    server.mark_read("m1").await.unwrap();
    assert!(server.messages().await.unwrap()[0].read);
}

async fn send(port: u16) {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    let body = format!("{MIME}\r\n.\r\n");
    for command in [
        "HELO x\r\n",
        "MAIL FROM:<shop@example.com>\r\n",
        "RCPT TO:<ann@example.com>\r\n",
        "DATA\r\n",
        &body,
        "QUIT\r\n",
    ] {
        stream
            .get_mut()
            .write_all(command.as_bytes())
            .await
            .unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with(['2', '3']), "{command} {line}");
    }
}

/// `cargo test --test mail -- --ignored` downloads Mailpit and runs it on other ports than usual.
#[laravel::test(app = real_app)]
#[ignore = "downloads Mailpit"]
async fn a_real_mailpit() {
    mailpit::download(|_| ()).await.unwrap();
    assert!(mailpit::installed().is_some());
    let mut setting = Setting::current().await.unwrap();
    update!(setting {
        mailpit_mode: MailpitMode::Nexus
    })
    .await
    .unwrap();

    let server = mail::current()
        .await
        .unwrap()
        .active
        .expect("Mailpit was started");
    assert_eq!((server.kind, server.smtp_port), (Kind::Mailpit, 11025));

    let changes = Arc::new(AtomicU32::new(0));
    let seen = Arc::clone(&changes);
    tokio::spawn(mail::watch(server.clone(), move || {
        seen.fetch_add(1, Ordering::SeqCst) < 100
    }));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = changes.load(Ordering::SeqCst);
    send(server.smtp_port).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        changes.load(Ordering::SeqCst) > before,
        "the new message was announced"
    );

    let [listed] = server.messages().await.unwrap().try_into().unwrap();
    assert_eq!(
        (
            listed.subject.as_str(),
            listed.from.name.as_str(),
            listed.read
        ),
        ("Hi", "Shop", false)
    );
    assert_eq!(
        server
            .message(&listed.id)
            .await
            .unwrap()
            .text
            .as_deref()
            .map(str::trim),
        Some("Hello")
    );
    assert!(
        !server.messages().await.unwrap()[0].read,
        "reading alone doesn't mark it"
    );
    server.mark_read(&listed.id).await.unwrap();
    assert!(server.messages().await.unwrap()[0].read);
    server.delete_all().await.unwrap();
    assert!(server.messages().await.unwrap().is_empty());

    mailpit::remove().await.unwrap();
    assert!(mailpit::installed().is_none());
    assert!(mail::current().await.unwrap().active.is_none());
}

fn real_app() -> laravel::Application {
    app::configure_in(&app::testing::data_dir())
        .with_env("NEXUS_MAILPIT_SMTP_PORT", "11025")
        .with_env("NEXUS_MAILPIT_HTTP_PORT", "18025")
        .with_env("NEXUS_SMTP4DEV_URL", "http://127.0.0.1:18026")
        .create()
}
