//! Per-session append-only conversation log. Product metadata and execution
//! observations have explicit tables; messages contain only dialogue facts.
pub mod codec;
pub mod configuration;
pub mod facts;
pub mod files;
pub mod input_sources;
pub mod file_changes;
pub(crate) mod legacy_codec;
pub mod maintenance;
mod migrate_files;
pub mod migration;
pub mod preview;
pub mod reader;
pub mod records;
pub mod resources;
pub mod run;
pub mod schema;
pub mod snapshots;

pub use records::{ConversationData, MessageType};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod migration_tests;

#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod cooperation_tests;

#[cfg(test)]
mod input_sources_tests;
