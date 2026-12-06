mod config;
mod engine;
mod manager;
mod peer;
mod torrent;
mod tracker;
mod ui;

use std::sync::{Arc, Mutex};

use config::AppConfig;
use manager::AppState;

/// Shared error type used across the application modules.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

fn main() -> gtk4::glib::ExitCode {
    let config = AppConfig::load();

    // Bind an ephemeral port so trackers announce the port we actually listen on.
    let std_listener = match std::net::TcpListener::bind(("0.0.0.0", 0)) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("failed to bind listener: {e}");
            return gtk4::glib::ExitCode::FAILURE;
        }
    };
    if let Err(e) = std_listener.set_nonblocking(true) {
        eprintln!("failed to configure listener: {e}");
        return gtk4::glib::ExitCode::FAILURE;
    }
    let listen_port = match std_listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(e) => {
            eprintln!("failed to read listener address: {e}");
            return gtk4::glib::ExitCode::FAILURE;
        }
    };

    let state = Arc::new(AppState {
        torrents: Mutex::new(vec![]),
        download_dir: Mutex::new(config.download_dir),
        listen_port,
    });

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("failed to start async runtime: {e}");
            return gtk4::glib::ExitCode::FAILURE;
        }
    };
    let handle = runtime.handle().clone();

    // Inbound peer listener.
    let listener_state = Arc::clone(&state);
    runtime.spawn(async move {
        match tokio::net::TcpListener::from_std(std_listener) {
            Ok(listener) => engine::run_listener(listener, listener_state).await,
            Err(e) => eprintln!("failed to start listener: {e}"),
        }
    });

    // Restore previous session.
    let resume_state = Arc::clone(&state);
    runtime.spawn(async move { engine::resume_sessions(resume_state).await });

    let code = ui::run(state, handle);
    drop(runtime);
    code
}
