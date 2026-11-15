#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

fn main() {
    if dolores_server::run_worker_if_requested() {
        return;
    }
    dolores_sidecar_lib::configure_linux_window_backend();
    dolores_sidecar_lib::init_tracing();
    dolores_sidecar_lib::run();
}
