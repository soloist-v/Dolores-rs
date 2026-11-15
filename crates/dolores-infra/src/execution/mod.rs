//! Isolated script execution shared by tools and installation workers.
mod brush;
mod interpreter;
mod lua;
mod output;
pub(crate) mod process;
mod runner;
mod worker;

pub(crate) use brush::{BrushBuiltins, run_brush};
pub use dolores_core::script::Interpreter;
pub use output::{OutputExcerpt, ProcessOutput};
pub use runner::{ScriptExecution, ScriptExecutor, ScriptResult};

/// Application entry point, before logging, GUI setup or a Tokio runtime.
pub fn run_worker_if_requested() -> bool {
    worker::run_worker_if_requested() || crate::installers::run_worker_if_requested()
}

#[cfg(test)]
mod tests;
