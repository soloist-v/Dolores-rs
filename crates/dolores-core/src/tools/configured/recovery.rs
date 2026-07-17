use crate::storage::DataHome;
use crate::tools::base::{current_time, list_files, read_file, shell_command};
use crate::tools::conversation::search;

pub fn create_recovery_tools(
    root: &std::path::Path,
    session_id: String,
    data_home: DataHome,
) -> Vec<crate::tools::ToolSpec> {
    let mut tools = Vec::new();
    tools.push(current_time::make(root));
    tools.push(list_files::make(root));
    tools.push(crate::tools::base::glob::make(root));
    tools.push(read_file::make(root));
    tools.push(shell_command::make(root));
    tools.push(search::make(session_id, data_home));
    tools
}
