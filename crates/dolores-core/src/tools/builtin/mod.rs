pub mod current_time;
pub mod delete_path;
pub mod edit_file;
pub mod glob;
pub mod list_files;
pub mod patch_file;
pub mod read_file;
pub mod shell_command;
pub(super) mod utils;
pub mod write_file;

pub async fn create_builtin_workspace_tools(
    root: std::path::PathBuf,
) -> anyhow::Result<Vec<crate::tools::ToolSpec>> {
    tokio::fs::create_dir_all(&root).await?;
    let mut tools = Vec::new();
    tools.push(current_time::make(&root));
    tools.push(list_files::make(&root));
    tools.push(glob::make(&root));
    tools.push(read_file::make(&root));
    tools.push(write_file::make(&root));
    tools.push(edit_file::make(&root));
    tools.push(patch_file::make(&root));
    tools.push(delete_path::make(&root));
    tools.push(shell_command::make(&root));
    Ok(tools)
}
