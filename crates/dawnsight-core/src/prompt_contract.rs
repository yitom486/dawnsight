//! Canonical output contract skeletons shared across domain crates.
//!
//! Keeping contract shapes in `dawnsight-core` prevents prompt definitions in
//! `dawnsight-ai` and MCP instructions in `dawnsight-mcp` from drifting apart.

/// Contract identifier for spoiler-bounded chapter recaps.
pub const CHAPTER_RECAP_CONTRACT_VERSION: &str = "chapter_recap.v1";

/// Canonical JSON skeleton shown to models for `chapter_recap.v1`.
pub const CHAPTER_RECAP_SKELETON: &str = concat!(
    "{\"version\":\"chapter_recap.v1\",",
    "\"chapter\":{\"title\":\"<chapter>\"},",
    "\"summary\":\"<recap prose>\",",
    "\"evidence\":[{\"text\":\"<quote>\",\"ref\":\"[03:12]\"}],",
    "\"uncertainty\":[\"<open point>\"]}",
);
