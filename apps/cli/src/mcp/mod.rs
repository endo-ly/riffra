mod dispatch;
mod tools;

use crate::mcp::tools::{ToolDef, ToolSpec, build_tools};
use riffra_api::client::{self, HostDiscoveryRetryPolicy, HostSessionClient};
use riffra_control::ErrorCode;
use riffra_control::ProtocolError;
use riffra_control::RequestOrigin;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt};
use std::sync::Arc;

struct RiffraMcp {
    bridge: Arc<HostSessionClient>,
    tools: Vec<ToolSpec>,
}

impl RiffraMcp {
    fn new(bridge: Arc<HostSessionClient>) -> Result<Self, String> {
        let tools = build_tools()?;
        Ok(Self { bridge, tools })
    }

    fn tool(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.iter().find(|tool| tool.tool.name == name)
    }
}

impl ServerHandler for RiffraMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("riffra-mcp", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Controls a running Riffra Host. Use session_read.inspect for lightweight \
                 orientation, musical coordinates for arrangement-absolute notes, and \
                 session_edit.apply for atomic multi-command edits. Start Render or analysis \
                 jobs and follow them with job.wait. Track and Bus ids of a Score Project can be \
                 given as the instrument or bus name in the Score, such as riff or drums. \
                 The same Host accepts shell commands as riffra --attach COMMAND, where --wait \
                 returns a finished Job; riffra --help lists the main commands with their flags.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, rmcp::ErrorData> {
        let tools: Vec<Tool> = self.tools.iter().map(|tool| tool.tool.clone()).collect();
        Ok(ListToolsResult::with_all_items(tools)
            .with_ttl_ms(86_400_000)
            .with_cache_scope(CacheScope::Public))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let tool = self.tool(&request.name).ok_or_else(|| {
            rmcp::ErrorData::invalid_params(format!("unknown tool: {}", request.name), None)
        })?;
        let arguments = request.arguments.unwrap_or_default();
        let action = match tools::resolve_action(tool.definition, &arguments) {
            Ok(action) => action,
            Err(message) => {
                return Ok(dispatch::tool_error(
                    ProtocolError::new(ErrorCode::InvalidRequest, message)
                        .with_details(serde_json::json!({ "path": "/action" })),
                )
                .into());
            }
        };
        let Some(validator) = tool.action_validator_arc(action.action) else {
            return Ok(dispatch::tool_error(ProtocolError::new(
                ErrorCode::CommandFailed,
                format!(
                    "no input schema for {} action {}",
                    tool.tool.name,
                    action.action.unwrap_or("direct")
                ),
            ))
            .into());
        };
        let tool_definition: &'static ToolDef = tool.definition;
        let bridge = Arc::clone(&self.bridge);
        Ok(dispatch::execute(
            bridge,
            tool_definition,
            action.action,
            action.command,
            validator,
            arguments,
            context.ct,
        )
        .await
        .into())
    }
}

/// Runs the stdio MCP server against one discovered Riffra Host.
///
/// # Errors
/// Fails when discovery fails, the tool surface cannot be prepared, or the
/// MCP session ends abnormally.
pub(crate) fn run(host: Option<&str>) -> Result<(), String> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .without_time()
        .init();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("MCP runtime could not start: {error}"))?;
    runtime.block_on(run_session(host))
}

async fn run_session(host: Option<&str>) -> Result<(), String> {
    let selected =
        client::select_host(host, HostDiscoveryRetryPolicy::NONE).map_err(|error| error.message)?;
    tracing::info!(
        instance_id = selected.registration.instance_id,
        "connected to Riffra Host"
    );
    let bridge = Arc::new(HostSessionClient::from_discovery(
        selected,
        RequestOrigin::Agent,
    ));
    let server = RiffraMcp::new(Arc::clone(&bridge))?;
    let service = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|error| format!("MCP session could not start: {error}"))?;
    service
        .waiting()
        .await
        .map_err(|error| format!("MCP session failed: {error}"))?;
    Ok(())
}
