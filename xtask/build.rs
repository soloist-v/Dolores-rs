fn main() {
    println!(
        "cargo:rustc-env=XTASK_HOST={}",
        std::env::var("HOST").unwrap()
    );
}
