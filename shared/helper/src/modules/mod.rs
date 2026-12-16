//! Linux helper modules: system figures, Docker container summary and custom values.

pub mod custom;
pub mod docker;
pub mod system;

pub use custom::{CustomConfig, CustomModule};
pub use docker::{DockerConfig, DockerModule};
pub use system::{DiskConfig, SystemConfig, SystemModule};
