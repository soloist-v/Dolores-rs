use crate::tools::base::{current_time, list_files, read_file, shell_command};
use crate::tools::conversation::search;
use sqlx::SqlitePool;

pub async fn create_recovery_tools(
    root: &std::path::Path,
    conversation_pool: SqlitePool,
) -> anyhow::Result<Vec<crate::tools::ToolSpec>> {
    tokio::fs::create_dir_all(root).await?;
    let mut tools = Vec::new();
    tools.push(current_time::make(root));
    tools.push(list_files::make(root));
    tools.push(crate::tools::base::glob::make(root));
    tools.push(read_file::make(root));
    tools.push(shell_command::make(root));
    tools.push(search::make(conversation_pool));
    Ok(tools)
}
