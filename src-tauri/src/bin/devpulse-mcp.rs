#[cfg(windows)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    use devpulse_desktop::agent_mcp::AgentMcp;
    use rmcp::{ServiceExt, transport::stdio};
    use std::process::ExitCode;

    let Ok(service) = AgentMcp::configured().serve(stdio()).await else {
        return ExitCode::FAILURE;
    };
    if service.waiting().await.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Devpulse MCP helper is available only on Windows.");
    std::process::ExitCode::FAILURE
}
