mod agent;
mod template;
mod tools;

pub use agent::{DEFAULT_SYSTEM_PROMPT, IDENTITY, builtin_agent_rules};
pub use template::ConfigTemplateContext;
pub use tools::TOOLS_DIRS;
