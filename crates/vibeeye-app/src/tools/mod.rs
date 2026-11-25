//! Tool definitions for VibeEye
//!
//! Concrete tool implementations for browser operations.

#[cfg(feature = "servo")]
pub mod common;
#[cfg(feature = "servo")]
pub(crate) mod content_type;
#[cfg(feature = "servo")]
pub mod extract;
#[cfg(feature = "servo")]
pub mod snapshot;
#[cfg(feature = "servo")]
pub(crate) mod sniff;

#[cfg(feature = "xberg-extract")]
pub(crate) mod asset;

#[cfg(all(test, feature = "servo"))]
mod tests;

#[cfg(feature = "servo")]
pub use extract::{ExtractInput, ExtractOutput, ExtractTool};
#[cfg(feature = "servo")]
pub use snapshot::{SnapshotInput, SnapshotOutput, SnapshotTool};
