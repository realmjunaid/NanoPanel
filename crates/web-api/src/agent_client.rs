use std::path::Path;
use std::time::Duration;

use nanopanel_core::protocol::{read_frame_max, write_frame, AgentCommand, AgentResponse, MAX_RESPONSE};
use tokio::net::UnixStream;

/// Send one typed command to the root agent.
pub async fn call(socket: &Path, cmd: &AgentCommand) -> anyhow::Result<AgentResponse> {
    let fut = async {
        let mut s = UnixStream::connect(socket).await?;
        write_frame(&mut s, cmd).await?;
        let r: AgentResponse = read_frame_max(&mut s, MAX_RESPONSE).await?;
        anyhow::Ok(r)
    };
    tokio::time::timeout(Duration::from_secs(cmd.timeout_secs()), fut)
        .await
        .map_err(|_| anyhow::anyhow!("root agent did not answer in time"))?
}

/// Call the agent and turn its answer into an API result.
pub async fn call_api(socket: &Path, cmd: &AgentCommand) -> Result<AgentResponse, crate::error::ApiError> {
    use crate::error::ApiError;
    match call(socket, cmd).await {
        Ok(AgentResponse::Error { message }) => Err(ApiError::bad_request(message)),
        Ok(r) => Ok(r),
        Err(e) => {
            tracing::error!("root agent call failed: {e}");
            Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "agent_unavailable", "The root agent is not answering.")
                .hint("Run: sudo systemctl restart nanopanel-agent"))
        }
    }
}
