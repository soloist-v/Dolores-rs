fn main() {
    if std::env::var_os("CARGO_FEATURE_CLI").is_some()
        && std::env::var_os("CARGO_PRIMARY_PACKAGE").is_some()
    {
        embed_resource::compile("fnm-manifest.rc", embed_resource::NONE);
    }
}
