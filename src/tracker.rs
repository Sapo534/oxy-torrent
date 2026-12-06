use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use serde_bencode::value::Value;
use tokio::net::UdpSocket;

use crate::BoxError;

/// Peer id announced to trackers and used in handshakes.
pub const PEER_ID: &[u8; 20] = b"-RT0001-123456789012";

/// User agent sent to HTTP trackers. Some trackers reject requests without one.
pub const USER_AGENT: &str = "Oxy-Torrent/0.3.0";

const CONNECT_MAGIC: u64 = 0x41727101980;
const MAX_PEERS: usize = 2000;

/// Extract `host:port` from a `udp://` tracker URL.
fn udp_host(url: &str) -> Result<&str, BoxError> {
    let rest = url.strip_prefix("udp://").ok_or("not a udp tracker url")?;
    let host = rest.split('/').next().unwrap_or(rest);
    if host.is_empty() {
        return Err("empty udp tracker host".into());
    }
    Ok(host)
}

fn parse_compact_peers(compact: &[u8]) -> Vec<SocketAddrV4> {
    compact
        .chunks_exact(6)
        .take(MAX_PEERS)
        .filter_map(|c| {
            let port = u16::from_be_bytes([c[4], c[5]]);
            (port != 0).then(|| SocketAddrV4::new(Ipv4Addr::new(c[0], c[1], c[2], c[3]), port))
        })
        .collect()
}

/// Announce over UDP (BEP 15) and return the peer list.
pub async fn announce_udp(
    url: &str,
    info_hash: [u8; 20],
    left: u64,
    port: u16,
) -> Result<Vec<SocketAddrV4>, BoxError> {
    let host = udp_host(url)?;
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.connect(host).await?;

    let transaction_id: u32 = rand::random();
    let mut buf = [0u8; 4096];

    // Step 1: connect request.
    let mut connect = Vec::with_capacity(16);
    connect.extend_from_slice(&CONNECT_MAGIC.to_be_bytes());
    connect.extend_from_slice(&0u32.to_be_bytes());
    connect.extend_from_slice(&transaction_id.to_be_bytes());
    socket.send(&connect).await?;

    let len = tokio::time::timeout(Duration::from_secs(5), socket.recv(&mut buf)).await??;
    if len < 16 {
        return Err("short udp connect response".into());
    }
    let action = u32::from_be_bytes(buf[0..4].try_into().unwrap());
    let reply_id = u32::from_be_bytes(buf[4..8].try_into().unwrap());
    if action != 0 || reply_id != transaction_id {
        return Err("invalid udp connect response".into());
    }
    let connection_id: [u8; 8] = buf[8..16].try_into().unwrap();

    // Step 2: announce request.
    let mut announce = Vec::with_capacity(98);
    announce.extend_from_slice(&connection_id);
    announce.extend_from_slice(&1u32.to_be_bytes());
    announce.extend_from_slice(&transaction_id.to_be_bytes());
    announce.extend_from_slice(&info_hash);
    announce.extend_from_slice(PEER_ID);
    announce.extend_from_slice(&0u64.to_be_bytes()); // downloaded
    announce.extend_from_slice(&left.to_be_bytes());
    announce.extend_from_slice(&0u64.to_be_bytes()); // uploaded
    announce.extend_from_slice(&0u32.to_be_bytes()); // event: none
    announce.extend_from_slice(&0u32.to_be_bytes()); // ip: default
    announce.extend_from_slice(&rand::random::<u32>().to_be_bytes());
    announce.extend_from_slice(&(-1i32).to_be_bytes()); // num_want: default
    announce.extend_from_slice(&port.to_be_bytes());
    socket.send(&announce).await?;

    let len = tokio::time::timeout(Duration::from_secs(5), socket.recv(&mut buf)).await??;
    if len < 20 {
        return Err("short udp announce response".into());
    }
    let action = u32::from_be_bytes(buf[0..4].try_into().unwrap());
    let reply_id = u32::from_be_bytes(buf[4..8].try_into().unwrap());
    if action != 1 || reply_id != transaction_id {
        return Err("invalid udp announce response".into());
    }

    Ok(parse_compact_peers(&buf[20..len]))
}

fn value_str(value: &Value) -> Option<&str> {
    match value {
        Value::Bytes(bytes) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

fn value_port(value: &Value) -> Option<u16> {
    match value {
        Value::Int(port) => u16::try_from(*port).ok(),
        _ => None,
    }
}

/// Announce over HTTP(S) and decode both compact and dictionary peer lists.
pub async fn announce_http(
    url: &str,
    info_hash: [u8; 20],
    left: u64,
    port: u16,
) -> Result<Vec<SocketAddrV4>, BoxError> {
    let separator = if url.contains('?') { '&' } else { '?' };
    let request = format!(
        "{url}{separator}info_hash={}&peer_id={}&port={port}&uploaded=0&downloaded=0&left={left}&compact=1",
        urlencoding::encode_binary(&info_hash),
        urlencoding::encode_binary(PEER_ID),
    );

    let client = reqwest::Client::builder().user_agent(USER_AGENT).build()?;
    let body = client
        .get(&request)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let value: Value = serde_bencode::from_bytes(&body)?;
    let Value::Dict(dict) = value else {
        return Err("tracker response is not a dictionary".into());
    };

    if let Some(reason) = dict.get(b"failure reason".as_slice()).and_then(value_str) {
        return Err(format!("tracker failure: {reason}").into());
    }

    let peers = match dict.get(b"peers".as_slice()) {
        Some(Value::Bytes(compact)) => parse_compact_peers(compact),
        Some(Value::List(entries)) => entries
            .iter()
            .take(MAX_PEERS)
            .filter_map(|entry| {
                let Value::Dict(peer) = entry else { return None };
                let ip = peer.get(b"ip".as_slice()).and_then(value_str)?;
                let port = peer.get(b"port".as_slice()).and_then(value_port)?;
                match format!("{ip}:{port}").parse::<SocketAddr>() {
                    Ok(SocketAddr::V4(addr)) => Some(addr),
                    _ => None,
                }
            })
            .collect(),
        _ => Vec::new(),
    };

    Ok(peers)
}

#[cfg(test)]
mod tests {
    use super::parse_compact_peers;

    #[test]
    fn parses_compact_peers() {
        // 1.2.3.4:6881, 5.6.7.8:51413
        let compact = [1, 2, 3, 4, 0x1a, 0xe1, 5, 6, 7, 8, 0xc8, 0xd5];
        let peers = parse_compact_peers(&compact);
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].to_string(), "1.2.3.4:6881");
        assert_eq!(peers[1].to_string(), "5.6.7.8:51413");
    }

    #[test]
    fn ignores_zero_port_and_truncated_tail() {
        let compact = [1, 2, 3, 4, 0, 0, 9, 9];
        assert!(parse_compact_peers(&compact).is_empty());
    }
}
