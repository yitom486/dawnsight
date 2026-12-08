//! Delta planner: matches target `.blockmap` chunks against a local baseline
//! file and coalesces remote byte ranges for HTTP Range fetching.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::blockmap::Blockmap;
use crate::fastcdc::chunk_reader;

pub const COALESCE_GAP_BYTES: u64 = 64 * 1024;
pub const MAX_COALESCED_SPAN_BYTES: u64 = 8 * 1024 * 1024;
pub const MIN_SAVINGS_PERCENT: u64 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalChunkRef {
    pub base_offset: u64,
    pub len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedChunk {
    pub target_offset: u64,
    pub len: u32,
    pub sha256: String,
    pub source: ChunkSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkSource {
    Local(LocalChunkRef),
    Remote {
        range_index: usize,
        offset_in_range: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchRange {
    pub start: u64,
    pub end_inclusive: u64,
}

impl FetchRange {
    pub fn len(&self) -> u64 {
        self.end_inclusive
            .saturating_sub(self.start)
            .saturating_add(1)
    }

    pub fn is_empty(&self) -> bool {
        self.end_inclusive < self.start
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaPlan {
    pub chunks: Vec<PlannedChunk>,
    pub ranges: Vec<FetchRange>,
    pub reused_bytes: u64,
    pub download_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeltaPlanDecision {
    Delta(DeltaPlan),
    UseFull { reason: String },
}

pub fn plan_delta(base_path: &Path, target: &Blockmap) -> Result<DeltaPlanDecision, String> {
    target.validate()?;

    let file = File::open(base_path)
        .map_err(|e| format!("open base artifact {}: {e}", base_path.display()))?;
    let reader = BufReader::with_capacity(256 * 1024, file);
    let base_summary =
        chunk_reader(reader, target.params()).map_err(|e| format!("chunk base artifact: {e}"))?;

    let mut base_index: HashMap<String, LocalChunkRef> =
        HashMap::with_capacity(base_summary.chunks.len());
    for chunk in base_summary.chunks {
        let Ok(len) = u32::try_from(chunk.len) else {
            continue;
        };
        base_index.entry(chunk.sha256).or_insert(LocalChunkRef {
            base_offset: chunk.offset,
            len,
        });
    }

    let mut chunks = Vec::with_capacity(target.sizes.len());
    let mut remote_spans: Vec<(usize, u64, u32)> = Vec::new();
    let mut target_offset: u64 = 0;
    let mut reused_bytes: u64 = 0;

    for (idx, (&size, hash)) in target.sizes.iter().zip(target.hashes.iter()).enumerate() {
        if let Some(&local_ref) = base_index.get(hash.as_str()) {
            if local_ref.len == size {
                reused_bytes = reused_bytes.saturating_add(u64::from(size));
                chunks.push(PlannedChunk {
                    target_offset,
                    len: size,
                    sha256: hash.clone(),
                    source: ChunkSource::Local(local_ref),
                });
                target_offset = target_offset.saturating_add(u64::from(size));
                continue;
            }
        }

        remote_spans.push((idx, target_offset, size));
        chunks.push(PlannedChunk {
            target_offset,
            len: size,
            sha256: hash.clone(),
            source: ChunkSource::Remote {
                range_index: 0,
                offset_in_range: 0,
            },
        });
        target_offset = target_offset.saturating_add(u64::from(size));
    }

    if reused_bytes == 0 || target.file_size == 0 {
        return Ok(DeltaPlanDecision::UseFull {
            reason: "no reusable chunks found in local base artifact".to_string(),
        });
    }

    let mut ranges: Vec<FetchRange> = Vec::new();
    for (chunk_idx, start, size) in remote_spans {
        let end_inclusive = start.saturating_add(u64::from(size)).saturating_sub(1);
        let merge = if let Some(last) = ranges.last() {
            let gap = start.saturating_sub(last.end_inclusive.saturating_add(1));
            let merged_span = end_inclusive.saturating_sub(last.start).saturating_add(1);
            gap <= COALESCE_GAP_BYTES && merged_span <= MAX_COALESCED_SPAN_BYTES
        } else {
            false
        };

        let range_index = if merge {
            if let Some(last) = ranges.last_mut() {
                last.end_inclusive = end_inclusive;
            }
            ranges.len() - 1
        } else {
            ranges.push(FetchRange {
                start,
                end_inclusive,
            });
            ranges.len() - 1
        };

        let range_start = ranges[range_index].start;
        let offset_in_range = usize::try_from(start.saturating_sub(range_start))
            .map_err(|_| "range offset overflow".to_string())?;
        chunks[chunk_idx].source = ChunkSource::Remote {
            range_index,
            offset_in_range,
        };
    }

    let download_bytes: u64 = ranges.iter().map(FetchRange::len).sum();
    let max_allowed = target.file_size.saturating_mul(100 - MIN_SAVINGS_PERCENT) / 100;
    if download_bytes >= max_allowed {
        return Ok(DeltaPlanDecision::UseFull {
            reason: format!(
                "delta transfer ({download_bytes} bytes) does not save at least {MIN_SAVINGS_PERCENT}% of {} bytes",
                target.file_size
            ),
        });
    }

    Ok(DeltaPlanDecision::Delta(DeltaPlan {
        chunks,
        ranges,
        reused_bytes,
        download_bytes,
        total_bytes: target.file_size,
    }))
}
