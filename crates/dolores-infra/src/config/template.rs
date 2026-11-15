use std::path::PathBuf;
use template_render::TemplateRender;

#[derive(Debug, Clone, TemplateRender)]
pub struct ConfigTemplateContext {
    pub runtime_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub data_home: PathBuf,
    pub mcp_servers_dir: PathBuf,
    pub session_dir: PathBuf,
    pub workspace: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> ConfigTemplateContext {
        ConfigTemplateContext {
            runtime_dir: PathBuf::from("/tmp/exe/runtimes"),
            workspace: PathBuf::from("/tmp/ws"),
            data_home: PathBuf::from("/tmp/dh"),
            mcp_servers_dir: PathBuf::from("/tmp/mcp"),
            session_dir: PathBuf::from("/tmp/sd"),
            exe_dir: PathBuf::from("/tmp/exe"),
        }
    }

    #[test]
    fn render_known_field() {
        assert_eq!(ctx().render("${workspace}/bin").unwrap(), "/tmp/ws/bin");
    }

    #[test]
    fn render_unknown_field_is_left_alone() {
        assert_eq!(
            ctx().render("${workspace}/${nope}/x").unwrap(),
            "/tmp/ws/${nope}/x"
        );
    }

    #[test]
    fn render_mixed() {
        let out = ctx().render("${exe_dir}/${workspace}/${nope}").unwrap();
        assert_eq!(out, "/tmp/exe//tmp/ws/${nope}");
    }

    #[test]
    fn render_mcp_servers_dir() {
        assert_eq!(
            ctx().render("${mcp_servers_dir}/server-id").unwrap(),
            "/tmp/mcp/server-id"
        );
    }

    #[test]
    fn get_field_returns_rendered_value() {
        assert_eq!(ctx().get_field("workspace").unwrap(), "/tmp/ws");
        assert_eq!(ctx().get_field("mcp_servers_dir").unwrap(), "/tmp/mcp");
        assert!(ctx().get_field("not_a_field").is_none());
    }

    #[test]
    fn render_all_processes_each_text() {
        let texts = vec![
            "${workspace}/a".to_string(),
            "${data_home}/b".to_string(),
            "${nope}".to_string(),
        ];
        let out = ctx().render_all(texts.iter()).unwrap();
        assert_eq!(out, vec!["/tmp/ws/a", "/tmp/dh/b", "${nope}"]);
    }
}
