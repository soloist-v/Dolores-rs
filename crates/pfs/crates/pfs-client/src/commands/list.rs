use crate::client::PfsClient;
use chrono::Utc;
use colored::Colorize;
use pfs_common::protocol::*;
use pfs_common::types::format_pid;

pub async fn run(server_addr: &str, proc_base: Option<&str>, json: bool) -> anyhow::Result<()> {
    let req = ListRequest {
        proc_base: proc_base.map(|s| s.to_string()),
    };

    let mut client = PfsClient::connect(server_addr).await?;
    let resp: ListResponse = client.request(TYPE_LIST_REQ, &req).await?;

    if json {
        println!("{}", serde_json::to_string_pretty(&resp.processes)?);
        return Ok(());
    }

    if resp.processes.is_empty() {
        println!("No processes found.");
        return Ok(());
    }

    // Table header
    println!(
        "{:<32} {:<15} {:<30} {:<40} {:<20} {:<20} {:<10}",
        "PID", "NAME", "COMMAND", "PROC_BASE", "STATUS", "STARTED", "UPTIME"
    );
    println!("{}", "-".repeat(166));

    for p in &resp.processes {
        let command_str = p.command.join(" ");
        let command_display = if command_str.len() > 28 {
            format!("{}...", &command_str[..25])
        } else {
            command_str
        };

        let base_display = ellipsis_chars(&p.proc_base, 40);

        let status_str = match p.state {
            pfs_common::types::ProcessState::Running => "running".green().to_string(),
            pfs_common::types::ProcessState::Exited => {
                format!("exit({})", p.exit_code.unwrap_or(-1))
                    .dimmed()
                    .to_string()
            }
            pfs_common::types::ProcessState::Killed => "killed".red().to_string(),
            pfs_common::types::ProcessState::Error => "error".red().to_string(),
        };

        let uptime = if p.end_time.is_some() {
            "done".to_string()
        } else {
            let dur = Utc::now().signed_duration_since(p.start_time);
            let secs = dur.num_seconds();
            if secs < 60 {
                format!("{secs}s")
            } else if secs < 3600 {
                format!("{}m {}s", secs / 60, secs % 60)
            } else {
                format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
            }
        };

        let started = p.start_time.format("%Y-%m-%d %H:%M").to_string();

        println!(
            "{:<32} {:<15} {:<30} {:<40} {:<20} {:<20} {:<10}",
            format_pid(p.pid),
            p.name,
            command_display,
            base_display,
            status_str,
            started,
            uptime
        );
    }

    Ok(())
}

fn ellipsis_chars(s: &str, max_chars: usize) -> String {
    let n = s.chars().count();
    if n <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    s.chars().take(keep).collect::<String>() + "..."
}
