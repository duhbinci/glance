//! TOML configuration for the Windows helper.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Port the helper listens on by default.
pub const DEFAULT_PORT: u16 = 47801;

/// Which helper modules run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModulesConfig {
    /// Media session (now playing, transport, volume).
    #[serde(default = "default_true")]
    pub media: bool,
    /// System figures (CPU, memory, disks, network).
    #[serde(default = "default_true")]
    pub system: bool,
    /// Pull requests and failed runs, read with the login of the GitHub CLI.
    #[serde(default = "default_true")]
    pub github: bool,
}

impl Default for ModulesConfig {
    fn default() -> Self {
        Self {
            media: true,
            system: true,
            github: true,
        }
    }
}

fn default_true() -> bool {
    true
}

/// Parsed configuration for the Windows helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Helper display name.
    pub name: String,
    /// Port bound on 127.0.0.1 and forwarded with `adb reverse`.
    pub port: u16,
    /// Path to adb, or `adb` to search PATH.
    pub adb: String,
    /// Data folder (`%LOCALAPPDATA%\Glance\helper`).
    pub data_dir: PathBuf,
    /// Keep `adb reverse` in place for USB phones (default true).
    pub adb_enabled: bool,
    /// Which modules run (default both).
    pub modules: ModulesConfig,
    /// Status-line tap file read by the `claude_usage` module, when set.
    pub claude_tap_file: Option<PathBuf>,
    /// Session folder read by the `codex_usage` module; unset uses the Codex default.
    pub codex_sessions_dir: Option<PathBuf>,
    /// Sharing is paused: the helper does not listen (default false).
    pub paused: bool,
}

// Used by the tray UI and the runtime tests.
#[allow(dead_code)]
impl Config {
    /// A config with every default and the given data folder.
    pub fn with_defaults(data_dir: PathBuf) -> Self {
        Self {
            name: computer_name(),
            port: DEFAULT_PORT,
            adb: "adb".to_string(),
            data_dir,
            adb_enabled: true,
            modules: ModulesConfig::default(),
            claude_tap_file: None,
            codex_sessions_dir: None,
            paused: false,
        }
    }
}

// Field order matters: scalars first, the `modules` table last (TOML tables follow values).
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adb: Option<String>,
    #[serde(default = "default_true")]
    adb_enabled: bool,
    #[serde(default)]
    paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_tap_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_sessions_dir: Option<PathBuf>,
    #[serde(default)]
    modules: ModulesConfig,
}

/// Default config path: `%APPDATA%\Glance\helper.toml`.
pub fn default_config_path() -> Result<PathBuf, String> {
    Ok(env_dir("APPDATA")?.join("Glance").join("helper.toml"))
}

/// Default data folder: `%LOCALAPPDATA%\Glance\helper`.
pub fn default_data_dir() -> Result<PathBuf, String> {
    Ok(env_dir("LOCALAPPDATA")?.join("Glance").join("helper"))
}

/// A folder from an environment variable; unset or empty is an error, never the current folder.
fn env_dir(name: &str) -> Result<PathBuf, String> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("%{name}% is not set; cannot find the Glance folder"))
}

/// The computer name, used as the default helper name.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| valid_name(name))
        .unwrap_or_else(|| "Windows PC".to_string())
}

/// Default config file text.
pub fn default_config_text(name: &str) -> String {
    let raw = RawConfig {
        name: Some(name.to_string()),
        port: Some(DEFAULT_PORT),
        adb: Some("adb".to_string()),
        adb_enabled: true,
        paused: false,
        claude_tap_file: None,
        codex_sessions_dir: None,
        modules: ModulesConfig::default(),
    };
    toml::to_string(&raw).unwrap_or_else(|_| format!("port = {DEFAULT_PORT}\n"))
}

/// Config file text for `config` (everything except the data folder, which is not stored).
#[allow(dead_code)] // used by the tray UI
pub fn config_to_text(config: &Config) -> Result<String, String> {
    validate(config)?;
    let raw = RawConfig {
        name: Some(config.name.clone()),
        port: Some(config.port),
        adb: Some(config.adb.clone()),
        adb_enabled: config.adb_enabled,
        paused: config.paused,
        claude_tap_file: config.claude_tap_file.clone(),
        codex_sessions_dir: config.codex_sessions_dir.clone(),
        modules: config.modules,
    };
    toml::to_string(&raw).map_err(|_| "could not encode the config".to_string())
}

/// Validates and writes `config` to `path` (through a temporary file, then a rename).
#[allow(dead_code)] // used by the tray UI
pub fn save_config(path: &Path, config: &Config) -> Result<(), String> {
    let text = config_to_text(config)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|_| format!("could not create config folder {}", parent.display()))?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, text)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|_| {
            let _ = std::fs::remove_file(&temp);
            format!("could not write config {}", path.display())
        })
}

/// Loads the config, creating it with defaults when the file does not exist.
pub fn load_or_create_config(path: &Path) -> Result<Config, String> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| format!("could not create config folder {}", parent.display()))?;
        }
        std::fs::write(path, default_config_text(&computer_name()))
            .map_err(|_| format!("could not write config {}", path.display()))?;
    }
    let text = std::fs::read_to_string(path)
        .map_err(|_| format!("could not read config {}", path.display()))?;
    parse_config(&text, default_data_dir()?)
}

/// Parses and validates config text. Missing fields take their defaults.
pub fn parse_config(text: &str, data_dir: PathBuf) -> Result<Config, String> {
    let raw: RawConfig = toml::from_str(text).map_err(|_| "invalid config file".to_string())?;
    let config = Config {
        name: raw.name.unwrap_or_else(computer_name),
        port: raw.port.unwrap_or(DEFAULT_PORT),
        adb: raw.adb.unwrap_or_else(|| "adb".to_string()),
        data_dir,
        adb_enabled: raw.adb_enabled,
        modules: raw.modules,
        claude_tap_file: raw.claude_tap_file,
        codex_sessions_dir: raw.codex_sessions_dir,
        paused: raw.paused,
    };
    validate(&config)?;
    Ok(config)
}

/// Checks the user-editable fields.
pub fn validate(config: &Config) -> Result<(), String> {
    if !valid_name(&config.name) {
        return Err("name must be 1 to 64 characters without control characters".to_string());
    }
    if config.port == 0 {
        return Err("port must be between 1 and 65535".to_string());
    }
    if config.adb.trim().is_empty() || config.adb.chars().any(char::is_control) {
        return Err("adb must be a path or adb".to_string());
    }
    for (key, path) in [
        ("claude_tap_file", &config.claude_tap_file),
        ("codex_sessions_dir", &config.codex_sessions_dir),
    ] {
        if let Some(path) = path {
            let text = path.to_string_lossy();
            if text.trim().is_empty() || text.chars().any(char::is_control) {
                let kind = if key == "claude_tap_file" {
                    "file"
                } else {
                    "folder"
                };
                return Err(format!("{key} must be a {kind} path"));
            }
        }
    }
    Ok(())
}

/// Whether `name` is a usable helper or phone display name (1 to 64 characters, no control characters).
pub fn valid_name(name: &str) -> bool {
    if name.chars().any(char::is_control) {
        return false;
    }
    (1..=64).contains(&name.trim().chars().count())
}

/// Removes control characters before printing phone names to a terminal.
#[allow(dead_code)] // the CLI that printed names is gone; kept for tests and future use
pub fn sanitize_terminal(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn defaults_fill_missing_fields() {
        let config = parse_config("name = \"Desk\"\n", PathBuf::from("d")).unwrap();
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.adb, "adb");
        assert_eq!(config.name, "Desk");
    }

    #[test]
    fn full_config_parses() {
        let text = "name = \"My PC\"\nport = 48000\nadb = \"C:\\\\adb\\\\adb.exe\"\n";
        let config = parse_config(text, PathBuf::from("d")).unwrap();
        assert_eq!(config.port, 48000);
        assert_eq!(config.adb, "C:\\adb\\adb.exe");
    }

    #[test]
    fn default_text_round_trips() {
        let config = parse_config(&default_config_text("Meow"), PathBuf::from("d")).unwrap();
        assert_eq!(config.name, "Meow");
        assert_eq!(config.port, DEFAULT_PORT);
    }

    #[test]
    fn bad_values_rejected() {
        let dir = PathBuf::from("d");
        assert!(parse_config("port = 0\n", dir.clone()).is_err());
        assert!(parse_config("name = \"\"\n", dir.clone()).is_err());
        assert!(parse_config("adb = \" \"\n", dir.clone()).is_err());
        assert_eq!(
            parse_config("bogus = 1\n", dir).unwrap_err(),
            "invalid config file"
        );
    }

    #[test]
    fn old_files_get_new_defaults() {
        let config = parse_config("name = \"Desk\"\nport = 48000\n", PathBuf::from("d")).unwrap();
        assert!(config.adb_enabled);
        assert!(!config.paused);
        assert_eq!(config.modules, ModulesConfig::default());
        assert_eq!(config.claude_tap_file, None);
        assert_eq!(config.codex_sessions_dir, None);
    }

    #[test]
    fn new_fields_parse() {
        let text = "paused = true\nadb_enabled = false\nclaude_tap_file = \"C:\\\\t\\\\tap.json\"\n\
                    [modules]\nmedia = false\n";
        let config = parse_config(text, PathBuf::from("d")).unwrap();
        assert!(config.paused);
        assert!(!config.adb_enabled);
        assert!(!config.modules.media);
        assert!(config.modules.system);
        assert_eq!(
            config.claude_tap_file,
            Some(PathBuf::from("C:\\t\\tap.json"))
        );
        assert!(parse_config("claude_tap_file = \"\"\n", PathBuf::from("d")).is_err());
        let codex = parse_config("codex_sessions_dir = \"C:\\\\s\"\n", PathBuf::from("d")).unwrap();
        assert_eq!(codex.codex_sessions_dir, Some(PathBuf::from("C:\\s")));
        assert!(parse_config("codex_sessions_dir = \"\"\n", PathBuf::from("d")).is_err());
        assert!(parse_config("[modules]\nbogus = true\n", PathBuf::from("d")).is_err());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("glance-config-test-{}", std::process::id()));
        let path = dir.join("helper.toml");
        let mut config = Config::with_defaults(PathBuf::from("d"));
        config.name = "Round Trip".to_string();
        config.port = 49000;
        config.adb_enabled = false;
        config.paused = true;
        config.modules.system = false;
        config.claude_tap_file = Some(PathBuf::from("C:\\x\\tap.json"));
        config.codex_sessions_dir = Some(PathBuf::from("C:\\x\\sessions"));
        save_config(&path, &config).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let loaded = parse_config(&text, PathBuf::from("d")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(loaded, config);
        let mut bad = config;
        bad.port = 0;
        assert!(config_to_text(&bad).is_err());
    }

    #[test]
    fn sanitizes_control_characters() {
        assert_eq!(sanitize_terminal("a\x1b[31m\tb"), "a[31mb");
    }

    #[test]
    fn names_are_bounded_and_clean() {
        assert!(valid_name("Desk"));
        assert!(valid_name("PC é"));
        assert!(valid_name(&"a".repeat(64)));
        // Surrounding spaces do not count toward the limit.
        assert!(valid_name(&format!(" {} ", "a".repeat(64))));
        assert!(!valid_name(&"a".repeat(65)));
        assert!(!valid_name(""));
        assert!(!valid_name("   "));
        assert!(!valid_name("line\nbreak"));
    }

    #[test]
    fn default_paths_live_under_the_user_profile() {
        assert!(
            default_config_path()
                .unwrap()
                .ends_with(Path::new("Glance").join("helper.toml"))
        );
        assert!(
            default_data_dir()
                .unwrap()
                .ends_with(Path::new("Glance").join("helper"))
        );
    }

    #[test]
    fn validate_names_each_bad_field() {
        let dir = PathBuf::from("d");
        let mut config = Config::with_defaults(dir.clone());
        config.name = "bad\nname".to_string();
        assert_eq!(
            validate(&config).unwrap_err(),
            "name must be 1 to 64 characters without control characters"
        );
        let mut config = Config::with_defaults(dir.clone());
        config.port = 0;
        assert_eq!(
            validate(&config).unwrap_err(),
            "port must be between 1 and 65535"
        );
        let mut config = Config::with_defaults(dir.clone());
        config.adb = " \t ".to_string();
        assert_eq!(validate(&config).unwrap_err(), "adb must be a path or adb");
        let mut config = Config::with_defaults(dir);
        config.claude_tap_file = Some(PathBuf::from(" "));
        assert_eq!(
            validate(&config).unwrap_err(),
            "claude_tap_file must be a file path"
        );
    }

    #[test]
    fn port_must_fit_a_u16() {
        let dir = PathBuf::from("d");
        assert!(parse_config("port = 65536\n", dir.clone()).is_err());
        assert!(parse_config("port = -1\n", dir.clone()).is_err());
        assert_eq!(parse_config("port = 65535\n", dir).unwrap().port, u16::MAX);
    }

    #[test]
    fn config_text_holds_every_field() {
        let mut config = Config::with_defaults(PathBuf::from("d"));
        config.paused = true;
        config.modules.system = false;
        let text = config_to_text(&config).unwrap();
        assert!(text.contains(&format!("port = {DEFAULT_PORT}")));
        assert!(text.contains("paused = true"));
        assert!(text.contains("[modules]"));
        assert!(text.contains("system = false"));
        // Invalid configs are refused before encoding.
        let mut bad = config;
        bad.name.clear();
        assert!(config_to_text(&bad).is_err());
    }

    #[test]
    fn load_or_create_writes_defaults_once() {
        let dir = std::env::temp_dir().join(format!("glance-config-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("helper.toml");
        let config = load_or_create_config(&path).unwrap();
        assert!(path.exists());
        assert_eq!(config.port, DEFAULT_PORT);
        let text = std::fs::read_to_string(&path).unwrap();
        // A second load reads the same file instead of rewriting it.
        assert_eq!(load_or_create_config(&path).unwrap(), config);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_reports_a_blocked_folder() {
        let dir = std::env::temp_dir().join(format!("glance-config-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let config = Config::with_defaults(PathBuf::from("d"));
        assert_eq!(
            save_config(&blocker.join("helper.toml"), &config).unwrap_err(),
            format!("could not create config folder {}", blocker.display())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
