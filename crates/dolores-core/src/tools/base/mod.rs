use crate::tools::core::handler::ToolHandler;

pub mod apply_patch;
pub mod current_time;
pub mod delete_path;
pub mod edit_file;
pub mod glob;
pub mod list_files;
mod process_output;
pub mod read_file;
pub mod search;
pub mod shell_command;
pub(super) mod utils;
pub mod write_file;

pub fn create_base_tools(root: &std::path::Path) -> Vec<Box<dyn ToolHandler>> {
    let mut tools = Vec::new();
    tools.push(current_time::make());
    tools.push(list_files::make(root));
    tools.push(glob::make(root));
    tools.push(read_file::make(root));
    tools.push(write_file::make(root));
    tools.push(edit_file::make(root));
    tools.push(apply_patch::make(root));
    tools.push(delete_path::make(root));
    tools.push(search::make(root));
    tools.push(shell_command::make(root));
    tools
}
