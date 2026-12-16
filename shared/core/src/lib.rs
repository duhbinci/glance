//! Shared backend models for Glance pages.

pub mod clock;
pub mod dial;
pub mod world;

/// Re-export so callers can pass instants without depending on `jiff` directly.
pub use jiff::Timestamp;
