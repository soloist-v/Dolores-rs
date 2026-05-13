use crate::client::PfsClient;
use colored::Colorize;
use pfs_common::protocol::*;
use pfs_common::types::{format_pid, Pid, ProcessState};

pub async fn run(server_addr: &str, proc_base: &str, pid: Pid) -> anyhow::Result<()> {
    let req = StatusRequest {
        proc_base: proc_base.to_string(),
        pid,
    };

    let mut client = PfsClient::connect(server_addr).await?;
    let resp: StatusResponse = client.request(TYPE_STATUS_REQ, &req).await?;

    match resp.info {
        Some(info) => {
            let status_str = match info.state {
                ProcessState::Running => "running".green(),
                ProcessState::Exited => "exited".dimmed(),
                ProcessState::Killed => "killed".red(),
                ProcessState::Error => "error".red(),
            };

            println!("Process {} ({})", format_pid(info.pid), info.name);
            println!("  Status:    {}", status_str);
            if let Some(code) = info.exit_code {
                println!("  Exit code: {code}");
            }
            println!("  OS PID:    {}", info.os_pid);
            println!("  Command:   {}", info.command.join(" "));
            println!("  Proc base: {}", info.proc_base);
            println!("  Directory: {}", info.proc_dir);
            println!("  Started:   {}", info.start_time.to_rfc3339());
            if let Some(end) = info.end_time {
                println!("  Ended:     {}", end.to_rfc3339());
            }
        }
        None => {
            eprintln!(
                "Process {} not found for proc_base '{proc_base}'",
                format_pid(pid)
            );
            std::process::exit(1);
        }
    }

    Ok(())
}
