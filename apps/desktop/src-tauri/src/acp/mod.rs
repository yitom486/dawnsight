//! ACP chat backend over the in-process `turnforge` Rust engine.
//!
//! The ACP wire protocol, native CLI adapters, and process lifecycle live in
//! `turnforge` (`acp-client`); this module translates between the internal
//! engine contract and the `acp_*` Tauri surface the frontend uses.

pub mod adapter;
pub(crate) mod audio;
pub(crate) mod config;
pub mod context;
pub mod discovery;
pub mod engine;
pub mod environment;
pub mod error;
pub mod isolated;
mod main_chats;
pub(crate) use main_chats::MainChats;
pub mod mcp_control;
pub mod model;
mod native_engine;
pub mod prompt_revision;
pub mod quota;
pub mod service;
mod session_registry;
pub mod settings;
mod steering;
mod turn;
pub use turn::Spend;
pub mod updates;
pub(crate) mod watched;
pub mod workspace;

pub use context::VideoPromptContext;
pub use engine::{engine_binary_present, SidecarEngine};
pub use environment::SessionEnvironment;
pub use error::{AcpError, AcpErrorCode};
pub use model::{
    AcpEvent, AcpModelDiscoveryResult, AcpSessionModelOptions, AcpSessionModelSelection,
    AcpSessionOption, AcpStatus, AgentKind, AgentProfileInput, AgentProfileStatus,
    AgentProfilesHint, AgentSessionInfo, AgentSessionListResult, PermissionOption, PromptImage,
    ResumeOutcome, SavedSessionHint, SessionConfigKind, SessionConfigOption, SessionConfigValue,
    SessionKind,
};
pub use service::{AcpService, LiveSession, LoadedTurn, PromptKind};
pub use settings::{AcpClientSettings, PermissionMode, ThinkingLevel};

#[cfg(test)]
mod latency_tests;
