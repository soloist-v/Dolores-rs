use std::path::PathBuf;
use template_render::TemplateRender;

#[derive(Debug, Clone, TemplateRender)]
pub struct Ctx {
    pub workspace: PathBuf,
    pub data_home: PathBuf,
    #[template(as_display)]
    pub session_id: String,
    #[template_skip]
    pub secret: String,
    pub count: u32,
    #[template(as_display)]
    pub note: String,
}

fn main() {
    let ctx = Ctx {
        workspace: PathBuf::from("/tmp/ws"),
        data_home: PathBuf::from("/tmp/dh"),
        session_id: "abc".into(),
        secret: "should-never-render".into(),
        count: 42,
        note: "hello".into(),
    };

    // PathBuf fields use Display (via .display())
    assert_eq!(ctx.get_field("workspace").as_deref(), Some("/tmp/ws"));
    assert_eq!(ctx.get_field("data_home").as_deref(), Some("/tmp/dh"));

    // String with as_display = no surrounding quotes
    assert_eq!(ctx.get_field("session_id").as_deref(), Some("abc"));
    assert_eq!(ctx.get_field("note").as_deref(), Some("hello"));

    // u32 default uses Debug — primitives have no Debug quoting
    // for plain numeric prints, so "{}" and {:?} look the same.
    assert_eq!(ctx.get_field("count").as_deref(), Some("42"));

    // template_skip fields are invisible
    assert!(ctx.get_field("secret").is_none());

    // Unknown fields are invisible (same code path)
    assert!(ctx.get_field("nope").is_none());

    // Full render() integrates everything
    let rendered = ctx
        .render("ws=${workspace} sid=${session_id} count=${count} unk=${nope}")
        .unwrap();
    assert_eq!(rendered, "ws=/tmp/ws sid=abc count=42 unk=${nope}");

    // render_all() processes a batch
    let texts = vec!["${workspace}".to_string(), "${count}".to_string()];
    let out = ctx.render_all(texts.iter()).unwrap();
    assert_eq!(out, vec!["/tmp/ws", "42"]);

    println!("all assertions passed");
}
