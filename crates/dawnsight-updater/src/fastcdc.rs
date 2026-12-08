//! Deterministic Normalized FastCDC chunker (Gear rolling hash + SHA-256).

use std::io::Read;

use sha2::{Digest, Sha256};

pub const DEFAULT_MIN_CHUNK: usize = 16 * 1024;
pub const DEFAULT_AVG_CHUNK: usize = 64 * 1024;
pub const DEFAULT_MAX_CHUNK: usize = 256 * 1024;

// Normalized FastCDC masks for 64 KiB average chunk size:
// 18 bits set in MASK_S (1 in 2^18 = 256 KiB probability before avg) and
// 14 bits set in MASK_L (1 in 2^14 = 16 KiB probability after avg).
pub const MASK_S: u64 = 0xFFFF_C000_0000_0000;
pub const MASK_L: u64 = 0xFFFC_0000_0000_0000;

const _: () = assert!(DEFAULT_MIN_CHUNK > 0);
const _: () = assert!(DEFAULT_MIN_CHUNK < DEFAULT_AVG_CHUNK);
const _: () = assert!(DEFAULT_AVG_CHUNK < DEFAULT_MAX_CHUNK);
const _: () = assert!(MASK_S.count_ones() == 18);
const _: () = assert!(MASK_L.count_ones() == 14);

const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

const fn build_gear_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut i = 0usize;
    while i < 256 {
        table[i] = splitmix64((i as u64).wrapping_add(0x4441_574E_5349_4748));
        i += 1;
    }
    table
}

const GEAR: [u64; 256] = build_gear_table();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkParams {
    pub min_chunk: usize,
    pub avg_chunk: usize,
    pub max_chunk: usize,
}

impl Default for ChunkParams {
    fn default() -> Self {
        Self {
            min_chunk: DEFAULT_MIN_CHUNK,
            avg_chunk: DEFAULT_AVG_CHUNK,
            max_chunk: DEFAULT_MAX_CHUNK,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkRecord {
    pub offset: u64,
    pub len: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkStreamSummary {
    pub chunks: Vec<ChunkRecord>,
    pub total_bytes: u64,
    pub file_sha256: String,
}

fn find_cut_point(data: &[u8], params: ChunkParams) -> usize {
    let len = data.len();
    if len <= params.min_chunk {
        return len;
    }
    let limit = len.min(params.max_chunk);
    let mid = params.avg_chunk.min(limit);
    let mut hash: u64 = 0;

    let mut i = params.min_chunk;
    while i < mid {
        hash = (hash << 1).wrapping_add(GEAR[data[i] as usize]);
        if (hash & MASK_S) == 0 {
            return i + 1;
        }
        i += 1;
    }

    while i < limit {
        hash = (hash << 1).wrapping_add(GEAR[data[i] as usize]);
        if (hash & MASK_L) == 0 {
            return i + 1;
        }
        i += 1;
    }

    limit
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    bytes_to_hex(&digest)
}

pub fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Stream `reader` into content-defined chunks using a bounded `2 * max_chunk` buffer.
pub fn chunk_reader<R: Read>(
    mut reader: R,
    params: ChunkParams,
) -> Result<ChunkStreamSummary, std::io::Error> {
    if params.min_chunk == 0
        || params.min_chunk >= params.avg_chunk
        || params.avg_chunk >= params.max_chunk
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid FastCDC chunk parameters",
        ));
    }

    let cap = params.max_chunk.saturating_mul(2);
    let mut buf = vec![0u8; cap];
    let mut filled = 0usize;
    let mut eof = false;
    let mut offset: u64 = 0;
    let mut chunks = Vec::new();
    let mut file_hasher = Sha256::new();

    loop {
        while !eof && filled < params.max_chunk {
            match reader.read(&mut buf[filled..]) {
                Ok(0) => {
                    eof = true;
                }
                Ok(n) => {
                    filled += n;
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }

        if filled == 0 {
            break;
        }

        let cut = find_cut_point(&buf[..filled], params);
        let chunk = &buf[..cut];
        file_hasher.update(chunk);
        chunks.push(ChunkRecord {
            offset,
            len: cut,
            sha256: sha256_hex(chunk),
        });
        offset = offset.saturating_add(cut as u64);

        let remaining = filled - cut;
        if remaining > 0 {
            buf.copy_within(cut..filled, 0);
        }
        filled = remaining;
    }

    let digest = file_hasher.finalize();
    Ok(ChunkStreamSummary {
        chunks,
        total_bytes: offset,
        file_sha256: bytes_to_hex(&digest),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn synthetic_bytes(len: usize, seed: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut x = seed;
        while out.len() < len {
            x = splitmix64(x);
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.truncate(len);
        out
    }

    #[test]
    fn fastcdc_preserves_chunks_across_insertions_and_shifts() {
        let base = synthetic_bytes(6 * 1024 * 1024, 0x1234_5678);
        let mut modified = Vec::with_capacity(base.len() + 4096);
        modified.extend_from_slice(&base[..512 * 1024]);
        modified.extend_from_slice(&synthetic_bytes(3137, 0xDEAD_BEEF));
        modified.extend_from_slice(&base[512 * 1024..]);

        let params = ChunkParams::default();
        let base_summary = chunk_reader(Cursor::new(&base), params).unwrap();
        let mod_summary = chunk_reader(Cursor::new(&modified), params).unwrap();

        let base_hashes: std::collections::HashSet<&str> = base_summary
            .chunks
            .iter()
            .map(|c| c.sha256.as_str())
            .collect();
        let reused_bytes: usize = mod_summary
            .chunks
            .iter()
            .filter(|c| base_hashes.contains(c.sha256.as_str()))
            .map(|c| c.len)
            .sum();

        let reuse_ratio = (reused_bytes as f64) / (modified.len() as f64);
        assert!(
            reuse_ratio > 0.90,
            "expected >90% reuse after mid-stream insertion, got {:.2}%",
            reuse_ratio * 100.0
        );
    }

    #[test]
    fn fastcdc_handles_empty_and_small_inputs() {
        let params = ChunkParams::default();
        let empty = chunk_reader(Cursor::new([]), params).unwrap();
        assert!(empty.chunks.is_empty());
        assert_eq!(empty.total_bytes, 0);

        let small = chunk_reader(Cursor::new(b"hello dawnsight"), params).unwrap();
        assert_eq!(small.chunks.len(), 1);
        assert_eq!(small.total_bytes, 15);
        assert_eq!(small.chunks[0].len, 15);
    }
}
