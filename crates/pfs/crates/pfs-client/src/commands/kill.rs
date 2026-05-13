use crate::client::PfsClient;
use pfs_common::protocol::*;
use pfs_common::types::{format_pid, Pid};

pub async fn run(
    server_addr: &str,
    proc_base: &str,
    pid: Pid,
    signal: Option<String>,
) -> anyhow::Result<()> {
    let signal_num = signal.map(|s| parse_signal(&s));

    let req = KillRequest {
        proc_base: proc_base.to_string(),
        pid,
        signal: signal_num,
    };

    let mut client = PfsClient::connect(server_addr).await?;
    let resp: KillResponse = client.request(TYPE_KILL_REQ, &req).await?;

    if resp.ok {
        println!("Process {} killed", format_pid(pid));
    } else {
        eprintln!("Failed to kill process {} (not found)", format_pid(pid));
        std::process::exit(1);
    }

    Ok(())
}

fn parse_signal(s: &str) -> i32 {
    // Accept both names and numbers
    match s.to_uppercase().as_str() {
        "SIGTERM" | "TERM" | "15" => 15,
        "SIGKILL" | "KILL" | "9" => 9,
        "SIGINT" | "INT" | "2" => 2,
        "SIGHUP" | "HUP" | "1" => 1,
        "SIGQUIT" | "QUIT" | "3" => 3,
        "SIGUSR1" | "USR1" | "10" => 10,
        "SIGUSR2" | "USR2" | "12" => 12,
        _ => s.parse::<i32>().unwrap_or(15),
    }
}
