//! TOML configuration for the Linux helper command.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use glance_helper_core::modules::{CustomConfig, DiskConfig, DockerConfig, SystemConfig};
use glance_protocol::{Ident, PairingCode, PairingOffer};
use serde::Deserialize;

const DEFAULT_CONFIG_PATH: &str = "/etc/glance-helper/config.toml";
const DEFAULT_LISTEN: &str = "0.0.0.0:47800";
const DEFAULT_DATA_DIR: &str = "/data";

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
    /// Docker module config when its section exists.
    pub docker: Option<DockerConfig>,
    /// Custom values module config when its section exists.
    pub custom: Option<CustomConfig>,
}

impl Config {
    /// Default config path used when `--config` is absent.
    pub fn default_path() -> &'static Path {
        Path::new(DEFAULT_CONFIG_PATH)
    }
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
    docker: Option<RawDocker>,
    #[serde(default)]
    custom: Option<RawCustom>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSystem {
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

    let data_dir = raw.data_dir.unwrap_or_else(|| DEFAULT_DATA_DIR.to_string());
    if data_dir.is_empty() {
        return Err("data_dir must not be empty".to_string());
    }

    let system = raw.modules.system.map(parse_system).transpose()?;
    let docker = raw.modules.docker.map(parse_docker).transpose()?;
    let custom = raw.modules.custom.map(parse_custom).transpose()?;

    Ok(Config {
        name: raw.name,
        listen,
        advertise: raw.advertise,
        data_dir: PathBuf::from(data_dir),
        system,
        docker,
        custom,
    })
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
    validate_http_url(&raw.url)?;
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

fn validate_http_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "module docker url must start with http://".to_string())?;
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("module docker url is invalid".to_string());
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("module docker url has no host".to_string());
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return Err("module docker url has an invalid IPv6 host".to_string());
        };
        if host.is_empty() {
            return Err("module docker url has no host".to_string());
        }
        if let Some(port) = tail.strip_prefix(':') {
            validate_port(port)?;
        } else if !tail.is_empty() {
            return Err("module docker url is invalid".to_string());
        }
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return Err("module docker url has no host".to_string());
        }
        validate_port(port)?;
    }
    Ok(())
}

fn validate_port(port: &str) -> Result<(), String> {
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err("module docker url has an invalid port".to_string());
    }
    match port.parse::<u16>() {
        Ok(1..=65535) => Ok(()),
        _ => Err("module docker url has an invalid port".to_string()),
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
    }

    #[test]
    fn defaults_without_optional_fields() {
        let config = parse_config("name = \"Test helper\"\n").unwrap();
        assert_eq!(config.listen, vec!["0.0.0.0:47800".parse().unwrap()]);
        assert_eq!(config.data_dir, PathBuf::from("/data"));
        assert!(config.advertise.is_none());
        assert!(config.system.is_none());
        assert!(config.docker.is_none());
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
