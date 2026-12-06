use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha1::{Digest, Sha1};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::net::{TcpListener, TcpStream};

use crate::manager::{AppState, DownloadManager};
use crate::peer::peer_worker;
use crate::torrent::{info_hash, safe_file_name, Torrent};
use crate::tracker::{announce_http, announce_udp, PEER_ID};
use crate::BoxError;

/// Verify already-downloaded pieces and report what is left.
///
/// Returns `(remaining piece indexes, finished count, finished bytes)`.
async fn check_existing_pieces(
    path: &Path,
    piece_length: usize,
    hashes: &[[u8; 20]],
    total_size: u64,
) -> (Vec<usize>, usize, u64) {
    let mut file = match File::open(path).await {
        Ok(file) => file,
        Err(_) => return ((0..hashes.len()).collect(), 0, 0),
    };

    let mut todo = Vec::new();
    let mut finished = 0usize;
    let mut finished_bytes = 0u64;

    for (index, hash) in hashes.iter().enumerate() {
        let offset = index as u64 * piece_length as u64;
        let remaining = total_size.saturating_sub(offset);
        let piece_len = if index == hashes.len() - 1 {
            remaining as usize
        } else {
            piece_length
        };
        let mut buf = vec![0u8; piece_len];
        let ok = file.seek(SeekFrom::Start(offset)).await.is_ok()
            && file.read_exact(&mut buf).await.is_ok()
            && Sha1::digest(&buf).as_slice() == hash;
        if ok {
            finished += 1;
            finished_bytes += piece_len as u64;
        } else {
            todo.push(index);
        }
    }

    (todo, finished, finished_bytes)
}

/// Register a parsed torrent and spawn its download workers.
pub async fn start_torrent(data: Vec<u8>, state: Arc<AppState>) -> Result<(), BoxError> {
    let torrent: Torrent = serde_bencode::from_bytes(&data)?;
    let hash = info_hash(&data).map_err(std::io::Error::other)?;

    if state
        .torrents
        .lock()
        .unwrap()
        .iter()
        .any(|t| t.info_hash == hash)
    {
        return Ok(());
    }

    let relative_path = safe_file_name(&torrent.info.name).map_err(std::io::Error::other)?;
    let download_dir = state.download_dir.lock().unwrap().clone();
    tokio::fs::create_dir_all(&download_dir).await?;
    let save_path = Path::new(&download_dir).join(&relative_path);
    if let Some(parent) = save_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    tokio::fs::create_dir_all("session").await?;
    let session_path = format!("session/{}.torrent", hex::encode(hash));
    tokio::fs::write(&session_path, &data).await?;

    let total_pieces = torrent.piece_count();
    if total_pieces == 0 {
        return Err("torrent has no pieces".into());
    }
    let total_size = torrent.total_size();
    let piece_length = torrent.info.piece_length.max(1) as usize;
    let hashes = Arc::new(torrent.piece_hashes());

    let (todo, finished, finished_bytes) =
        check_existing_pieces(&save_path, piece_length, &hashes, total_size).await;

    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&save_path)
        .await?;
    file.set_len(total_size).await?;
    drop(file);

    let manager = Arc::new(DownloadManager {
        id: rand::random(),
        info_hash: hash,
        file_name: torrent.info.name.clone(),
        save_path: save_path.to_string_lossy().into_owned(),
        session_path,
        pieces_todo: Mutex::new(todo),
        total_pieces,
        piece_length,
        total_size,
        finished_count: Mutex::new(finished),
        completed_bytes: Mutex::new(finished_bytes),
        bytes_downloaded: Mutex::new(finished_bytes),
        current_speed: Mutex::new(0),
        last_tick_bytes: Mutex::new(finished_bytes),
        last_tick_time: Mutex::new(Instant::now()),
        peer_count: Mutex::new(0),
        hashes: Arc::clone(&hashes),
        cancel: AtomicBool::new(false),
    });

    state.torrents.lock().unwrap().push(Arc::clone(&manager));

    // Speed ticker.
    let ticker = Arc::clone(&manager);
    tokio::spawn(async move {
        while !ticker.cancel.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            ticker.update_speed();
            if ticker.is_done() {
                break;
            }
        }
    });

    // Trackers.
    let port = state.listen_port;
    for url in torrent.trackers() {
        let torrent_state = Arc::clone(&manager);
        tokio::spawn(async move {
            if torrent_state.cancel.load(Ordering::Relaxed) {
                return;
            }
            let left = torrent_state.left_bytes();
            let peers = if url.starts_with("udp://") {
                announce_udp(&url, torrent_state.info_hash, left, port).await
            } else {
                announce_http(&url, torrent_state.info_hash, left, port).await
            };
            let peers = match peers {
                Ok(peers) => peers,
                Err(e) => {
                    eprintln!("tracker {url} failed: {e}");
                    return;
                }
            };

            for addr in peers {
                if torrent_state.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let peer_state = Arc::clone(&torrent_state);
                tokio::spawn(async move {
                    match TcpStream::connect(addr).await {
                        Ok(stream) => peer_worker(stream, peer_state, false).await,
                        Err(e) => eprintln!("cannot connect to {addr}: {e}"),
                    }
                });
            }
        });
    }

    Ok(())
}

/// Restore downloads saved in the `session/` directory.
pub async fn resume_sessions(state: Arc<AppState>) {
    let mut entries = match tokio::fs::read_dir("session").await {
        Ok(entries) => entries,
        Err(_) => {
            let _ = tokio::fs::create_dir_all("session").await;
            return;
        }
    };

    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        match tokio::fs::read(&path).await {
            Ok(data) => {
                if let Err(e) = start_torrent(data, Arc::clone(&state)).await {
                    eprintln!("failed to resume {}: {e}", path.display());
                }
            }
            Err(e) => eprintln!("failed to read {}: {e}", path.display()),
        }
    }
}

/// Accept inbound peer connections and hand them to the matching torrent.
pub async fn run_listener(listener: TcpListener, state: Arc<AppState>) {
    loop {
        let (mut stream, _) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                eprintln!("accept failed: {e}");
                continue;
            }
        };

        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let mut handshake = [0u8; 68];
            if tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut handshake))
                .await
                .is_err()
            {
                return;
            }
            if handshake[0] != 19 {
                return;
            }

            let mut hash = [0u8; 20];
            hash.copy_from_slice(&handshake[28..48]);
            let manager = state
                .torrents
                .lock()
                .unwrap()
                .iter()
                .find(|t| t.info_hash == hash)
                .cloned();
            let Some(manager) = manager else {
                return;
            };

            let mut response = Vec::with_capacity(68);
            response.push(19);
            response.extend_from_slice(b"BitTorrent protocol");
            response.extend_from_slice(&[0u8; 8]);
            response.extend_from_slice(&manager.info_hash);
            response.extend_from_slice(PEER_ID);
            if stream.write_all(&response).await.is_err() {
                return;
            }

            peer_worker(stream, manager, true).await;
        });
    }
}
