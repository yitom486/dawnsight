//! Dawnsight auto-updater domain types, FastCDC `.blockmap` delta downloader,
//! baseline cache layout, and minisign verification.

pub mod blockmap;
pub mod cache;
pub mod error;
pub mod fastcdc;
pub mod model;
pub mod planner;
pub mod reconstruct;
pub mod signature;

pub use blockmap::Blockmap;
pub use cache::CacheLayout;
pub use error::{UpdaterError, UpdaterErrorCode};
pub use fastcdc::{chunk_reader, ChunkParams, ChunkRecord, ChunkStreamSummary};
pub use model::{
    UpdateAvailableInfo, UpdateCheckResult, UpdateInstallOutcome, UpdateTransferMode, UpdaterEvent,
};
pub use planner::{plan_delta, DeltaPlan, DeltaPlanDecision, FetchRange};
pub use reconstruct::{
    default_blockmap_url, download_via_blockmap, DeltaAttempt, DeltaDownloadRequest, DeltaProgress,
};
pub use signature::{extract_pubkey_from_tauri_conf, verify_minisign};
