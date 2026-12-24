//! The permission tool a provider calls before it changes anything. It only relays: every
//! decision is made in Devpulse, and every failure here is a denial.
use std::sync::Arc;

use rmcp::{
    ServerHandler,
    model::{
        CallToolResult, ContentBlock, Implementation, JsonObject, ServerCapabilities, ServerConfig,
    },
    tool, tool_handler, tool_router,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::approval_ipc::{Answer, ApprovalEndpoint, ApprovalRequest};

pub const PIPE_VARIABLE: &str = "DEVPULSE_APPROVAL_PIPE";
pub const RUN_VARIABLE: &str = "DEVPULSE_APPROVAL_RUN";

pub struct ApprovalMcp {
    devpulse: Option<(ApprovalEndpoint, Uuid)>,
}

#[tool_router]
impl ApprovalMcp {
    pub fn configured() -> Self {
        let devpulse = || {
            let endpoint = ApprovalEndpoint::named(&std::env::var(PIPE_VARIABLE).ok()?).ok()?;
            Some((endpoint, std::env::var(RUN_VARIABLE).ok()?.parse().ok()?))
        };
        Self {
            devpulse: devpulse(),
        }
    }

    #[tool(
        description = "Ask the Devpulse user to allow or deny one action.",
        input_schema = input_schema()
    )]
    async fn decide(&self, arguments: JsonObject) -> CallToolResult {
        let reply = match self.ask(arguments).await {
            Ok(Answer::Allow) => json!({"behavior": "allow"}),
            Ok(Answer::Deny(message)) => json!({"behavior": "deny", "message": message}),
            Err(message) => json!({"behavior": "deny", "message": message}),
        };
        CallToolResult::success(vec![ContentBlock::text(reply.to_string())])
    }

    async fn ask(&self, arguments: JsonObject) -> Result<Answer, &'static str> {
        let unavailable = "Devpulse is not available to approve this.";
        let (endpoint, run_id) = self.devpulse.as_ref().ok_or(unavailable)?;
        // Parsed here because an unreadable request must be denied, not reported as an error.
        let Ok(request) = serde_json::from_value(Value::Object(arguments)) else {
            // Devpulse must know that something was denied, but its answer cannot change that.
            let _ = endpoint.ask(*run_id, ApprovalRequest::unreadable()).await;
            return Err("Devpulse could not read this request.");
        };
        endpoint
            .ask(*run_id, request)
            .await
            .map_err(|_| unavailable)
    }
}

#[tool_handler]
impl ServerHandler for ApprovalMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("devpulse_approvals", env!("CARGO_PKG_VERSION")),
        )
    }
}

fn input_schema() -> Arc<JsonObject> {
    let schema = json!({
        "type": "object",
        "properties": {
            "tool_name": {"type": "string"},
            "input": {"type": "object"},
            "tool_use_id": {"type": "string"}
        },
        "required": ["tool_name", "input", "tool_use_id"],
        "additionalProperties": false
    });
    match schema {
        Value::Object(schema) => Arc::new(schema),
        _ => unreachable!("the schema above is an object"),
    }
}
