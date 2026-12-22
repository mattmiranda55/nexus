use laravel::console::command;

/// Serve the logs and mail to an agent over MCP, on standard input and output.
#[command("mcp:serve")]
pub async fn mcp_serve() -> laravel::Result<()> {
    crate::mcp::serve(tokio::io::stdin(), tokio::io::stdout()).await
}
