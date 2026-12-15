use rmcp::{
    ServerHandler,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::json;

use crate::agent_ipc::{AgentEndpoint, AgentReply, AgentRequest};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListProjectsParams {
    limit: Option<u32>,
    cursor: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetProjectStatusParams {
    project_id: String,
}

pub struct AgentMcp {
    endpoint: Option<AgentEndpoint>,
}

#[tool_router]
impl AgentMcp {
    pub fn configured() -> Self {
        Self {
            endpoint: AgentEndpoint::configured().ok(),
        }
    }

    async fn request(&self, request: AgentRequest) -> AgentReply {
        match &self.endpoint {
            Some(endpoint) => endpoint.request(request).await,
            None => AgentReply::Unavailable,
        }
    }

    #[tool(
        description = "List trusted Devpulse projects explicitly shared with agents.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_projects(
        &self,
        Parameters(params): Parameters<ListProjectsParams>,
    ) -> CallToolResult {
        match self
            .request(AgentRequest::ListProjects {
                limit: params.limit,
                cursor: params.cursor,
            })
            .await
        {
            AgentReply::ListProjects(page) => CallToolResult::structured(json!(page)),
            _ => unavailable(),
        }
    }

    #[tool(
        description = "Read saved status observations for one shared Devpulse project.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_project_status(
        &self,
        Parameters(params): Parameters<GetProjectStatusParams>,
    ) -> CallToolResult {
        match self
            .request(AgentRequest::GetProjectStatus {
                project_id: params.project_id,
            })
            .await
        {
            AgentReply::GetProjectStatus(status) => CallToolResult::structured(json!(status)),
            AgentReply::ProjectUnavailable => {
                CallToolResult::structured_error(json!({"code":"project_unavailable"}))
            }
            _ => unavailable(),
        }
    }
}

#[tool_handler]
impl ServerHandler for AgentMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("devpulse-mcp", env!("CARGO_PKG_VERSION")),
        )
    }
}

fn unavailable() -> CallToolResult {
    CallToolResult::structured_error(json!({"code":"unavailable"}))
}
