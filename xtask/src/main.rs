mod artifacts;
mod build;
mod cli;
mod process;

use std::path::Path;

use clap::Parser;

use cli::{Cli, Task};

fn main() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask must be inside the workspace");
    match Cli::parse().task {
        Task::Build(args) => build::run(root, &args, env!("XTASK_HOST")),
    }
}
