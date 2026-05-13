use crate::client::PfsClient;
use pfs_common::protocol::*;

pub async fn status(server_addr: &str) -> anyhow::Result<()> {
    // Try to connect to the server
    match PfsClient::connect(server_addr).await {
        Ok(_) => {
            println!("Server is running at {server_addr}");
            // List all processes as a quick status check
            let mut client = PfsClient::connect(server_addr).await?;
            let req = ListRequest { proc_base: None };
            let resp: ListResponse = client.request(TYPE_LIST_REQ, &req).await?;
            println!("Total processes: {}", resp.processes.len());
            let running = resp
                .processes
                .iter()
                .filter(|p| p.state == pfs_common::types::ProcessState::Running)
                .count();
            println!("Running: {running}");
        }
        Err(e) => {
            println!("Server is NOT running at {server_addr}");
            println!("Error: {e}");
            std::process::exit(1);
        }
    }

    Ok(())
}
