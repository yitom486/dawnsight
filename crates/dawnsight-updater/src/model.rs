//! IPC DTOs and progress events for the desktop updater.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateTransferMode {
    Delta,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAvailableInfo {
    pub version: String,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub available: Option<UpdateAvailableInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallOutcome {
    pub version: String,
    pub transfer_mode: UpdateTransferMode,
    pub downloaded_bytes: u64,
    pub reused_bytes: u64,
    pub total_artifact_bytes: u64,
    pub needs_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all_fields = "camelCase")]
pub enum UpdaterEvent {
    Planning,
    Downloading {
        mode: UpdateTransferMode,
        downloaded_bytes: u64,
        total_download_bytes: Option<u64>,
        reused_bytes: u64,
        total_artifact_bytes: Option<u64>,
    },
    Verifying,
    Installing,
    ReadyToRestart {
        version: String,
    },
}
