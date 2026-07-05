use std::path::PathBuf;
use template_render::TemplateRender;

#[derive(Debug, Clone, TemplateRender)]
pub struct ConfigTemplateContext {
    pub workspace: PathBuf,
    pub data_home: PathBuf,
    #[template(as_display)]
    pub session_id: String,
    pub session_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub private_dir: PathBuf,
    pub this_dir: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> ConfigTemplateContext {
        ConfigTemplateContext {
            workspace: PathBuf::from("/tmp/ws"),
            data_home: PathBuf::from("/tmp/dh"),
            session_id: "abc".into(),
            session_dir: PathBuf::from("/tmp/sd"),
            exe_dir: PathBuf::from("/tmp/exe"),
            private_dir: PathBuf::from("/tmp/priv"),
            this_dir: PathBuf::from("/tmp/this"),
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
        let out = ctx()
            .render("${exe_dir}/${workspace}/${nope}")
            .unwrap();
        assert_eq!(out, "/tmp/exe//tmp/ws/${nope}");
    }

    #[test]
    fn render_session_id_is_string() {
        // session_id uses #[template(as_display)] so it strips the
        // surrounding quotes that Debug would add.
        assert_eq!(ctx().render("sid=${session_id}").unwrap(), "sid=abc");
    }

    #[test]
    fn get_field_returns_rendered_value() {
        assert_eq!(ctx().get_field("workspace").unwrap(), "/tmp/ws");
        assert_eq!(ctx().get_field("session_id").unwrap(), "abc");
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