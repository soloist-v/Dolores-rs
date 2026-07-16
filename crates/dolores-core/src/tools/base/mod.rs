pub mod current_time;
pub mod delete_path;
pub mod edit_file;
pub mod glob;
pub mod list_files;
pub mod patch_file;
pub mod read_file;
pub mod search;
pub mod shell_command;
pub(super) mod utils;
pub mod write_file;

pub fn create_base_tools(root: &std::path::Path) -> Vec<crate::tools::ToolSpec> {
    let mut tools = Vec::new();
    tools.push(current_time::make(root));
    tools.push(list_files::make(root));
    tools.push(glob::make(root));
    tools.push(read_file::make(root));
    tools.push(write_file::make(root));
    tools.push(edit_file::make(root));
    tools.push(patch_file::make(root));
    tools.push(delete_path::make(root));
    tools.push(search::make(root));
    tools.push(shell_command::make(root));
    tools
}

// pub async fn create_base_tool(
//     root: std::path::PathBuf,
//     name: &str,
// ) -> anyhow::Result<crate::tools::ToolSpec> {
//     tokio::fs::create_dir_all(&root).await?;
//     let tool = match name {
//         current_time::NAME => current_time::make(&root),
//         list_files::NAME => list_files::make(&root),
//         glob::NAME => glob::make(&root),
//         read_file::NAME => read_file::make(&root),
//         write_file::NAME => write_file::make(&root),
//         edit_file::NAME => edit_file::make(&root),
//         patch_file::NAME => patch_file::make(&root),
//         delete_path::NAME => delete_path::make(&root),
//         search::NAME => search::make(&root),
//         shell_command::NAME => shell_command::make(&root),
//         _ => anyhow::bail!("unknown builtin tool '{}'", name),
//     };
//     Ok(tool)
// }
