#![windows_subsystem = "windows"]

mod config;
mod engine;
mod manager;
mod peer;
mod torrent;
mod tracker;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use config::AppConfig;
use manager::AppState;

/// Shared error type used across the application modules.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = AppConfig::load();

    // Bind an ephemeral port so trackers announce the port we actually listen on.
    let std_listener = std::net::TcpListener::bind(("0.0.0.0", 0))?;
    std_listener.set_nonblocking(true)?;
    let listen_port = std_listener.local_addr()?.port();

    let state = Arc::new(AppState {
        torrents: Mutex::new(vec![]),
        download_dir: Mutex::new(config.download_dir.clone()),
        listen_port,
    });

    let ui = AppWindow::new()?;
    let ui_handle = ui.as_weak();

    let runtime = tokio::runtime::Runtime::new()?;
    let _runtime_guard = runtime.enter();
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

    // Periodic UI refresh.
    let ui_state = Arc::clone(&state);
    let ui_weak = ui_handle.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let rows: Vec<TorrentUiData> = ui_state
            .torrents
            .lock()
            .unwrap()
            .iter()
            .map(|t| t.get_ui_data())
            .collect();
        if ui_weak
            .upgrade_in_event_loop(move |ui| {
                ui.set_torrent_list(slint::ModelRc::new(slint::VecModel::from(rows)));
            })
            .is_err()
        {
            break;
        }
    });

    // Add torrent.
    ui.on_add_torrent_clicked({
        let state = Arc::clone(&state);
        let handle = handle.clone();
        move || {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("Torrent", &["torrent"])
                .pick_file()
            else {
                return;
            };
            match std::fs::read(path) {
                Ok(data) => {
                    let state = Arc::clone(&state);
                    handle.spawn(async move {
                        if let Err(e) = engine::start_torrent(data, state).await {
                            eprintln!("failed to add torrent: {e}");
                        }
                    });
                }
                Err(e) => eprintln!("failed to read torrent: {e}"),
            }
        }
    });

    // Change download directory.
    ui.on_change_dir_clicked({
        let state = Arc::clone(&state);
        let ui_weak = ui_handle.clone();
        move || {
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            let path = path.display().to_string();
            *state.download_dir.lock().unwrap() = path.clone();
            AppConfig { download_dir: path.clone() }.save();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_download_path(path.into());
            }
        }
    });

    // Delete torrent: stop workers, then remove its data and session file.
    ui.on_delete_torrent_clicked({
        let state = Arc::clone(&state);
        move |id| {
            let removed = {
                let mut torrents = state.torrents.lock().unwrap();
                torrents
                    .iter()
                    .position(|t| t.id == id as u32)
                    .map(|pos| torrents.remove(pos))
            };
            if let Some(manager) = removed {
                manager.cancel.store(true, Ordering::Relaxed);
                let save_path = manager.save_path.clone();
                let session_path = manager.session_path.clone();
                handle.spawn_blocking(move || {
                    let _ = std::fs::remove_file(save_path);
                    let _ = std::fs::remove_file(session_path);
                });
            }
        }
    });

    ui.set_download_path(state.download_dir.lock().unwrap().clone().into());
    ui.run()?;
    Ok(())
}
