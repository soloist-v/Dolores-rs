mod agent;
mod template;
mod tools;

pub use agent::{builtin_agent_rules, DEFAULT_SYSTEM_PROMPT, IDENTITY};
pub use template::ConfigTemplateContext;
pub use tools::TOOLS_DIRS;
