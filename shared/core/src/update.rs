//! Release update manifest parsing, ABI selection and downloaded artifact checks.

use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Default release manifest location for public builds.
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/duhbinci/glance/releases/latest/download/manifest.json";

/// Largest manifest accepted from the network.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Most artifacts a single manifest may list.
pub const MAX_ARTIFACTS: usize = 16;
/// Largest release note kept from a manifest.
pub const MAX_NOTES_CHARS: usize = 4000;
/// Longest URL accepted in a manifest.
pub const MAX_URL_CHARS: usize = 2048;
/// Longest version string accepted in a manifest.
pub const MAX_VERSION_CHARS: usize = 32;
/// Largest APK accepted from an update source.
pub const MAX_APK_BYTES: u64 = 256 * 1024 * 1024;
/// Current manifest schema version.
pub const MANIFEST_SCHEMA: u32 = 1;

/// Parsed update manifest from `manifest.json` in a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    /// Manifest schema version.
    pub schema: u32,
    /// Version offered by this release.
    pub version: String,
    /// Optional release notes shown in Settings.
    #[serde(default)]
    pub notes: String,
    /// Optional publication time text.
    #[serde(default)]
    pub published_at: Option<String>,
    /// APK files offered by this release.
    pub artifacts: Vec<UpdateArtifact>,
}

/// One downloadable APK in an update manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateArtifact {
    /// Android ABI such as `arm64-v8a` or `armeabi-v7a`.
    pub abi: String,
    /// HTTPS address of the APK.
    pub url: String,
    /// Lowercase SHA-256 digest of the APK.
    pub sha256: String,
    /// Exact APK size in bytes.
    pub size: u64,
    /// Optional Android signing certificate SHA-256 digest.
    #[serde(default)]
    pub signer_sha256: Option<String>,
    /// Optional detached signature field reserved for the release signer.
    #[serde(default)]
    pub signature: Option<String>,
}

/// Result of comparing the installed app with a release manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateDecision {
    /// The installed version is already current or newer.
    UpToDate {
        /// Version installed on the phone.
        current: Version,
        /// Version offered by the manifest.
        latest: Version,
    },
    /// A newer version and matching APK are available.
    Available {
        /// Version installed on the phone.
        current: Version,
        /// Newer version offered by the manifest.
        latest: Version,
        /// APK chosen for the phone's ABI.
        artifact: UpdateArtifact,
        /// Release notes from the manifest.
        notes: String,
    },
    /// A newer release exists but has no APK for this phone's ABI.
    NoArtifact {
        /// Newer version offered by the manifest.
        latest: Version,
        /// ABI requested by the phone.
        abi: String,
    },
}

/// Errors while parsing or checking an update manifest or APK.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum UpdateError {
    /// Manifest exceeds the accepted size.
    #[error("update manifest is too large")]
    ManifestTooLarge,
    /// Manifest is not valid JSON.
    #[error("update manifest is not valid JSON: {message}")]
    InvalidJson {
        /// Truncated parser message.
        message: String,
    },
    /// Manifest uses a schema this build does not understand.
    #[error("unsupported update manifest schema: {schema}")]
    UnsupportedSchema {
        /// Schema found in the manifest.
        schema: u32,
    },
    /// Version string is not valid semantic versioning.
    #[error("invalid version: {value}")]
    InvalidVersion {
        /// Rejected text.
        value: String,
    },
    /// Manifest has no APK entries.
    #[error("update manifest has no artifacts")]
    NoArtifacts,
    /// Manifest lists more APKs than allowed.
    #[error("update manifest has too many artifacts")]
    TooManyArtifacts,
    /// Two entries list the same ABI.
    #[error("duplicate artifact for ABI: {abi}")]
    DuplicateAbi {
        /// Repeated ABI name.
        abi: String,
    },
    /// Artifact ABI is malformed.
    #[error("invalid artifact ABI: {value}")]
    InvalidAbi {
        /// Rejected ABI text.
        value: String,
    },
    /// Artifact URL is not a bounded HTTPS address.
    #[error("invalid artifact URL: {value}")]
    InvalidUrl {
        /// Rejected URL text.
        value: String,
    },
    /// Digest field is not 64 hexadecimal digits.
    #[error("invalid SHA-256 digest: {value}")]
    InvalidSha256 {
        /// Rejected digest text.
        value: String,
    },
    /// Artifact size is zero or too large.
    #[error("invalid artifact size: {size}")]
    InvalidSize {
        /// Rejected byte count.
        size: u64,
    },
    /// Release notes exceed the accepted length.
    #[error("update manifest notes are too long")]
    InvalidNotes,
    /// Optional signature field is malformed.
    #[error("invalid update signature field")]
    InvalidSignature,
    /// Downloaded file has a different size than the manifest promises.
    #[error("file size does not match manifest: expected {expected}, found {actual}")]
    SizeMismatch {
        /// Expected byte count.
        expected: u64,
        /// Actual byte count.
        actual: u64,
    },
    /// Downloaded file has a different SHA-256 than the manifest promises.
    #[error("SHA-256 digest does not match manifest")]
    DigestMismatch {
        /// Digest from the manifest.
        expected: String,
        /// Digest calculated from the file.
        actual: String,
    },
    /// File could not be opened, read or inspected.
    #[error("cannot access update file: {message}")]
    Io {
        /// Readable operating system error.
        message: String,
    },
}

fn bounded(text: &str) -> String {
    const LIMIT: usize = 80;
    if text.chars().count() <= LIMIT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(LIMIT).collect();
    out.push_str("...");
    out
}

fn io_error(error: io::Error) -> UpdateError {
    UpdateError::Io {
        message: error.to_string(),
    }
}

fn parse_version_text(text: &str) -> Result<Version, UpdateError> {
    let trimmed = text.trim();
    let without_prefix = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if without_prefix.is_empty() || without_prefix.chars().count() > MAX_VERSION_CHARS {
        return Err(UpdateError::InvalidVersion {
            value: bounded(text),
        });
    }
    Version::parse(without_prefix).map_err(|_| UpdateError::InvalidVersion {
        value: bounded(text),
    })
}

fn validate_abi(abi: &str) -> Result<(), UpdateError> {
    let valid = !abi.is_empty()
        && abi.len() <= 32
        && abi.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        });
    if valid {
        Ok(())
    } else {
        Err(UpdateError::InvalidAbi {
            value: bounded(abi),
        })
    }
}

fn validate_url(url: &str) -> Result<(), UpdateError> {
    let valid_scheme = url.starts_with("https://")
        && url.len() > "https://".len()
        && !url["https://".len()..].starts_with('/');
    let valid_text = url.len() <= MAX_URL_CHARS
        && !url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control());
    if valid_scheme && valid_text {
        Ok(())
    } else {
        Err(UpdateError::InvalidUrl {
            value: bounded(url),
        })
    }
}

fn normalize_sha256(value: &str) -> Result<String, UpdateError> {
    let valid = value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !valid {
        return Err(UpdateError::InvalidSha256 {
            value: bounded(value),
        });
    }
    Ok(value.to_ascii_lowercase())
}

fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

impl UpdateManifest {
    /// Parses and validates manifest bytes received from an update source.
    pub fn parse(bytes: &[u8]) -> Result<Self, UpdateError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(UpdateError::ManifestTooLarge);
        }
        let mut manifest: Self =
            serde_json::from_slice(bytes).map_err(|error| UpdateError::InvalidJson {
                message: bounded(&error.to_string()),
            })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates fields and normalizes digest text to lowercase.
    pub fn validate(&mut self) -> Result<(), UpdateError> {
        if self.schema != MANIFEST_SCHEMA {
            return Err(UpdateError::UnsupportedSchema {
                schema: self.schema,
            });
        }
        parse_version_text(&self.version)?;
        if self.notes.chars().count() > MAX_NOTES_CHARS {
            return Err(UpdateError::InvalidNotes);
        }
        if let Some(published) = &self.published_at
            && (published.chars().count() > 64
                || published.chars().any(|character| character.is_control()))
        {
            return Err(UpdateError::InvalidJson {
                message: "invalid published_at".to_owned(),
            });
        }
        if self.artifacts.is_empty() {
            return Err(UpdateError::NoArtifacts);
        }
        if self.artifacts.len() > MAX_ARTIFACTS {
            return Err(UpdateError::TooManyArtifacts);
        }
        let mut seen = HashSet::with_capacity(self.artifacts.len());
        for artifact in &mut self.artifacts {
            validate_abi(&artifact.abi)?;
            if !seen.insert(artifact.abi.clone()) {
                return Err(UpdateError::DuplicateAbi {
                    abi: bounded(&artifact.abi),
                });
            }
            validate_url(&artifact.url)?;
            artifact.sha256 = normalize_sha256(&artifact.sha256)?;
            if let Some(signer) = &artifact.signer_sha256 {
                artifact.signer_sha256 = Some(normalize_sha256(signer)?);
            }
            if let Some(signature) = &artifact.signature {
                let valid_signature = !signature.is_empty()
                    && signature.len() <= 1024
                    && signature
                        .bytes()
                        .all(|byte| byte.is_ascii_graphic() || byte == b'=');
                if !valid_signature {
                    return Err(UpdateError::InvalidSignature);
                }
            }
            if artifact.size == 0 || artifact.size > MAX_APK_BYTES {
                return Err(UpdateError::InvalidSize {
                    size: artifact.size,
                });
            }
        }
        Ok(())
    }

    /// Returns the APK entry for an Android ABI, if the release includes one.
    pub fn artifact_for_abi(&self, abi: &str) -> Option<&UpdateArtifact> {
        self.artifacts.iter().find(|artifact| artifact.abi == abi)
    }

    /// Compares the installed version with this manifest and picks the APK.
    pub fn evaluate(
        &self,
        current_version: &str,
        abi: &str,
    ) -> Result<UpdateDecision, UpdateError> {
        let current = parse_version_text(current_version)?;
        let latest = parse_version_text(&self.version)?;
        if latest <= current {
            return Ok(UpdateDecision::UpToDate { current, latest });
        }
        match self.artifact_for_abi(abi) {
            Some(artifact) => Ok(UpdateDecision::Available {
                current,
                latest,
                artifact: artifact.clone(),
                notes: self.notes.clone(),
            }),
            None => Ok(UpdateDecision::NoArtifact {
                latest,
                abi: abi.to_owned(),
            }),
        }
    }
}

/// Calculates the lowercase SHA-256 digest of bytes.
pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    encode_hex(hasher.finalize().as_slice())
}

/// Checks bytes against a manifest SHA-256 digest.
pub fn verify_sha256_bytes(bytes: &[u8], expected: &str) -> Result<(), UpdateError> {
    let expected = normalize_sha256(expected)?;
    let actual = sha256_hex_bytes(bytes);
    if actual == expected {
        Ok(())
    } else {
        Err(UpdateError::DigestMismatch { expected, actual })
    }
}

/// Checks a downloaded APK file's exact size and SHA-256 digest.
pub fn verify_artifact_file(path: &Path, artifact: &UpdateArtifact) -> Result<(), UpdateError> {
    let expected_digest = normalize_sha256(&artifact.sha256)?;
    let mut file = File::open(path).map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    if metadata.len() != artifact.size {
        return Err(UpdateError::SizeMismatch {
            expected: artifact.size,
            actual: metadata.len(),
        });
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or(&[]));
    }
    let actual = encode_hex(hasher.finalize().as_slice());
    if actual == expected_digest {
        Ok(())
    } else {
        Err(UpdateError::DigestMismatch {
            expected: expected_digest,
            actual,
        })
    }
}

impl fmt::Display for UpdateArtifact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.abi, self.url)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn sample_json() -> String {
        format!(
            r#"{{
                "schema": 1,
                "version": "0.2.0",
                "notes": "Adds updates",
                "published_at": "2026-12-16T00:00:00Z",
                "artifacts": [
                    {{
                        "abi": "arm64-v8a",
                        "url": "https://example.invalid/glance-arm64-v8a.apk",
                        "sha256": "{}",
                        "size": 5
                    }},
                    {{
                        "abi": "armeabi-v7a",
                        "url": "https://example.invalid/glance-armeabi-v7a.apk",
                        "sha256": "{}",
                        "size": 5
                    }}
                ]
            }}"#,
            "A".repeat(64),
            "b".repeat(64)
        )
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("glance-update-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn parses_manifest_and_picks_abi() {
        let manifest = UpdateManifest::parse(sample_json().as_bytes()).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.notes, "Adds updates");
        assert_eq!(manifest.artifacts.len(), 2);
        assert_eq!(manifest.artifacts[0].sha256, "a".repeat(64));
        assert_eq!(manifest.artifacts[1].sha256, "b".repeat(64));

        let decision = manifest.evaluate("0.1.0", "arm64-v8a").unwrap();
        match decision {
            UpdateDecision::Available {
                latest, artifact, ..
            } => {
                assert_eq!(latest, Version::new(0, 2, 0));
                assert_eq!(artifact.abi, "arm64-v8a");
            }
            other => panic!("unexpected decision: {other:?}"),
        }

        assert!(matches!(
            manifest.evaluate("0.2.0", "arm64-v8a").unwrap(),
            UpdateDecision::UpToDate { .. }
        ));
        assert!(matches!(
            manifest.evaluate("0.3.0", "arm64-v8a").unwrap(),
            UpdateDecision::UpToDate { .. }
        ));
        assert_eq!(
            manifest.evaluate("0.1.0", "x86_64").unwrap(),
            UpdateDecision::NoArtifact {
                latest: Version::new(0, 2, 0),
                abi: "x86_64".to_owned()
            }
        );
    }

    #[test]
    fn compares_prerelease_versions() {
        let mut value: serde_json::Value = serde_json::from_str(&sample_json()).unwrap();
        value["version"] = serde_json::Value::String("0.2.0-rc.1".to_owned());
        let manifest =
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap();
        assert!(matches!(
            manifest.evaluate("0.1.9", "arm64-v8a").unwrap(),
            UpdateDecision::Available { .. }
        ));
        value["version"] = serde_json::Value::String("0.2.0".to_owned());
        let stable =
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap();
        assert!(matches!(
            stable.evaluate("0.2.0-rc.1", "arm64-v8a").unwrap(),
            UpdateDecision::Available { .. }
        ));
    }

    #[test]
    fn rejects_bad_manifests() {
        assert!(matches!(
            UpdateManifest::parse(b"not json").unwrap_err(),
            UpdateError::InvalidJson { .. }
        ));
        assert_eq!(
            UpdateManifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]).unwrap_err(),
            UpdateError::ManifestTooLarge
        );

        let original: serde_json::Value = serde_json::from_str(&sample_json()).unwrap();
        let mut value = original.clone();
        value["schema"] = serde_json::json!(2);
        let error =
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err();
        assert_eq!(error, UpdateError::UnsupportedSchema { schema: 2 });

        value["schema"] = serde_json::json!(1);
        value["artifacts"] = serde_json::json!([]);
        let error =
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err();
        assert_eq!(error, UpdateError::NoArtifacts);

        value["artifacts"] = original["artifacts"].clone();
        value["artifacts"][0]["url"] = serde_json::json!("http://example.invalid/a.apk");
        assert!(matches!(
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err(),
            UpdateError::InvalidUrl { .. }
        ));

        value["artifacts"][0]["url"] =
            serde_json::json!("https://example.invalid/glance-arm64-v8a.apk");
        value["artifacts"][0]["sha256"] = serde_json::json!("xyz");
        assert!(matches!(
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err(),
            UpdateError::InvalidSha256 { .. }
        ));

        value["artifacts"][0]["sha256"] = serde_json::json!("a".repeat(64));
        value["artifacts"][0]["size"] = serde_json::json!(0);
        assert_eq!(
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err(),
            UpdateError::InvalidSize { size: 0 }
        );

        value["artifacts"] = serde_json::json!([
            {
                "abi": "arm64-v8a",
                "url": "https://example.invalid/a.apk",
                "sha256": "a".repeat(64),
                "size": 1
            },
            {
                "abi": "arm64-v8a",
                "url": "https://example.invalid/b.apk",
                "sha256": "b".repeat(64),
                "size": 1
            }
        ]);
        assert!(matches!(
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err(),
            UpdateError::DuplicateAbi { .. }
        ));

        value["artifacts"][0]["abi"] = serde_json::json!("ARM64 V8");
        assert!(matches!(
            UpdateManifest::parse(serde_json::to_string(&value).unwrap().as_bytes()).unwrap_err(),
            UpdateError::InvalidAbi { .. }
        ));
    }

    #[test]
    fn verifies_digest_and_file() {
        let bytes = b"hello";
        let digest = sha256_hex_bytes(bytes);
        assert_eq!(
            digest,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        verify_sha256_bytes(bytes, &digest).unwrap();
        verify_sha256_bytes(bytes, &digest.to_uppercase()).unwrap();
        assert_eq!(
            verify_sha256_bytes(bytes, &"0".repeat(64)).unwrap_err(),
            UpdateError::DigestMismatch {
                expected: "0".repeat(64),
                actual: digest.clone()
            }
        );
        assert!(matches!(
            verify_sha256_bytes(bytes, "nope").unwrap_err(),
            UpdateError::InvalidSha256 { .. }
        ));

        let path = temp_path("artifact.apk");
        fs::write(&path, bytes).unwrap();
        let artifact = UpdateArtifact {
            abi: "x86_64".to_owned(),
            url: "https://example.invalid/glance-x86_64.apk".to_owned(),
            sha256: digest.clone(),
            size: bytes.len() as u64,
            signer_sha256: Some("c".repeat(64)),
            signature: None,
        };
        verify_artifact_file(&path, &artifact).unwrap();

        let wrong_size = UpdateArtifact {
            size: 99,
            ..artifact.clone()
        };
        assert_eq!(
            verify_artifact_file(&path, &wrong_size).unwrap_err(),
            UpdateError::SizeMismatch {
                expected: 99,
                actual: 5
            }
        );

        fs::write(&path, b"HELLO").unwrap();
        assert_eq!(
            verify_artifact_file(&path, &artifact).unwrap_err(),
            UpdateError::DigestMismatch {
                expected: digest,
                actual: sha256_hex_bytes(b"HELLO")
            }
        );
        let _ = fs::remove_file(path);

        let missing = UpdateError::Io {
            message: "missing".to_owned(),
        };
        assert!(missing.to_string().contains("cannot access update file"));
    }

    #[test]
    fn rejects_bad_notes_and_signature() {
        let mut value: serde_json::Value = serde_json::from_str(&sample_json()).unwrap();
        value["notes"] = serde_json::json!("x".repeat(MAX_NOTES_CHARS + 1));
        assert_eq!(
            UpdateManifest::parse(&serde_json::to_vec(&value).unwrap()).unwrap_err(),
            UpdateError::InvalidNotes
        );

        let mut value: serde_json::Value = serde_json::from_str(&sample_json()).unwrap();
        value["artifacts"][0]["signature"] = serde_json::json!("not a signature with spaces");
        assert_eq!(
            UpdateManifest::parse(&serde_json::to_vec(&value).unwrap()).unwrap_err(),
            UpdateError::InvalidSignature
        );
    }
}
