mod agent;
mod app;
mod mcp;
mod tools;

pub use agent::{
    AgentConfig, AgentProfileConfig, DEFAULT_SYSTEM_PROMPT, InlineModelConfig, ModelRefConfig,
    builtin_agent_rules,
};
pub use app::{
    AppConfig, ConfigTemplateContext, load_app_config_with_context,
    normalize_windows_verbatim_path, render_config_template,
};
pub use mcp::McpConfig;
pub use tools::ToolsConfig;
