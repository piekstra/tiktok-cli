//! The video file: its type, its length, and how it is cut into the chunks
//! TikTok's upload takes (Media Transfer Guide, docs/api.md).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use pk_cli_core::CliError;

/// The largest file TikTok takes.
pub const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Under this a file goes up whole (TikTok's "5 MB", read as decimal so a
/// chunk is never short of either reading).
const MIN_CHUNK: u64 = 5_000_000;

/// Up to this a file goes up whole too (TikTok's "64 MB", decimal, so a
/// chunk is never over either reading).
const MAX_SINGLE: u64 = 64_000_000;

/// The chunk size for a larger file. The last chunk takes the remainder,
/// so it is under twice this, inside TikTok's 128 MB.
const CHUNK: u64 = 10_000_000;

/// What is known about the file before anything is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Video {
    pub size: u64,
    pub content_type: &'static str,
    /// Seconds, when the container says (MP4 and MOV).
    pub duration_secs: Option<f64>,
}

/// Read what tiktok checks: the type from the extension, the size, and for
/// MP4 and MOV the duration in the movie header.
pub fn inspect(path: &Path) -> Result<Video, CliError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let content_type = match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => {
            return Err(CliError::Usage(format!(
                "{}: TikTok takes MP4, MOV or WebM",
                path.display()
            )))
        }
    };
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::NotFound(format!("{}: no such file", path.display()))
        } else {
            CliError::Other(format!("reading {}: {e}", path.display()))
        }
    })?;
    if !meta.is_file() {
        return Err(CliError::Usage(format!("{}: not a file", path.display())));
    }
    let size = meta.len();
    if size == 0 {
        return Err(CliError::Usage(format!(
            "{}: the file is empty",
            path.display()
        )));
    }
    if size > MAX_BYTES {
        return Err(CliError::Usage(format!(
            "{}: {size} bytes, over TikTok's 4 GB",
            path.display()
        )));
    }
    let duration_secs = if content_type == "video/webm" {
        None
    } else {
        let mut f = std::fs::File::open(path)
            .map_err(|e| CliError::Other(format!("opening {}: {e}", path.display())))?;
        mp4_duration(&mut f, size)
    };
    Ok(Video {
        size,
        content_type,
        duration_secs,
    })
}

/// The duration in an MP4/MOV `moov/mvhd` box, or `None` when the file has
/// none that reads.
pub fn mp4_duration<R: Read + Seek>(r: &mut R, size: u64) -> Option<f64> {
    let moov = find_box(r, 0, size, b"moov")?;
    let mvhd = find_box(r, moov.0, moov.1, b"mvhd")?;
    r.seek(SeekFrom::Start(mvhd.0)).ok()?;
    let mut version = [0u8; 4];
    r.read_exact(&mut version).ok()?;
    let (timescale, duration) = if version[0] == 1 {
        let mut b = [0u8; 28];
        r.read_exact(&mut b).ok()?;
        (
            u32::from_be_bytes(b[16..20].try_into().ok()?),
            u64::from_be_bytes(b[20..28].try_into().ok()?),
        )
    } else {
        let mut b = [0u8; 16];
        r.read_exact(&mut b).ok()?;
        (
            u32::from_be_bytes(b[8..12].try_into().ok()?),
            u64::from(u32::from_be_bytes(b[12..16].try_into().ok()?)),
        )
    };
    (timescale > 0).then(|| duration as f64 / f64::from(timescale))
}

/// The payload range `(start, end)` of the first box of `kind` between
/// `start` and `end`.
fn find_box<R: Read + Seek>(r: &mut R, start: u64, end: u64, kind: &[u8; 4]) -> Option<(u64, u64)> {
    let mut at = start;
    while at + 8 <= end {
        r.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 8];
        r.read_exact(&mut head).ok()?;
        let mut len = u64::from(u32::from_be_bytes(head[0..4].try_into().ok()?));
        let mut header = 8;
        if len == 1 {
            let mut big = [0u8; 8];
            r.read_exact(&mut big).ok()?;
            len = u64::from_be_bytes(big);
            header = 16;
        } else if len == 0 {
            len = end - at;
        }
        if len < header || at + len > end {
            return None;
        }
        if &head[4..8] == kind {
            return Some((at + header, at + len));
        }
        at += len;
    }
    None
}

/// How a file of `size` bytes is sent: TikTok's `chunk_size` and
/// `total_chunk_count`, and each chunk's byte range (first and last,
/// inclusive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkPlan {
    pub chunk_size: u64,
    pub total_chunk_count: u64,
}

impl ChunkPlan {
    pub fn for_size(size: u64) -> ChunkPlan {
        if size <= MAX_SINGLE {
            return ChunkPlan {
                chunk_size: size,
                total_chunk_count: 1,
            };
        }
        ChunkPlan {
            chunk_size: CHUNK,
            // Rounded down: the remainder rides on the last chunk.
            total_chunk_count: size / CHUNK,
        }
    }

    /// The ranges, first and last byte of each, inclusive.
    pub fn ranges(&self, size: u64) -> Vec<(u64, u64)> {
        (0..self.total_chunk_count)
            .map(|i| {
                let first = i * self.chunk_size;
                let last = if i + 1 == self.total_chunk_count {
                    size - 1
                } else {
                    first + self.chunk_size - 1
                };
                (first, last)
            })
            .collect()
    }
}

/// A short file is still sent whole; `MIN_CHUNK` is the floor TikTok sets
/// on a chunk of a larger one, which `CHUNK` clears.
const _: () = assert!(CHUNK >= MIN_CHUNK && 2 * CHUNK <= 128_000_000);

/// Read `first..=last` of `path`.
pub fn read_range(path: &Path, first: u64, last: u64) -> Result<Vec<u8>, CliError> {
    let io = |e: std::io::Error| CliError::Other(format!("reading {}: {e}", path.display()));
    let mut f = std::fs::File::open(path).map_err(io)?;
    f.seek(SeekFrom::Start(first)).map_err(io)?;
    let mut buf = vec![0u8; (last - first + 1) as usize];
    f.read_exact(&mut buf).map_err(io)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A minimal MP4: `ftyp`, then `moov` holding an `mvhd` of `secs`
    /// seconds at timescale 1000, version `v`.
    fn tiny_mp4(secs: u32, v: u8) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&16u32.to_be_bytes());
        out.extend_from_slice(b"ftypisom");
        out.extend_from_slice(&[0, 0, 2, 0]);
        let mvhd_payload: Vec<u8> = if v == 1 {
            let mut p = vec![1, 0, 0, 0];
            p.extend_from_slice(&[0u8; 16]);
            p.extend_from_slice(&1000u32.to_be_bytes());
            p.extend_from_slice(&(u64::from(secs) * 1000).to_be_bytes());
            p
        } else {
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&[0u8; 8]);
            p.extend_from_slice(&1000u32.to_be_bytes());
            p.extend_from_slice(&(secs * 1000).to_be_bytes());
            p
        };
        let mvhd_len = 8 + mvhd_payload.len() as u32;
        let moov_len = 8 + mvhd_len;
        out.extend_from_slice(&moov_len.to_be_bytes());
        out.extend_from_slice(b"moov");
        out.extend_from_slice(&mvhd_len.to_be_bytes());
        out.extend_from_slice(b"mvhd");
        out.extend_from_slice(&mvhd_payload);
        out
    }

    #[test]
    fn the_duration_is_read_from_the_movie_header() {
        for v in [0, 1] {
            let bytes = tiny_mp4(12, v);
            let len = bytes.len() as u64;
            assert_eq!(mp4_duration(&mut Cursor::new(bytes), len), Some(12.0));
        }
        let junk = b"not a movie at all".to_vec();
        assert_eq!(mp4_duration(&mut Cursor::new(junk), 18), None);
    }

    #[test]
    fn chunks_follow_tiktoks_rules() {
        let small = ChunkPlan::for_size(4_194_304);
        assert_eq!(small.total_chunk_count, 1);
        assert_eq!(small.chunk_size, 4_194_304);
        assert_eq!(small.ranges(4_194_304), vec![(0, 4_194_303)]);
        let whole = ChunkPlan::for_size(64_000_000);
        assert_eq!(whole.total_chunk_count, 1);
        // The guide's own example: 50,000,123 bytes in 10,000,000-byte
        // chunks would be 5; over 64 MB, the remainder rides on the last.
        let big = ChunkPlan::for_size(150_000_123);
        assert_eq!(big.chunk_size, 10_000_000);
        assert_eq!(big.total_chunk_count, 15);
        let r = big.ranges(150_000_123);
        assert_eq!(r.len(), 15);
        assert_eq!(r[0], (0, 9_999_999));
        assert_eq!(r[14], (140_000_000, 150_000_122));
        assert!(r.windows(2).all(|w| w[0].1 + 1 == w[1].0));
    }

    #[test]
    fn inspect_checks_type_and_size() {
        let dir = std::env::temp_dir().join(format!("tiktok-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("loop.mp4");
        std::fs::write(&mp4, tiny_mp4(15, 0)).unwrap();
        let v = inspect(&mp4).unwrap();
        assert_eq!(v.content_type, "video/mp4");
        assert_eq!(v.duration_secs, Some(15.0));
        let gif = dir.join("loop.gif");
        std::fs::write(&gif, b"GIF89a").unwrap();
        assert_eq!(inspect(&gif).unwrap_err().exit_code(), 2);
        assert_eq!(inspect(&dir.join("gone.mp4")).unwrap_err().exit_code(), 4);
        let empty = dir.join("empty.mov");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(inspect(&empty).unwrap_err().exit_code(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
