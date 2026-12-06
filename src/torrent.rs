use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::path::{Component, Path, PathBuf};

/// A parsed `.torrent` file.
#[derive(Debug, Deserialize, Clone)]
pub struct Torrent {
    pub announce: String,
    #[serde(rename = "announce-list")]
    pub announce_list: Option<Vec<Vec<String>>>,
    pub info: Info,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Info {
    pub name: String,
    #[serde(rename = "piece length")]
    pub piece_length: i64,
    pub pieces: serde_bytes::ByteBuf,
    pub length: Option<i64>,
    pub files: Option<Vec<File>>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct File {
    pub length: i64,
    // Used once multi-file layout is implemented.
    #[allow(dead_code)]
    pub path: Vec<String>,
}

impl Torrent {
    /// Total length of all content described by the torrent.
    pub fn total_size(&self) -> u64 {
        if let Some(len) = self.info.length {
            return len.max(0) as u64;
        }
        self.info
            .files
            .as_ref()
            .map(|files| files.iter().map(|f| f.length.max(0) as u64).sum())
            .unwrap_or(0)
    }

    /// Number of SHA-1 piece hashes in the metadata.
    pub fn piece_count(&self) -> usize {
        self.info.pieces.len() / 20
    }

    /// Split the raw piece hashes into fixed-size arrays.
    pub fn piece_hashes(&self) -> Vec<[u8; 20]> {
        (0..self.piece_count())
            .map(|i| {
                let mut hash = [0u8; 20];
                hash.copy_from_slice(&self.info.pieces[i * 20..(i + 1) * 20]);
                hash
            })
            .collect()
    }

    /// All distinct tracker URLs, primary announce first.
    pub fn trackers(&self) -> Vec<String> {
        let mut trackers = vec![self.announce.clone()];
        if let Some(list) = &self.announce_list {
            for tier in list {
                trackers.extend(tier.iter().cloned());
            }
        }
        trackers.retain(|t| !t.is_empty());
        trackers.dedup();
        trackers
    }
}

/// Compute the canonical info hash from the raw `info` dictionary bytes.
///
/// Re-serializing the parsed `Info` is unsafe: unknown keys (`private`, `source`,
/// `md5sum`, ...) would be dropped and the hash would no longer match the
/// tracker's.
pub fn info_hash(data: &[u8]) -> Result<[u8; 20], String> {
    let info = extract_info_dict(data).ok_or("torrent is missing an `info` dictionary")?;
    Ok(Sha1::digest(info).into())
}

/// Turn a torrent-provided name into a safe relative path, rejecting traversal.
pub fn safe_file_name(name: &str) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("unsafe torrent name: {name}"))
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err("empty torrent name".to_string());
    }
    Ok(out)
}

/// Locate the raw byte range of the top-level `info` value.
fn extract_info_dict(data: &[u8]) -> Option<&[u8]> {
    if *data.first()? != b'd' {
        return None;
    }
    let mut i = 1;
    while *data.get(i)? != b'e' {
        let (key_end, key) = read_bencode_string(data, i)?;
        let value_start = key_end;
        let value_end = skip_value(data, value_start)?;
        if key == b"info" {
            return Some(&data[value_start..value_end]);
        }
        i = value_end;
    }
    None
}

/// Read a bencoded byte string: `<len>:<bytes>`.
fn read_bencode_string(data: &[u8], start: usize) -> Option<(usize, &[u8])> {
    let rest = data.get(start..)?;
    let colon = rest.iter().position(|&b| b == b':')?;
    let len: usize = std::str::from_utf8(&rest[..colon]).ok()?.parse().ok()?;
    let bytes_start = start + colon + 1;
    let bytes_end = bytes_start.checked_add(len)?;
    if bytes_end > data.len() {
        return None;
    }
    Some((bytes_end, &data[bytes_start..bytes_end]))
}

/// Return the index just past the bencoded value starting at `start`.
fn skip_value(data: &[u8], start: usize) -> Option<usize> {
    match *data.get(start)? {
        b'i' => {
            let end = data[start..].iter().position(|&b| b == b'e')? + start;
            Some(end + 1)
        }
        b'l' => {
            let mut i = start + 1;
            while *data.get(i)? != b'e' {
                i = skip_value(data, i)?;
            }
            Some(i + 1)
        }
        b'd' => {
            let mut i = start + 1;
            while *data.get(i)? != b'e' {
                i = skip_value(data, i)?;
                i = skip_value(data, i)?;
            }
            Some(i + 1)
        }
        b'0'..=b'9' => read_bencode_string(data, start).map(|(end, _)| end),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &[u8] = b"d6:lengthi3e4:name1:x12:piece lengthi4e6:pieces20:aaaaaaaaaaaaaaaaaaaae";

    fn with_top_level(extra: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"d");
        if !extra.is_empty() {
            data.extend_from_slice(extra);
        }
        data.extend_from_slice(b"4:info");
        data.extend_from_slice(INFO);
        data.extend_from_slice(b"e");
        data
    }

    #[test]
    fn extracts_raw_info_dict() {
        let data = with_top_level(b"");
        assert_eq!(extract_info_dict(&data).unwrap(), INFO);
    }

    #[test]
    fn info_hash_hashes_raw_info_bytes() {
        let plain = with_top_level(b"");
        // Unknown keys outside `info` must not affect the hash.
        let with_extra = with_top_level(b"7:privatei1e");
        assert_eq!(info_hash(&plain).unwrap(), info_hash(&with_extra).unwrap());
        assert_eq!(info_hash(&plain).unwrap(), Sha1::digest(INFO).as_slice());
    }

    #[test]
    fn rejects_path_traversal() {
        assert!(safe_file_name("../evil.sh").is_err());
        assert!(safe_file_name("/etc/passwd").is_err());
        assert!(safe_file_name("..").is_err());
        assert!(safe_file_name("").is_err());
    }

    #[test]
    fn accepts_plain_names() {
        assert_eq!(
            safe_file_name("ubuntu.iso").unwrap(),
            PathBuf::from("ubuntu.iso")
        );
        assert_eq!(
            safe_file_name("./ubuntu.iso").unwrap(),
            PathBuf::from("ubuntu.iso")
        );
    }

    #[test]
    fn total_size_and_trackers() {
        let torrent: Torrent = serde_bencode::from_bytes(
            b"d8:announce8:http://x13:announce-listll8:http://xee4:infod6:lengthi3e4:name1:x12:piece lengthi4e6:pieces20:aaaaaaaaaaaaaaaaaaaeee",
        )
        .unwrap();
        assert_eq!(torrent.total_size(), 3);
        assert_eq!(torrent.piece_count(), 1);
        assert_eq!(torrent.trackers(), vec!["http://x".to_string()]);
    }
}
