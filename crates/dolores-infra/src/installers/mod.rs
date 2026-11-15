//! Host-owned installation jobs and managed resources.
mod archive;
mod builtin;
mod environment;
mod manager;
mod package;
mod paths;
use crate::execution::process;
pub(crate) mod store;
mod worker;

pub use builtin::BuiltinInstaller;
pub use dolores_core::installation::*;
pub use environment::{adopt_environment, resolve_environment};
pub use manager::{InstallationManager, InstallationOverview};
pub use paths::PortablePaths;
pub use store::InstallationStore;
pub use worker::run_worker_if_requested;

#[cfg(test)]
mod tests;
