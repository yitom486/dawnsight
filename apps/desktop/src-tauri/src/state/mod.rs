//! App-owned runtime state.
pub mod app_state;
pub(crate) mod replay;
pub(crate) mod watch;

pub use app_state::{workshop_now_ms, AppState, WorkshopJobPhase, WorkshopJobSnapshot};
