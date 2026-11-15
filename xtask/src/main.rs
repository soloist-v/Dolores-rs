mod artifacts;
mod browser;
mod build;
mod cli;
mod crx;
mod process;
mod runtimes;

use std::path::Path;

use clap::Parser;

use cli::{Cli, Task};

fn main() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask must be inside the workspace");
    match Cli::parse().task {
        Task::Build(args) => build::run(root, &args, env!("XTASK_HOST")),
        Task::Browser(args) => browser::run(root, &args, env!("XTASK_HOST")),
        Task::Runtimes(args) => {
            let target = args.target.as_deref().unwrap_or(env!("XTASK_HOST"));
            let target_dir = root.join("target");
            let runner = process::Runner { container: args.container.as_deref(), target_dir: &target_dir, offline: args.offline, dry_run: args.dry_run };
            let source = runtimes::prepare(root, target, &runner, args.refresh)?;
            let destination = root.join("dist").join(target).join(if args.debug {"debug"} else {"release"}).join("runtimes");
            if !args.dry_run {
                runtimes::publish(&source, &destination, target)?;
                runtimes::publish(&source, &target_dir.join(target).join(if args.debug {"debug"} else {"release"}).join("runtimes"), target)?;
            }
            println!("  runtimes: {}", destination.display());
            Ok(())
        }
    }
}
