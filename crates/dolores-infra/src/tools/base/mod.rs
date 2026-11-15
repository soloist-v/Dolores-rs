pub mod current_time;
pub mod delete_path;
pub mod edit_file;
pub mod execute_script;
pub mod glob;
pub mod file_mutation;
pub mod list_files;
pub mod read_file;
mod script_cwd;
pub mod search;
pub(super) mod utils;
pub mod write_file;

pub fn create_base_tools(
    root: &std::path::Path,
    data_home: &crate::storage::DataHome,
    session: Option<crate::storage::SessionStore>,
) -> anyhow::Result<Vec<crate::tools::Tool>> {
    create_base_tools_with_runtimes(root, data_home, session, crate::runtimes::RuntimeLibrary::discover(&crate::utils::paths::current_exe_dir()?))
}
pub fn create_base_tools_with_runtimes(
    root: &std::path::Path,
    data_home: &crate::storage::DataHome,
    session: Option<crate::storage::SessionStore>,
    runtimes: crate::runtimes::RuntimeLibrary,
) -> anyhow::Result<Vec<crate::tools::Tool>> {
    let mut tools = Vec::new();
    tools.push(current_time::make());
    tools.push(list_files::make(root));
    tools.push(glob::make(root));
    tools.push(read_file::make(root));
    let files = file_mutation::FileMutationService::new(root.to_path_buf(), session);
    tools.push(write_file::make(files.clone()));
    tools.push(edit_file::make(files));
    tools.push(delete_path::make(root));
    tools.push(search::make(root));
    tools.push(execute_script::make_with_runtimes(root, data_home, runtimes)?);
    Ok(tools)
}
