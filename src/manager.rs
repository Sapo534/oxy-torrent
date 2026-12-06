use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Immutable snapshot of a torrent, consumed by the UI.
pub struct TorrentSnapshot {
    pub id: u32,
    pub name: String,
    pub progress: f32,
    pub speed: String,
    pub peers: usize,
    pub status: &'static str,
}

/// Shared mutable state of the application, owned by the UI and worker tasks.
pub struct AppState {
    pub torrents: Mutex<Vec<Arc<DownloadManager>>>,
    pub download_dir: Mutex<String>,
    pub listen_port: u16,
}

/// Runtime state of a single torrent download.
pub struct DownloadManager {
    pub id: u32,
    pub info_hash: [u8; 20],
    pub file_name: String,
    pub save_path: String,
    pub session_path: String,
    pub pieces_todo: Mutex<Vec<usize>>,
    pub total_pieces: usize,
    pub piece_length: usize,
    pub total_size: u64,
    pub finished_count: Mutex<usize>,
    /// Exact number of verified bytes on disk, used for accurate `left`.
    pub completed_bytes: Mutex<u64>,
    pub bytes_downloaded: Mutex<u64>,
    pub current_speed: Mutex<u64>,
    pub last_tick_bytes: Mutex<u64>,
    pub last_tick_time: Mutex<Instant>,
    pub peer_count: Mutex<usize>,
    pub hashes: Arc<Vec<[u8; 20]>>,
    /// Set when the torrent is removed; workers poll this to stop.
    pub cancel: AtomicBool,
}

impl DownloadManager {
    pub fn is_done(&self) -> bool {
        *self.finished_count.lock().unwrap() >= self.total_pieces
    }

    /// Bytes still needed to complete the download (never underflows).
    pub fn left_bytes(&self) -> u64 {
        self.total_size
            .saturating_sub(*self.completed_bytes.lock().unwrap())
    }

    /// Recompute the current download speed once per second.
    pub fn update_speed(&self) {
        let now = Instant::now();
        let mut last_time = self.last_tick_time.lock().unwrap();
        let elapsed = now.duration_since(*last_time).as_secs_f32();
        if elapsed < 1.0 {
            return;
        }
        let mut last_bytes = self.last_tick_bytes.lock().unwrap();
        let current = *self.bytes_downloaded.lock().unwrap();
        let speed = (current.saturating_sub(*last_bytes) as f32 / elapsed) as u64;
        *self.current_speed.lock().unwrap() = speed;
        *last_bytes = current;
        *last_time = now;
    }

    /// Snapshot of this torrent for the UI list.
    pub fn get_ui_data(&self) -> TorrentSnapshot {
        let finished = *self.finished_count.lock().unwrap();
        let is_done = finished >= self.total_pieces;
        let progress = if self.total_pieces == 0 {
            100.0
        } else {
            (finished as f32 / self.total_pieces as f32) * 100.0
        };
        let speed = if is_done {
            0
        } else {
            *self.current_speed.lock().unwrap()
        };
        let peers = *self.peer_count.lock().unwrap();

        TorrentSnapshot {
            id: self.id,
            name: self.file_name.clone(),
            progress,
            speed: if speed > 1024 * 1024 {
                format!("{:.2} MB/s", speed as f32 / 1024.0 / 1024.0)
            } else {
                format!("{:.2} KB/s", speed as f32 / 1024.0)
            },
            peers,
            status: if is_done { "Ready" } else { "Downloading" },
        }
    }
}
