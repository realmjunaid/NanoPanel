use std::path::Path;
use std::time::Duration;

use nanopanel_core::protocol::{read_frame, write_frame, AgentCommand, AgentResponse};
use tokio::net::UnixStream;

/// Send one typed command to the root agent.
pub async fn call(socket: &Path, cmd: &AgentCommand) -> anyhow::Result<AgentResponse> {
    let fut = async {
        let mut s = UnixStream::connect(socket).await?;
        write_frame(&mut s, cmd).await?;
        let r: AgentResponse = read_frame(&mut s).await?;
        anyhow::Ok(r)
    };
    tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .map_err(|_| anyhow::anyhow!("root agent did not answer in time"))?
}
