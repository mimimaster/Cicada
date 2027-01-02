#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

fn main() {
    #[cfg(target_os = "windows")]
    if cicada::platform::tun_windows::maybe_run_service_from_args() {
        return;
    }

    if cicada::ai::engine_bridge::maybe_run_scan_helper_from_args() {
        return;
    }

    if let Err(err) = cicada::ui::shell::run_app() {
        eprintln!("[cicada] fatal: {err}");
        std::process::exit(1);
    }
}
