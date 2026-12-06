use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha1::{Digest, Sha1};
use tokio::fs::OpenOptions;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::net::TcpStream;

use crate::manager::DownloadManager;
use crate::tracker::PEER_ID;
use crate::BoxError;

const BLOCK_SIZE: usize = 16384;
const MAX_INFLIGHT: usize = 12;
/// Upper bound for a single peer message, to avoid unbounded allocations.
const MAX_MESSAGE_SIZE: u32 = 4 * 1024 * 1024;

/// Validate a `piece` message against the requested piece.
pub(crate) fn block_range(
    message_len: u32,
    index: u32,
    begin: u32,
    piece_index: u32,
    piece_len: usize,
) -> Result<Range<usize>, &'static str> {
    if message_len < 9 {
        return Err("piece message too short");
    }
    if index != piece_index {
        return Err("piece index mismatch");
    }
    let block_len = (message_len - 9) as usize;
    if block_len == 0 {
        return Err("empty block");
    }
    let begin = begin as usize;
    let end = begin.checked_add(block_len).ok_or("block range overflow")?;
    if end > piece_len {
        return Err("block outside piece");
    }
    Ok(begin..end)
}

/// Download a single piece from `stream`, requesting blocks in a pipeline.
async fn download_piece(
    stream: &mut TcpStream,
    piece_index: u32,
    piece_len: usize,
    hash: &[u8; 20],
    manager: &DownloadManager,
) -> Result<Vec<u8>, BoxError> {
    let mut data = vec![0u8; piece_len];
    let mut requested = 0usize;
    let mut received = 0usize;
    let mut inflight = 0usize;

    while received < piece_len {
        while inflight < MAX_INFLIGHT && requested < piece_len {
            let len = (piece_len - requested).min(BLOCK_SIZE);
            let mut request = Vec::with_capacity(17);
            request.extend_from_slice(&13u32.to_be_bytes());
            request.push(6); // request
            request.extend_from_slice(&piece_index.to_be_bytes());
            request.extend_from_slice(&(requested as u32).to_be_bytes());
            request.extend_from_slice(&(len as u32).to_be_bytes());
            stream.write_all(&request).await?;
            requested += len;
            inflight += 1;
        }

        let mut len_buf = [0u8; 4];
        stream.read_exact(&mut len_buf).await?;
        let message_len = u32::from_be_bytes(len_buf);
        if message_len == 0 {
            continue; // keep-alive
        }

        let id = stream.read_u8().await?;
        if id == 7 {
            let index = stream.read_u32().await?;
            let begin = stream.read_u32().await?;
            let range = block_range(message_len, index, begin, piece_index, piece_len)
                .map_err(|e| -> BoxError { e.into() })?;
            stream.read_exact(&mut data[range.clone()]).await?;
            received += range.len();
            inflight = inflight.saturating_sub(1);
            *manager.bytes_downloaded.lock().unwrap() += range.len() as u64;
        } else {
            let payload_len = message_len - 1;
            if payload_len > MAX_MESSAGE_SIZE {
                return Err("peer message too large".into());
            }
            let mut payload = vec![0u8; payload_len as usize];
            stream.read_exact(&mut payload).await?;
            if id == 0 {
                return Err("peer choked".into());
            }
        }
    }

    if Sha1::digest(&data).as_slice() == hash {
        Ok(data)
    } else {
        Err("piece hash mismatch".into())
    }
}

/// Keeps `peer_count` accurate even on early returns.
struct PeerGuard(Arc<DownloadManager>);

impl Drop for PeerGuard {
    fn drop(&mut self) {
        let mut count = self.0.peer_count.lock().unwrap();
        *count = count.saturating_sub(1);
    }
}

/// Handshake with a peer and download pieces until the queue is empty or the
/// torrent is cancelled.
///
/// For inbound connections the caller has already exchanged the handshake.
pub async fn peer_worker(mut stream: TcpStream, manager: Arc<DownloadManager>, is_inbound: bool) {
    let _ = stream.set_nodelay(true);

    if !is_inbound {
        let mut handshake = Vec::with_capacity(68);
        handshake.push(19);
        handshake.extend_from_slice(b"BitTorrent protocol");
        handshake.extend_from_slice(&[0u8; 8]);
        handshake.extend_from_slice(&manager.info_hash);
        handshake.extend_from_slice(PEER_ID);
        if stream.write_all(&handshake).await.is_err() {
            return;
        }

        let mut reply = [0u8; 68];
        match tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut reply)).await {
            Ok(Ok(_)) if reply[0] == 19 && &reply[28..48] == manager.info_hash.as_slice() => {}
            _ => return,
        }
    }

    // Interested.
    if stream.write_all(&[0, 0, 0, 1, 2]).await.is_err() {
        return;
    }

    // Wait for unchoke.
    let mut unchoked = false;
    let start = Instant::now();
    while start.elapsed().as_secs() < 15 {
        let mut len_buf = [0u8; 4];
        match tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut len_buf)).await {
            Ok(Ok(_)) => {}
            _ => break,
        }
        let message_len = u32::from_be_bytes(len_buf);
        if message_len == 0 {
            continue;
        }
        let id = stream.read_u8().await.unwrap_or(0);
        if id == 1 {
            unchoked = true;
            break;
        }
        let payload_len = message_len - 1;
        if payload_len > MAX_MESSAGE_SIZE {
            return;
        }
        let mut payload = vec![0u8; payload_len as usize];
        if stream.read_exact(&mut payload).await.is_err() {
            return;
        }
    }
    if !unchoked {
        return;
    }

    let mut file = match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&manager.save_path)
        .await
    {
        Ok(file) => file,
        Err(e) => {
            eprintln!("cannot open {}: {e}", manager.save_path);
            return;
        }
    };

    *manager.peer_count.lock().unwrap() += 1;
    let _guard = PeerGuard(Arc::clone(&manager));

    while !manager.cancel.load(Ordering::Relaxed) {
        let piece_index = { manager.pieces_todo.lock().unwrap().pop() };
        let Some(piece_index) = piece_index else {
            break;
        };

        let offset = piece_index * manager.piece_length;
        let piece_len = if piece_index == manager.total_pieces - 1 {
            (manager.total_size as usize).saturating_sub(offset)
        } else {
            manager.piece_length
        };

        match download_piece(
            &mut stream,
            piece_index as u32,
            piece_len,
            &manager.hashes[piece_index],
            &manager,
        )
        .await
        {
            Ok(data) => {
                let written = async {
                    file.seek(SeekFrom::Start(offset as u64)).await?;
                    file.write_all(&data).await?;
                    file.flush().await
                }
                .await;
                match written {
                    Ok(()) => {
                        *manager.completed_bytes.lock().unwrap() += piece_len as u64;
                        *manager.finished_count.lock().unwrap() += 1;
                        if manager.is_done() {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("failed to write piece {piece_index}: {e}");
                        manager.pieces_todo.lock().unwrap().push(piece_index);
                        break;
                    }
                }
            }
            Err(_) => {
                manager.pieces_todo.lock().unwrap().push(piece_index);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::block_range;

    #[test]
    fn accepts_valid_block() {
        assert_eq!(block_range(9 + 4, 0, 0, 0, 4).unwrap(), 0..4);
        assert_eq!(block_range(9 + 2, 7, 2, 7, 4).unwrap(), 2..4);
    }

    #[test]
    fn rejects_short_message() {
        assert!(block_range(8, 0, 0, 0, 4).is_err());
    }

    #[test]
    fn rejects_wrong_piece_index() {
        assert!(block_range(9 + 4, 1, 0, 0, 4).is_err());
    }

    #[test]
    fn rejects_out_of_bounds_block() {
        assert!(block_range(9 + 5, 0, 0, 0, 4).is_err());
        assert!(block_range(9 + 4, 0, 2, 0, 4).is_err());
        assert!(block_range(9, 0, 0, 0, 4).is_err());
    }
}
