#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod k8s;
mod preferences;
mod theme;
mod ui;
mod updater;
mod views;

fn main() {
    updater::cleanup_old_binary();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    views::app::run_app();
}
