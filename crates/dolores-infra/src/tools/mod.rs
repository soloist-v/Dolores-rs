mod agent_input;
mod agent_plan;
pub mod base;
pub mod browser;
mod computer_control;
pub mod conversation;
mod core;
pub mod discovery;
pub mod mcp;
mod multimodal;
pub mod new_context;
pub mod pfs;
pub mod skills;
pub mod agent;
pub mod toolset;
mod websearch;

pub use agent_input::{AgentInputRequestStore, create_request_user_input_tool, validate_answer};
pub use agent_plan::create_update_plan_tool;
pub use computer_control::create_computer_control_tool;
pub use core::error::ToolError;
pub use core::handler::{
    SideEffect, ToolExecutionMode, ToolIcon, ToolIconTheme, ToolOrigin, ToolSchema,
};
pub use core::registry::{ToolOutput, ToolPresentationSnapshot, ToolView, to_json_schema};
pub use core::resolve_under_workspace_async;
pub use multimodal::create_multimodal_context_tools;
pub use skills::create_skill_tools;
pub use websearch::create_websearch_tool;

mod error;
mod tool;
pub use error::RuntimeError;
mod invocation;
mod plan;
pub mod resource;
pub mod runtime;
mod scope;
pub use invocation::Invocation;
pub use plan::RequestPlan;
pub use runtime::ToolRuntimeOwner;
pub use scope::{Scope, ScopeRuntimeSnapshot};
pub use tool::{
    ClientContract, ExecutionPolicy, Implementation, ProviderCapability, Tool, ToolExecutor,
    ToolMetadata,
};

#[cfg(test)]
mod runtime_tests;
