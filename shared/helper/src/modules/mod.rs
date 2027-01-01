//! Helper modules. Common: usage of Claude, Codex and OpenCode, and GitHub. Linux: system figures, Docker
//! container summary, downloads, media library and custom values; the Mac helper uses these too,
//! with its own system and media modules. Windows: system
//! figures and the media session (now playing, transport and volume).

#[cfg(feature = "modules-common")]
pub mod ai_activity;
#[cfg(feature = "modules-common")]
pub mod claude_usage;
#[cfg(feature = "modules-common")]
pub mod codex_usage;
#[cfg(feature = "modules-common")]
pub mod github;
#[cfg(feature = "modules-common")]
mod http;
#[cfg(feature = "modules-common")]
pub mod opencode;
#[cfg(feature = "modules-common")]
mod refresh;

#[cfg(feature = "modules-linux")]
pub mod custom;
#[cfg(feature = "modules-linux")]
pub mod docker;
#[cfg(feature = "modules-linux")]
pub mod downloads;
#[cfg(all(feature = "modules-linux", any(target_os = "macos", all(unix, test))))]
pub mod macos;
#[cfg(feature = "modules-linux")]
pub mod media_library;
#[cfg(all(unix, feature = "modules-linux"))]
pub mod system;

#[cfg(all(windows, feature = "modules-windows"))]
mod gpu_windows;
#[cfg(all(windows, feature = "modules-windows"))]
mod media_levels;
#[cfg(all(windows, feature = "modules-windows"))]
mod media_meter;
#[cfg(all(windows, feature = "modules-windows"))]
pub mod media_windows;
#[cfg(all(windows, feature = "modules-windows"))]
pub mod system_windows;

#[cfg(feature = "modules-common")]
pub use ai_activity::{AiActivityConfig, AiActivityModule};
#[cfg(feature = "modules-common")]
pub use claude_usage::{ClaudeUsageConfig, ClaudeUsageModule};
#[cfg(feature = "modules-common")]
pub use codex_usage::{CodexUsageConfig, CodexUsageModule};
#[cfg(feature = "modules-common")]
pub use github::{GithubConfig, GithubModule};
#[cfg(feature = "modules-common")]
pub use opencode::{OpencodeUsageConfig, OpencodeUsageModule};

#[cfg(feature = "modules-linux")]
pub use custom::{CustomConfig, CustomModule};
#[cfg(feature = "modules-linux")]
pub use docker::{DockerConfig, DockerModule};
#[cfg(feature = "modules-linux")]
pub use downloads::{DownloadsConfig, DownloadsModule};
#[cfg(all(target_os = "macos", feature = "modules-linux"))]
pub use macos::{MacMediaModule, MacSystemModule, computer_name};
#[cfg(feature = "modules-linux")]
pub use media_library::{MediaLibraryConfig, MediaLibraryModule};
#[cfg(all(unix, feature = "modules-linux"))]
pub use system::{DiskConfig, SystemConfig, SystemModule};

#[cfg(all(windows, feature = "modules-windows"))]
pub use media_windows::MediaModule;
#[cfg(all(windows, feature = "modules-windows"))]
pub use system_windows::WindowsSystemModule;
