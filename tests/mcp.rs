use app::services::projects;
use app::testing::{app, data_dir};
use laravel::http::client;
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};

/// A client that speaks the protocol by hand, over the same bytes an agent would send.
struct Client {
    input: WriteHalf<DuplexStream>,
    output: Lines<BufReader<ReadHalf<DuplexStream>>>,
    sent: u32,
}

impl Client {
    async fn connect() -> Self {
        let (ours, theirs) = tokio::io::duplex(64 * 1024);
        let (read, write) = tokio::io::split(theirs);
        laravel::task::spawn(async { app::mcp::serve(read, write).await.unwrap() });
        let (read, input) = tokio::io::split(ours);
        let mut client = Self {
            input,
            output: BufReader::new(read).lines(),
            sent: 0,
        };
        let info = json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } });
        client.request("initialize", info).await;
        client
            .write(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;

        client
    }

    async fn write(&mut self, message: Value) {
        self.input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.sent += 1;
        self.write(
            json!({ "jsonrpc": "2.0", "id": self.sent, "method": method, "params": params }),
        )
        .await;
        let answer: Value =
            serde_json::from_str(&self.output.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(answer["id"], self.sent);

        answer["result"].clone()
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, String> {
        let result = self
            .request(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            )
            .await;
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();

        if result["isError"] == true {
            Err(text)
        } else {
            Ok(serde_json::from_str(&text).unwrap())
        }
    }
}

fn project(log: &str) -> std::path::PathBuf {
    let directory = data_dir();
    std::fs::create_dir_all(directory.join("storage/logs")).unwrap();
    std::fs::write(directory.join("artisan"), "").unwrap();
    std::fs::write(
        directory.join(".env"),
        "APP_KEY=secret\nMAIL_FROM_ADDRESS=\"shop@example.com\"\n",
    )
    .unwrap();
    std::fs::write(directory.join("storage/logs/laravel.log"), log).unwrap();
    directory
}

const LOG: &str = "[2026-12-22 10:00:00] local.INFO: started\n\
    [2026-12-22 10:00:01] local.ERROR: Payment failed\n#0 /app/Pay.php(12): pay()\n\
    [2026-12-22 10:00:02] local.INFO: done\n";

#[laravel::test(app = app)]
async fn every_tool_only_reads() {
    let tools = Client::connect()
        .await
        .request("tools/list", json!({}))
        .await;

    let tools = tools["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 5);
    assert!(
        tools
            .iter()
            .all(|tool| tool["annotations"]["readOnlyHint"] == true)
    );
}

#[laravel::test(app = app)]
async fn logs_are_read_from_the_open_project_or_a_named_one() {
    let one = projects::add(&project(LOG)).await.unwrap();
    projects::add(&project("[2026-12-22 09:00:00] local.INFO: other\n"))
        .await
        .unwrap();
    let mut client = Client::connect().await;

    let open = client.call("read_logs", json!({})).await.unwrap();
    assert_eq!(open["entries"][0]["message"], "other");

    let errors = client
        .call(
            "read_logs",
            json!({ "project": one.name, "level": "error" }),
        )
        .await
        .unwrap();
    assert_eq!(errors["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        (
            &errors["entries"][0]["message"],
            &errors["entries"][0]["detail_lines"]
        ),
        (&json!("Payment failed"), &json!(1))
    );

    let found = client
        .call(
            "read_logs",
            json!({ "project": one.path, "search": "pay.php", "details": true }),
        )
        .await
        .unwrap();
    assert_eq!(found["entries"][0]["details"], "#0 /app/Pay.php(12): pay()");
}

#[laravel::test(app = app)]
async fn only_logs_of_registered_projects_can_be_read() {
    let project = project(LOG);
    projects::add(&project).await.unwrap();
    let mut client = Client::connect().await;

    for arguments in [
        json!({ "file": "../../.env" }),
        json!({ "file": project.join(".env") }),
        json!({ "project": "/etc" }),
        json!({ "level": "loud" }),
    ] {
        let error = client
            .call("read_logs", arguments.clone())
            .await
            .unwrap_err();
        assert!(!error.contains("secret"), "{arguments} {error}");
    }
}

#[laravel::test(app = app)]
async fn emails_are_listed_by_project_and_read_without_marking_them() {
    let fake = client::fake()
        .with("http://127.0.0.1:8025/api/v1/info", json!({ "Version": "v1", "Database": "x" }))
        .with(
            "http://127.0.0.1:8025/api/v1/message/a/raw",
            "Subject: Hi\r\nFrom: shop@example.com\r\nContent-Type: text/html\r\n\r\n<h1>Hello</h1>",
        )
        .with(
            "http://127.0.0.1:8025/api/v1/messages*",
            json!({ "messages": [
                { "ID": "a", "Subject": "Hi", "From": { "Address": "Shop@example.com" }, "To": null, "Read": false },
                { "ID": "b", "Subject": "Hi", "From": { "Address": "other@example.com" }, "To": null, "Read": false },
            ] }),
        )
        .with("*", client::response().status(404));
    let project = projects::add(&project(LOG)).await.unwrap();
    let mut client = Client::connect().await;

    let listed = client
        .call(
            "list_emails",
            json!({ "project": project.name, "search": "hi" }),
        )
        .await
        .unwrap();
    assert_eq!(listed["emails"].as_array().unwrap().len(), 1);

    let email = client
        .call("read_email", json!({ "id": "a" }))
        .await
        .unwrap();
    assert_eq!(
        (&email["subject"], &email["body"]),
        (&json!("Hi"), &json!("# Hello"))
    );
    let source = client
        .call("read_email", json!({ "id": "a", "body": "source" }))
        .await
        .unwrap();
    assert!(source["body"].as_str().unwrap().starts_with("Subject: Hi"));
    fake.assert_not_sent(|request| request.method().as_str() != "GET");
}
