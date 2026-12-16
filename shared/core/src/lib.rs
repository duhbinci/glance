//! Shared backend models for Glance pages.

pub mod about;
pub mod calendar;
pub mod clock;
pub mod custom;
pub mod dial;
pub mod focus;
pub mod settings;
pub mod update;
pub mod world;

/// Re-export so callers can pass instants without depending on `jiff` directly.
pub use jiff::Timestamp;
