//! TOML configuration for the Linux and Mac helper command.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use glance_helper_core::modules::{
    ClaudeUsageConfig, CodexUsageConfig, CustomConfig, DiskConfig, DockerConfig, DownloadsConfig,
    GithubConfig, MediaLibraryConfig, OpencodeUsageConfig, SystemConfig,
};
use glance_protocol::{Ident, PairingCode, PairingOffer};
use serde::Deserialize;

const DEFAULT_LISTEN: &str = "0.0.0.0:47800";

/// Parsed configuration for one helper.
#[derive(Clone, Debug)]
pub struct Config {
    /// Helper display name.
    pub name: String,
    /// Addresses to bind.
    pub listen: Vec<SocketAddr>,
    /// Optional advertise addresses; None means discover them at run time.
    pub advertise: Option<Vec<String>>,
    /// Data folder.
    pub data_dir: PathBuf,
    /// System module config when its section exists.
    pub system: Option<SystemConfig>,
    /// Whether the media session is shared; only the Mac has one.
    pub media: bool,
    /// Docker module config when its section exists.
    pub docker: Option<DockerConfig>,
    /// Custom values module config when its section exists.
    pub custom: Option<CustomConfig>,
    /// Downloads module config when its section exists.
    pub downloads: Option<DownloadsConfig>,
    /// Media library module config when its section exists.
    pub media_library: Option<MediaLibraryConfig>,
    /// Claude usage module config when its section exists.
    pub claude_usage: Option<ClaudeUsageConfig>,
    /// Codex usage module config when its section exists.
    pub codex_usage: Option<CodexUsageConfig>,
    /// OpenCode usage module config when its section exists. Without one it runs with the
    /// Claude or the Codex module.
    pub opencode_usage: Option<OpencodeUsageConfig>,
    /// GitHub module config when its section exists.
    pub github: Option<GithubConfig>,
}

impl Config {
    /// Default config path used when `--config` is absent.
    pub fn default_path() -> PathBuf {
        if cfg!(target_os = "macos") {
            mac_folder().join("config.toml")
        } else {
            PathBuf::from("/etc/glance-helper/config.toml")
        }
    }

    fn default_data_dir() -> PathBuf {
        if cfg!(target_os = "macos") {
            mac_folder().join("data")
        } else {
            PathBuf::from("/data")
        }
    }
}

/// The helper's own folder on a Mac.
fn mac_folder() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    home.join("Library/Application Support/Glance Helper")
}

/// The settings a Mac starts with: figures, music and AI usage, shared on the local network.
#[cfg(any(target_os = "macos", test))]
pub fn first_config(computer: Option<&str>) -> String {
    let name: String = computer
        .unwrap_or("Mac")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let name = if valid_name(&name) {
        name.as_str()
    } else {
        "Mac"
    };
    format!(
        "# Glance Helper settings. Restart the helper after a change.\n\
         name = {}\n\
         listen = [\"0.0.0.0:47800\"]\n\n\
         [modules.system]\n\n\
         [modules.media]\n\n\
         [modules.claude_usage]\n\n\
         [modules.codex_usage]\n\n\
         [modules.github]\n",
        toml::Value::String(name.to_owned())
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    name: String,
    #[serde(default)]
    listen: Option<Vec<String>>,
    #[serde(default)]
    advertise: Option<Vec<String>>,
    #[serde(default)]
    data_dir: Option<String>,
    #[serde(default)]
    modules: RawModules,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModules {
    #[serde(default)]
    system: Option<RawSystem>,
    #[serde(default)]
    media: Option<RawMedia>,
    #[serde(default)]
    docker: Option<RawDocker>,
    #[serde(default)]
    custom: Option<RawCustom>,
    #[serde(default)]
    downloads: Option<RawDownloads>,
    #[serde(default)]
    media_library: Option<RawMediaLibrary>,
    #[serde(default)]
    claude_usage: Option<RawClaudeUsage>,
    #[serde(default)]
    codex_usage: Option<RawCodexUsage>,
    #[serde(default)]
    opencode_usage: Option<RawOpencodeUsage>,
    #[serde(default)]
    github: Option<RawGithub>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMedia {
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSystem {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    proc: Option<String>,
    #[serde(default)]
    sys: Option<String>,
    #[serde(default)]
    interface: Option<String>,
    #[serde(default)]
    disks: Option<Vec<RawDisk>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDisk {
    label: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDocker {
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCustom {
    path: String,
    #[serde(default)]
    topic: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDownloads {
    url: String,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password_file: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMediaLibrary {
    #[serde(default)]
    sonarr_url: Option<String>,
    #[serde(default)]
    sonarr_api_key_file: Option<String>,
    #[serde(default)]
    radarr_url: Option<String>,
    #[serde(default)]
    radarr_api_key_file: Option<String>,
    #[serde(default)]
    mediarium_url: Option<String>,
    #[serde(default)]
    mediarium_api_key_file: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClaudeUsage {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    tap_file: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCodexUsage {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    sessions_dir: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOpencodeUsage {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    data_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGithub {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    token_file: Option<String>,
    #[serde(default)]
    repos: Vec<String>,
}

/// Loads and validates a TOML config file.
pub fn load_config(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|_| format!("could not read config {}", path.display()))?;
    parse_config(&text)
}

/// Parses and validates TOML config text.
pub fn parse_config(text: &str) -> Result<Config, String> {
    let raw: RawConfig = toml::from_str(text).map_err(|_| "invalid config file".to_string())?;
    if !valid_name(&raw.name) {
        return Err("name must be 1 to 64 characters without control characters".to_string());
    }

    let listen_strings = raw
        .listen
        .unwrap_or_else(|| vec![DEFAULT_LISTEN.to_string()]);
    if listen_strings.is_empty() {
        return Err("listen must contain at least one address".to_string());
    }
    let mut listen = Vec::with_capacity(listen_strings.len());
    for address in listen_strings {
        let parsed: SocketAddr = address
            .parse()
            .map_err(|_| "listen contains an invalid address".to_string())?;
        listen.push(parsed);
    }

    if let Some(advertise) = &raw.advertise {
        if advertise.len() > 8 {
            return Err("advertise may contain at most 8 addresses".to_string());
        }
        if !advertise.is_empty() {
            validate_advertise(advertise, &raw.name)?;
        }
    }

    let data_dir = raw
        .data_dir
        .map_or_else(Config::default_data_dir, PathBuf::from);
    if data_dir.as_os_str().is_empty() {
        return Err("data_dir must not be empty".to_string());
    }

    let system = raw
        .modules
        .system
        .filter(|raw| on(raw.enabled))
        .map(parse_system)
        .transpose()?;
    let docker = raw.modules.docker.map(parse_docker).transpose()?;
    let custom = raw.modules.custom.map(parse_custom).transpose()?;
    let downloads = raw.modules.downloads.map(parse_downloads).transpose()?;
    let media_library = raw
        .modules
        .media_library
        .map(parse_media_library)
        .transpose()?;
    let claude_usage = raw
        .modules
        .claude_usage
        .filter(|raw| on(raw.enabled))
        .map(parse_claude_usage)
        .transpose()?;
    let codex_usage = raw
        .modules
        .codex_usage
        .filter(|raw| on(raw.enabled))
        .map(parse_codex_usage)
        .transpose()?;
    let opencode_usage = match raw.modules.opencode_usage {
        Some(raw) if on(raw.enabled) => Some(parse_opencode_usage(raw)?),
        Some(_) => None,
        None => (claude_usage.is_some() || codex_usage.is_some()).then(Default::default),
    };
    let github = raw
        .modules
        .github
        .filter(|raw| on(raw.enabled))
        .map(parse_github)
        .transpose()?;

    Ok(Config {
        name: raw.name,
        listen,
        advertise: raw.advertise,
        data_dir,
        system,
        media: raw.modules.media.is_some_and(|raw| on(raw.enabled)),
        docker,
        custom,
        downloads,
        media_library,
        claude_usage,
        codex_usage,
        opencode_usage,
        github,
    })
}

/// A module with a section runs unless the section says `enabled = false`.
fn on(enabled: Option<bool>) -> bool {
    enabled.unwrap_or(true)
}

fn parse_system(raw: RawSystem) -> Result<SystemConfig, String> {
    let proc_dir = raw.proc.unwrap_or_else(|| "/proc".to_string());
    let sys_dir = raw.sys.unwrap_or_else(|| "/sys".to_string());
    if proc_dir.is_empty() || sys_dir.is_empty() {
        return Err("module system paths must not be empty".to_string());
    }
    let interface = match raw.interface {
        Some(interface) if interface.trim().is_empty() => {
            return Err("module system interface must not be empty".to_string());
        }
        Some(interface) => Some(interface),
        None => None,
    };
    let disks_raw = raw.disks.unwrap_or_default();
    if disks_raw.len() > 8 {
        return Err("module system supports at most 8 disks".to_string());
    }
    let mut labels = BTreeSet::new();
    let mut disks = Vec::with_capacity(disks_raw.len());
    for disk in disks_raw {
        if !valid_label(&disk.label) {
            return Err("module system disk label is invalid".to_string());
        }
        if !labels.insert(disk.label.clone()) {
            return Err("module system disk labels must be unique".to_string());
        }
        if disk.path.trim().is_empty() {
            return Err("module system disk path must not be empty".to_string());
        }
        disks.push(DiskConfig {
            label: disk.label,
            path: PathBuf::from(disk.path),
        });
    }
    Ok(SystemConfig {
        proc_dir: PathBuf::from(proc_dir),
        sys_dir: PathBuf::from(sys_dir),
        interface,
        disks,
    })
}

fn parse_docker(raw: RawDocker) -> Result<DockerConfig, String> {
    validate_http_url(&raw.url, "docker")?;
    Ok(DockerConfig { url: raw.url })
}

fn parse_custom(raw: RawCustom) -> Result<CustomConfig, String> {
    if raw.path.trim().is_empty() || raw.path.chars().any(char::is_control) {
        return Err("module custom path must not be empty".to_string());
    }
    if let Some(topic) = &raw.topic {
        glance_protocol::Topic::parse(topic.trim())
            .map_err(|_| "module custom topic is invalid".to_string())?;
    }
    Ok(CustomConfig {
        path: PathBuf::from(raw.path),
        topic: raw.topic,
    })
}

fn validate_advertise(addresses: &[String], name: &str) -> Result<(), String> {
    let helper_id = Ident::parse("h0").map_err(|_| "invalid internal helper id".to_string())?;
    let offer = PairingOffer {
        helper_id,
        name: name.to_string(),
        addresses: addresses.to_vec(),
        fingerprint: [0u8; 32],
        code: PairingCode::from_random(0),
    };
    offer
        .to_uri()
        .map(|_| ())
        .map_err(|_| "advertise contains an invalid address".to_string())
}

fn parse_downloads(raw: RawDownloads) -> Result<DownloadsConfig, String> {
    validate_http_url(&raw.url, "downloads")?;
    if let Some(password_file) = &raw.password_file {
        validate_path(password_file, "downloads", "password_file")?;
    }
    Ok(DownloadsConfig {
        url: raw.url,
        username: raw.username,
        password_file: raw.password_file.map(PathBuf::from),
    })
}

fn parse_media_library(raw: RawMediaLibrary) -> Result<MediaLibraryConfig, String> {
    for url in [&raw.sonarr_url, &raw.radarr_url, &raw.mediarium_url]
        .into_iter()
        .flatten()
    {
        validate_http_url(url, "media_library")?;
    }
    if let Some(file) = &raw.sonarr_api_key_file {
        validate_path(file, "media_library", "sonarr_api_key_file")?;
    }
    if let Some(file) = &raw.radarr_api_key_file {
        validate_path(file, "media_library", "radarr_api_key_file")?;
    }
    if let Some(file) = &raw.mediarium_api_key_file {
        validate_path(file, "media_library", "mediarium_api_key_file")?;
    }
    Ok(MediaLibraryConfig {
        sonarr_url: raw.sonarr_url,
        sonarr_key_file: raw.sonarr_api_key_file.map(PathBuf::from),
        radarr_url: raw.radarr_url,
        radarr_key_file: raw.radarr_api_key_file.map(PathBuf::from),
        mediarium_url: raw.mediarium_url,
        mediarium_key_file: raw.mediarium_api_key_file.map(PathBuf::from),
    })
}

fn parse_claude_usage(raw: RawClaudeUsage) -> Result<ClaudeUsageConfig, String> {
    if let Some(tap_file) = &raw.tap_file {
        validate_path(tap_file, "claude_usage", "tap_file")?;
    }
    Ok(ClaudeUsageConfig {
        tap_file: raw.tap_file.map(PathBuf::from),
        label: "Claude".to_string(),
    })
}

fn parse_codex_usage(raw: RawCodexUsage) -> Result<CodexUsageConfig, String> {
    if let Some(sessions_dir) = &raw.sessions_dir {
        validate_path(sessions_dir, "codex_usage", "sessions_dir")?;
    }
    let mut config = CodexUsageConfig {
        sessions_dir: raw.sessions_dir.map(PathBuf::from),
        ..CodexUsageConfig::default()
    };
    if let Some(label) = raw.label {
        if label.trim().is_empty() || !valid_label(&label) {
            return Err("module codex_usage label is invalid".to_string());
        }
        config.label = label;
    }
    Ok(config)
}

fn parse_opencode_usage(raw: RawOpencodeUsage) -> Result<OpencodeUsageConfig, String> {
    if let Some(data_dir) = &raw.data_dir {
        validate_path(data_dir, "opencode_usage", "data_dir")?;
    }
    Ok(OpencodeUsageConfig {
        data_dir: raw.data_dir.map(PathBuf::from),
    })
}

fn parse_github(raw: RawGithub) -> Result<GithubConfig, String> {
    if let Some(token_file) = &raw.token_file {
        validate_path(token_file, "github", "token_file")?;
    }
    Ok(GithubConfig {
        token_file: raw.token_file.map(PathBuf::from),
        repos: raw.repos,
    })
}

fn validate_path(path: &str, module: &str, key: &str) -> Result<(), String> {
    if path.trim().is_empty() || path.chars().any(char::is_control) {
        return Err(format!(
            "module {module} {key} must not be empty or contain control characters"
        ));
    }
    Ok(())
}

fn validate_http_url(url: &str, module: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("module {module} url must start with http://"))?;
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("module {module} url is invalid"));
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(format!("module {module} url has no host"));
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return Err(format!("module {module} url has an invalid IPv6 host"));
        };
        if host.is_empty() {
            return Err(format!("module {module} url has no host"));
        }
        if let Some(port) = tail.strip_prefix(':') {
            validate_port(port, module)?;
        } else if !tail.is_empty() {
            return Err(format!("module {module} url is invalid"));
        }
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return Err(format!("module {module} url has no host"));
        }
        validate_port(port, module)?;
    }
    Ok(())
}

fn validate_port(port: &str, module: &str) -> Result<(), String> {
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("module {module} url has an invalid port"));
    }
    match port.parse::<u16>() {
        Ok(1..=65535) => Ok(()),
        _ => Err(format!("module {module} url has an invalid port")),
    }
}

fn valid_name(name: &str) -> bool {
    if name.chars().any(char::is_control) {
        return false;
    }
    let count = name.trim().chars().count();
    (1..=64).contains(&count)
}

fn valid_label(label: &str) -> bool {
    if label.chars().any(char::is_control) {
        return false;
    }
    (1..=64).contains(&label.chars().count())
}

/// Removes control characters before printing phone names to a terminal.
pub fn sanitize_terminal(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_first_config_of_a_mac_is_valid() {
        for name in [Some("Kay's \"Mac\" \\ mini"), Some("  "), Some("\n"), None] {
            let config = parse_config(&first_config(name)).unwrap();
            assert!(config.media && config.system.is_some());
            assert!(config.claude_usage.is_some() && config.codex_usage.is_some());
            assert!(config.opencode_usage.is_some() && config.github.is_some());
            assert_eq!(config.listen[0].port(), 47_800);
        }
        let named = parse_config(&first_config(Some("Kay's \"Mac\""))).unwrap();
        assert_eq!(named.name, "Kay's \"Mac\"");
        assert_eq!(parse_config(&first_config(None)).unwrap().name, "Mac");
    }

    #[test]
    fn example_file_parses() {
        let text = include_str!("../config.example.toml");
        let config = parse_config(text).unwrap();
        assert_eq!(config.name, "Test helper");
        assert_eq!(config.listen, vec!["0.0.0.0:47800".parse().unwrap()]);
        assert_eq!(config.data_dir, PathBuf::from("/data"));
        assert_eq!(config.advertise, Some(vec!["192.0.2.10:47800".to_string()]));
        let system = config.system.unwrap();
        assert_eq!(system.proc_dir, PathBuf::from("/host/proc"));
        assert_eq!(system.sys_dir, PathBuf::from("/host/sys"));
        assert_eq!(system.interface.as_deref(), Some("eth0"));
        assert_eq!(system.disks.len(), 1);
        assert_eq!(system.disks[0].label, "root");
        let docker = config.docker.unwrap();
        assert_eq!(docker.url, "http://127.0.0.1:2375");
        let downloads = config.downloads.unwrap();
        assert_eq!(downloads.url, "http://127.0.0.1:8080");
        assert_eq!(downloads.username.as_deref(), Some("admin"));
        assert_eq!(
            downloads.password_file,
            Some(PathBuf::from("/run/secrets/qbittorrent-password"))
        );
        let media = config.media_library.unwrap();
        assert_eq!(media.sonarr_url.as_deref(), Some("http://127.0.0.1:8989"));
        assert_eq!(
            media.sonarr_key_file,
            Some(PathBuf::from("/run/secrets/sonarr-api-key"))
        );
        assert_eq!(media.radarr_url.as_deref(), Some("http://127.0.0.1:7878"));
        assert_eq!(
            media.radarr_key_file,
            Some(PathBuf::from("/run/secrets/radarr-api-key"))
        );
        assert_eq!(
            media.mediarium_url.as_deref(),
            Some("http://127.0.0.1:8264")
        );
        assert_eq!(
            media.mediarium_key_file,
            Some(PathBuf::from("/run/secrets/mediarium-api-key"))
        );
        let claude = config.claude_usage.unwrap();
        assert_eq!(
            claude.tap_file,
            Some(PathBuf::from("/tap/claude-usage.json"))
        );
        assert_eq!(claude.label, "Claude");
        let github = config.github.unwrap();
        assert_eq!(
            github.token_file,
            Some(PathBuf::from("/run/secrets/github-token"))
        );
        assert!(github.repos.is_empty());
        assert!(config.custom.is_none());
    }

    #[test]
    fn new_module_sections_validate_and_default() {
        let downloads_only_url = parse_config(
            "name = \"Test helper\"\n[modules.downloads]\nurl = \"http://[::1]:8080/\"\n",
        )
        .unwrap();
        let downloads = downloads_only_url.downloads.unwrap();
        assert_eq!(downloads.url, "http://[::1]:8080/");
        assert!(downloads.username.is_none());
        assert!(downloads.password_file.is_none());

        let custom_ports = parse_config(
            "name = \"Test helper\"\n[modules.media_library]\nsonarr_url = \"http://[2001:db8::1]:8989\"\nradarr_url = \"http://127.0.0.1:7878/radarr\"\n",
        )
        .unwrap();
        let media = custom_ports.media_library.unwrap();
        assert_eq!(
            media.sonarr_url.as_deref(),
            Some("http://[2001:db8::1]:8989")
        );
        assert_eq!(
            media.radarr_url.as_deref(),
            Some("http://127.0.0.1:7878/radarr")
        );

        let github = parse_config(
            "name = \"Test helper\"\n[modules.github]\ntoken_file = \"/run/secrets/gh\"\nrepos = [\"o/r\"]\n",
        )
        .unwrap()
        .github
        .unwrap();
        assert_eq!(github.token_file, Some(PathBuf::from("/run/secrets/gh")));
        assert_eq!(github.repos, vec!["o/r".to_string()]);
        // Without a file, the login of the GitHub CLI is used.
        let github = parse_config("name = \"Test helper\"\n[modules.github]\n").unwrap();
        assert_eq!(github.github.unwrap().token_file, None);

        let opencode = |modules: &str| {
            let text = format!("name = \"Test helper\"\n{modules}");
            parse_config(&text).unwrap().opencode_usage
        };
        assert_eq!(opencode(""), None);
        assert!(opencode("[modules.codex_usage]\n").is_some());
        assert_eq!(
            opencode("[modules.codex_usage]\n[modules.opencode_usage]\nenabled = false\n"),
            None
        );
        assert_eq!(
            opencode("[modules.opencode_usage]\ndata_dir = \"/opencode\"\n")
                .unwrap()
                .data_dir,
            Some(PathBuf::from("/opencode"))
        );

        let claude = parse_config("name = \"Test helper\"\n[modules.claude_usage]\n").unwrap();
        assert_eq!(claude.claude_usage.unwrap().tap_file, None);

        let codex = parse_config("name = \"Test helper\"\n[modules.codex_usage]\n").unwrap();
        assert_eq!(codex.codex_usage, Some(CodexUsageConfig::default()));
        let codex = parse_config(
            "name = \"Test helper\"\n[modules.codex_usage]\nsessions_dir = \"/codex\"\nlabel = \"work\"\n",
        )
        .unwrap()
        .codex_usage
        .unwrap();
        assert_eq!(codex.sessions_dir, Some(PathBuf::from("/codex")));
        assert_eq!(codex.label, "work");
    }

    #[test]
    fn bad_new_module_fields_rejected() {
        let cases = [
            (
                "name = \"Test helper\"\n[modules.downloads]\nurl = \"https://x\"\n",
                "module downloads url must start with http://",
            ),
            (
                "name = \"Test helper\"\n[modules.downloads]\nurl = \"http://127.0.0.1:8080\"\npassword_file = \" \"\n",
                "module downloads password_file must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.downloads]\nurl = \"http://127.0.0.1:bad\"\n",
                "module downloads url has an invalid port",
            ),
            (
                "name = \"Test helper\"\n[modules.downloads]\nurl = \"http://[::1\"\n",
                "module downloads url has an invalid IPv6 host",
            ),
            (
                "name = \"Test helper\"\n[modules.downloads]\nurl = \"http://[::1]x\"\n",
                "module downloads url is invalid",
            ),
            (
                "name = \"Test helper\"\n[modules.media_library]\nsonarr_url = \"ftp://x\"\n",
                "module media_library url must start with http://",
            ),
            (
                "name = \"Test helper\"\n[modules.media_library]\nsonarr_api_key_file = \"\"\n",
                "module media_library sonarr_api_key_file must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.media_library]\nradarr_api_key_file = \"\\u0001\"\n",
                "module media_library radarr_api_key_file must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.claude_usage]\ntap_file = \"\"\n",
                "module claude_usage tap_file must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.codex_usage]\nsessions_dir = \"\"\n",
                "module codex_usage sessions_dir must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.codex_usage]\nlabel = \" \"\n",
                "module codex_usage label is invalid",
            ),
            (
                "name = \"Test helper\"\n[modules.opencode_usage]\ndata_dir = \"\"\n",
                "module opencode_usage data_dir must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.github]\ntoken_file = \"\\t\"\n",
                "module github token_file must not be empty or contain control characters",
            ),
            (
                "name = \"Test helper\"\n[modules.github]\ntoken_file = \"/run/secret\"\nunknown = 1\n",
                "invalid config file",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parse_config(text).unwrap_err(), expected, "case: {text}");
        }
    }

    #[test]
    fn a_module_can_be_switched_off_and_keep_its_settings() {
        let text = "name = \"A\"\n[modules.system]\nenabled = false\ninterface = \"eth0\"\n\
                    [modules.media]\nenabled = false\n[modules.codex_usage]\nenabled = true\n";
        let config = parse_config(text).unwrap();
        assert!(config.system.is_none());
        assert!(!config.media);
        assert!(config.codex_usage.is_some());
    }

    #[test]
    fn defaults_without_optional_fields() {
        let config = parse_config("name = \"Test helper\"\n").unwrap();
        assert_eq!(config.listen, vec!["0.0.0.0:47800".parse().unwrap()]);
        assert_eq!(config.data_dir, Config::default_data_dir());
        assert!(config.advertise.is_none());
        assert!(config.system.is_none());
        assert!(config.docker.is_none());
        assert!(config.custom.is_none());
        assert!(config.downloads.is_none());
        assert!(config.media_library.is_none());
        assert!(config.claude_usage.is_none());
        assert!(config.codex_usage.is_none());
        assert!(config.opencode_usage.is_none());
        assert!(config.github.is_none());
    }

    #[test]
    fn unknown_key_rejected() {
        let text = "name = \"Test helper\"\nextra = true\n";
        assert_eq!(parse_config(text).unwrap_err(), "invalid config file");
        let nested = "name = \"Test helper\"\n[modules.system]\nbogus = 1\n";
        assert_eq!(parse_config(nested).unwrap_err(), "invalid config file");
    }

    #[test]
    fn missing_or_bad_name_rejected() {
        assert_eq!(
            parse_config("listen = [\"192.0.2.1:1\"]\n").unwrap_err(),
            "invalid config file"
        );
        assert_eq!(
            parse_config("name = \"  \"\n").unwrap_err(),
            "name must be 1 to 64 characters without control characters"
        );
    }

    #[test]
    fn bad_addresses_rejected() {
        assert_eq!(
            parse_config("name = \"Test helper\"\nlisten = [\"not-an-address\"]\n").unwrap_err(),
            "listen contains an invalid address"
        );
        assert_eq!(
            parse_config("name = \"Test helper\"\nlisten = []\n").unwrap_err(),
            "listen must contain at least one address"
        );
        assert_eq!(
            parse_config("name = \"Test helper\"\nadvertise = [\"bad\"]\n").unwrap_err(),
            "advertise contains an invalid address"
        );
        assert_eq!(
            parse_config("name = \"Test helper\"\nadvertise = [\"192.0.2.1:0\"]\n").unwrap_err(),
            "advertise contains an invalid address"
        );
        assert_eq!(
            parse_config(
                "name = \"Test helper\"\n[modules.docker]\nurl = \"https://127.0.0.1:1\"\n"
            )
            .unwrap_err(),
            "module docker url must start with http://"
        );
    }

    #[test]
    fn too_many_disks_rejected() {
        let disks = (0..9)
            .map(|i| format!("{{ label = \"d{i}\", path = \"/\" }}"))
            .collect::<Vec<_>>()
            .join(", ");
        let text = format!("name = \"Test helper\"\n[modules.system]\ndisks = [{disks}]\n");
        assert_eq!(
            parse_config(&text).unwrap_err(),
            "module system supports at most 8 disks"
        );
    }

    #[test]
    fn sanitizes_control_characters() {
        assert_eq!(sanitize_terminal("Test\x1b[31m\tphone"), "Test[31mphone");
    }
}
