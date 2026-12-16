//! Custom values module: publishes any JSON document from a configured file.
//!
//! This lets a custom page show a new data source without an app update. The
//! file is optional; until it exists the phone sees the value as missing.

use std::path::PathBuf;
use std::time::Duration;

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use serde_json::Value;
use thiserror::Error;

use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const CUSTOM_INTERVAL: Duration = Duration::from_secs(5);
const CUSTOM_TTL: Duration = Duration::from_secs(20);
/// Maximum JSON file size accepted as custom values.
pub const CUSTOM_MAX_BYTES: u64 = 1024 * 1024;

/// Configuration for the custom values module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomConfig {
    /// Path to a JSON file. Any JSON value is accepted.
    pub path: PathBuf,
    /// Topic name; defaults to `custom`.
    pub topic: Option<String>,
}

impl Default for CustomConfig {
    fn default() -> Self {
        Self {
            path: PathBuf::from("/data/custom.json"),
            topic: None,
        }
    }
}

/// Errors reading custom values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum CustomError {
    /// File could not be read.
    #[error("custom values file could not be read")]
    Io,
    /// File exceeds the size limit.
    #[error("custom values file is too large")]
    TooLarge,
    /// File is not valid JSON.
    #[error("custom values file is not valid JSON")]
    InvalidJson,
}

/// Linux custom values module.
pub struct CustomModule {
    config: CustomConfig,
    info: ModuleInfo,
    topic: Topic,
}

impl CustomModule {
    /// Creates a custom values module from config.
    pub fn new(config: CustomConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("custom").map_err(|_| "invalid custom module id")?;
        let topic_name = config.topic.as_deref().unwrap_or("custom");
        let topic = Topic::parse(topic_name).map_err(|_| "invalid custom topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        Ok(Self {
            config,
            info,
            topic,
        })
    }

    /// Returns the configured file path.
    pub fn path(&self) -> &std::path::Path {
        &self.config.path
    }
}

impl Module for CustomModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let config = self.config.clone();
        let topic = self.topic.clone();
        Box::pin(async move {
            let mut last_ok: Option<bool> = None;
            loop {
                ctx.wanted(&topic).await;
                while ctx.is_wanted(&topic) {
                    match read_custom_json(&config.path, CUSTOM_MAX_BYTES).await {
                        Ok(value) => {
                            if last_ok != Some(true) {
                                tracing::info!(module = "custom", "custom values file readable");
                                last_ok = Some(true);
                            }
                            ctx.publish(&topic, value, CUSTOM_TTL);
                        }
                        Err(error) => {
                            if last_ok != Some(false) {
                                tracing::warn!(module = "custom", error = %error, "custom values unavailable");
                                last_ok = Some(false);
                            }
                        }
                    }
                    tokio::time::sleep(CUSTOM_INTERVAL).await;
                }
            }
        })
    }
}

/// Reads one JSON file with a size limit.
pub async fn read_custom_json(
    path: &std::path::Path,
    max_bytes: u64,
) -> Result<Value, CustomError> {
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|_| CustomError::Io)?;
    if metadata.len() > max_bytes {
        return Err(CustomError::TooLarge);
    }
    let bytes = tokio::fs::read(path).await.map_err(|_| CustomError::Io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(CustomError::TooLarge);
    }
    serde_json::from_slice(&bytes).map_err(|_| CustomError::InvalidJson)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_file() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        std::env::temp_dir().join(format!(
            "glance-custom-module-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn module_metadata_uses_custom_topic_by_default() {
        let module = CustomModule::new(CustomConfig {
            path: PathBuf::from("/tmp/custom.json"),
            topic: None,
        })
        .unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "custom");
        assert_eq!(info.topics.len(), 1);
        assert_eq!(info.topics[0].as_str(), "custom");
        let named = CustomModule::new(CustomConfig {
            path: PathBuf::from("/tmp/custom.json"),
            topic: Some("rack".to_string()),
        })
        .unwrap();
        assert_eq!(named.info().topics[0].as_str(), "rack");
        assert!(
            CustomModule::new(CustomConfig {
                path: PathBuf::from("/tmp/custom.json"),
                topic: Some("Bad Topic".to_string()),
            })
            .is_err()
        );
    }

    #[tokio::test]
    async fn reads_arbitrary_json_and_reports_bad_files() {
        let path = temp_file();
        fs::write(&path, r#"{"cpu": 42, "items": ["a", "b"]}"#).unwrap();
        let value = read_custom_json(&path, CUSTOM_MAX_BYTES).await.unwrap();
        assert_eq!(value["cpu"], 42);
        fs::write(&path, "not json").unwrap();
        assert_eq!(
            read_custom_json(&path, CUSTOM_MAX_BYTES).await.unwrap_err(),
            CustomError::InvalidJson
        );
        fs::write(&path, "[1,2,3]").unwrap();
        assert_eq!(
            read_custom_json(&path, 4).await.unwrap_err(),
            CustomError::TooLarge
        );
        let _ = fs::remove_file(&path);
        assert_eq!(
            read_custom_json(&path, CUSTOM_MAX_BYTES).await.unwrap_err(),
            CustomError::Io
        );
    }
}
