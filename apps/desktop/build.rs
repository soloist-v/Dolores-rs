#[cfg(windows)]
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/icon.ico");
    resource.set("FileDescription", "Dolores");
    resource.set("ProductName", "Dolores");
    resource
        .compile()
        .expect("failed to embed Dolores desktop Windows resources");
}

#[cfg(not(windows))]
fn main() {}
