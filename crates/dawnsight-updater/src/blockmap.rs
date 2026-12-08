//! Gzip-compressed `.blockmap` v1 format, validation ceilings, and file verification.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};

use crate::fastcdc::{chunk_reader, ChunkParams};

pub const BLOCKMAP_VERSION: u32 = 1;
pub const BLOCKMAP_ALGORITHM: &str = "fastcdc-gear-v1";
pub const BLOCKMAP_HASH: &str = "sha256";

pub const MAX_ARTIFACT_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_CHUNKS: usize = 131_072;
pub const MAX_BLOCKMAP_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Blockmap {
    pub version: u32,
    pub algorithm: String,
    pub hash: String,
    pub min_chunk: usize,
    pub avg_chunk: usize,
    pub max_chunk: usize,
    pub file_size: u64,
    pub file_sha256: String,
    pub sizes: Vec<u32>,
    pub hashes: Vec<String>,
}

impl Blockmap {
    pub fn params(&self) -> ChunkParams {
        ChunkParams {
            min_chunk: self.min_chunk,
            avg_chunk: self.avg_chunk,
            max_chunk: self.max_chunk,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != BLOCKMAP_VERSION {
            return Err(format!("unsupported blockmap version: {}", self.version));
        }
        if self.algorithm != BLOCKMAP_ALGORITHM {
            return Err(format!(
                "unsupported blockmap algorithm: {}",
                self.algorithm
            ));
        }
        if self.hash != BLOCKMAP_HASH {
            return Err(format!("unsupported blockmap hash: {}", self.hash));
        }
        if self.min_chunk == 0
            || self.min_chunk >= self.avg_chunk
            || self.avg_chunk >= self.max_chunk
            || self.max_chunk > 4 * 1024 * 1024
        {
            return Err("invalid chunk size bounds in blockmap".to_string());
        }
        if self.file_size > MAX_ARTIFACT_BYTES {
            return Err(format!(
                "blockmap artifact size {} exceeds limit {}",
                self.file_size, MAX_ARTIFACT_BYTES
            ));
        }
        if self.sizes.len() != self.hashes.len() {
            return Err("blockmap sizes/hashes length mismatch".to_string());
        }
        if self.sizes.len() > MAX_CHUNKS {
            return Err(format!(
                "blockmap chunk count {} exceeds limit {}",
                self.sizes.len(),
                MAX_CHUNKS
            ));
        }
        if !is_valid_sha256_hex(&self.file_sha256) {
            return Err("invalid fileSha256 hex digest in blockmap".to_string());
        }
        let mut sum: u64 = 0;
        for (idx, (&size, hash)) in self.sizes.iter().zip(self.hashes.iter()).enumerate() {
            if size == 0 || (size as usize) > self.max_chunk {
                return Err(format!("invalid chunk size {size} at index {idx}"));
            }
            if !is_valid_sha256_hex(hash) {
                return Err(format!("invalid chunk sha256 at index {idx}"));
            }
            sum = sum.saturating_add(u64::from(size));
        }
        if sum != self.file_size {
            return Err(format!(
                "blockmap chunk sizes sum ({sum}) does not match fileSize ({})",
                self.file_size
            ));
        }
        Ok(())
    }

    pub fn generate_from_file(path: &Path) -> Result<Self, String> {
        Self::generate_from_file_with_params(path, ChunkParams::default())
    }

    pub fn generate_from_file_with_params(
        path: &Path,
        params: ChunkParams,
    ) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let reader = BufReader::with_capacity(256 * 1024, file);
        let summary = chunk_reader(reader, params).map_err(|e| format!("chunk file: {e}"))?;
        let mut sizes = Vec::with_capacity(summary.chunks.len());
        let mut hashes = Vec::with_capacity(summary.chunks.len());
        for chunk in summary.chunks {
            let size = u32::try_from(chunk.len)
                .map_err(|_| format!("chunk len {} overflows u32", chunk.len))?;
            sizes.push(size);
            hashes.push(chunk.sha256);
        }
        let blockmap = Self {
            version: BLOCKMAP_VERSION,
            algorithm: BLOCKMAP_ALGORITHM.to_string(),
            hash: BLOCKMAP_HASH.to_string(),
            min_chunk: params.min_chunk,
            avg_chunk: params.avg_chunk,
            max_chunk: params.max_chunk,
            file_size: summary.total_bytes,
            file_sha256: summary.file_sha256,
            sizes,
            hashes,
        };
        blockmap.validate()?;
        Ok(blockmap)
    }

    pub fn encode_gzip(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let json = serde_json::to_vec(self).map_err(|e| format!("serialize blockmap: {e}"))?;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder
            .write_all(&json)
            .map_err(|e| format!("gzip write blockmap: {e}"))?;
        encoder
            .finish()
            .map_err(|e| format!("gzip finish blockmap: {e}"))
    }

    pub fn decode_gzip(bytes: &[u8]) -> Result<Self, String> {
        let decoder = GzDecoder::new(bytes);
        let limit = (MAX_BLOCKMAP_DECOMPRESSED_BYTES + 1) as u64;
        let mut decompressed = Vec::new();
        decoder
            .take(limit)
            .read_to_end(&mut decompressed)
            .map_err(|e| format!("decompress blockmap: {e}"))?;
        if decompressed.len() > MAX_BLOCKMAP_DECOMPRESSED_BYTES {
            return Err(format!(
                "decompressed blockmap exceeds {} byte ceiling",
                MAX_BLOCKMAP_DECOMPRESSED_BYTES
            ));
        }
        let blockmap: Self =
            serde_json::from_slice(&decompressed).map_err(|e| format!("parse blockmap: {e}"))?;
        blockmap.validate()?;
        Ok(blockmap)
    }

    pub fn verify_file(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let actual = Self::generate_from_file_with_params(path, self.params())?;
        if actual.file_size != self.file_size || actual.file_sha256 != self.file_sha256 {
            return Err(format!(
                "file digest mismatch: expected {} ({} bytes), got {} ({} bytes)",
                self.file_sha256, self.file_size, actual.file_sha256, actual.file_size
            ));
        }
        if actual.sizes != self.sizes || actual.hashes != self.hashes {
            return Err("chunk layout does not match blockmap".to_string());
        }
        Ok(())
    }
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_bomb_over_ceiling_is_rejected() {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let zeroes = vec![b' '; 64 * 1024];
        let mut written = 0usize;
        while written <= MAX_BLOCKMAP_DECOMPRESSED_BYTES {
            encoder.write_all(&zeroes).unwrap();
            written += zeroes.len();
        }
        let compressed = encoder.finish().unwrap();
        let err = Blockmap::decode_gzip(&compressed).unwrap_err();
        assert!(err.contains("ceiling"), "unexpected error: {err}");
    }

    #[test]
    fn blockmap_roundtrip_and_verify_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("sample.bin");
        std::fs::write(&file_path, vec![0xABu8; 200 * 1024]).unwrap();

        let bm = Blockmap::generate_from_file(&file_path).unwrap();
        let gz = bm.encode_gzip().unwrap();
        let decoded = Blockmap::decode_gzip(&gz).unwrap();
        assert_eq!(bm, decoded);
        decoded.verify_file(&file_path).unwrap();
    }
}
