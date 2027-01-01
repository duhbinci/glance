//! Linux and Mac helper command-line program. The Mac app runs it in the background.

mod config;
mod control;
mod logs;

use std::fs::{self, OpenOptions};
use std::net::IpAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

#[cfg(not(target_os = "macos"))]
use glance_helper_core::modules::SystemModule;
use glance_helper_core::modules::{
    AiActivityConfig, AiActivityModule, ClaudeUsageModule, CodexUsageModule, CustomModule,
    DockerModule, DownloadsModule, GithubModule, MediaLibraryModule, OpencodeUsageModule,
};
#[cfg(target_os = "macos")]
use glance_helper_core::modules::{MacMediaModule, MacSystemModule};
use glance_helper_core::{Helper, HelperConfig};
use glance_protocol::{Ident, PairingOffer, Permissions};
use qrcode::QrCode;
use qrcode::types::{Color, EcLevel};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::watch;

use crate::config::{Config, load_config, sanitize_terminal};
use crate::control::{RunState, serve_control, socket_path};

const HELP: &str = "\
glance-helper - Glance helper for Linux and Mac

Usage:
  glance-helper run [--config <path>]
  glance-helper pair [--config <path>] [--allow media,actions] [--text-only]
  glance-helper devices [--config <path>]
  glance-helper revoke <id> [--config <path>]
  glance-helper status [--config <path>]
  glance-helper --help
  glance-helper --version
";

const CONTROL_IO_LIMIT: Duration = Duration::from_secs(5);

enum ParsedCommand {
    Run {
        config: PathBuf,
    },
    Pair {
        config: PathBuf,
        permissions: Permissions,
        text_only: bool,
    },
    Devices {
        config: PathBuf,
    },
    Revoke {
        config: PathBuf,
        id: Ident,
    },
    Status {
        config: PathBuf,
    },
    Help,
}

enum ParseResult {
    Parsed(ParsedCommand),
    Unknown(String),
    Error(String),
}

#[tokio::main]
async fn main() -> ExitCode {
    let code = match run_cli().await {
        Ok(code) => code,
        Err(message) => {
            eprintln!("{message}");
            1
        }
    };
    ExitCode::from(code)
}

async fn run_cli() -> Result<u8, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print!("{HELP}");
        return Ok(2);
    }
    if args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h" | "help") {
        print!("{HELP}");
        return Ok(0);
    }
    if args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V" | "version") {
        println!("glance-helper {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    match parse_args(&args) {
        ParseResult::Parsed(ParsedCommand::Help) => {
            print!("{HELP}");
            Ok(0)
        }
        ParseResult::Unknown(command) => {
            let _ = command;
            print!("{HELP}");
            Ok(2)
        }
        ParseResult::Error(message) => Err(message),
        ParseResult::Parsed(command) => execute(command).await,
    }
}

fn parse_args(args: &[String]) -> ParseResult {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return ParseResult::Parsed(ParsedCommand::Help);
    }
    let Some(command) = args.first() else {
        return ParseResult::Unknown(String::new());
    };
    let rest = &args[1..];
    match command.as_str() {
        "run" => match parse_common_config(rest, false) {
            Ok((config, _, _)) => ParseResult::Parsed(ParsedCommand::Run { config }),
            Err(ParseError::UnexpectedOption(value)) => {
                ParseResult::Error(format!("unknown option: {value}"))
            }
            Err(ParseError::Message(message)) => ParseResult::Error(message),
        },
        "pair" => match parse_pair(rest) {
            Ok(parsed) => ParseResult::Parsed(parsed),
            Err(ParseError::UnexpectedOption(value)) => {
                ParseResult::Error(format!("unknown option: {value}"))
            }
            Err(ParseError::Message(message)) => ParseResult::Error(message),
        },
        "devices" => match parse_common_config(rest, false) {
            Ok((config, _, _)) => ParseResult::Parsed(ParsedCommand::Devices { config }),
            Err(ParseError::UnexpectedOption(value)) => {
                ParseResult::Error(format!("unknown option: {value}"))
            }
            Err(ParseError::Message(message)) => ParseResult::Error(message),
        },
        "status" => match parse_common_config(rest, false) {
            Ok((config, _, _)) => ParseResult::Parsed(ParsedCommand::Status { config }),
            Err(ParseError::UnexpectedOption(value)) => {
                ParseResult::Error(format!("unknown option: {value}"))
            }
            Err(ParseError::Message(message)) => ParseResult::Error(message),
        },
        "revoke" => match parse_revoke(rest) {
            Ok(parsed) => ParseResult::Parsed(parsed),
            Err(ParseError::UnexpectedOption(value)) => {
                ParseResult::Error(format!("unknown option: {value}"))
            }
            Err(ParseError::Message(message)) => ParseResult::Error(message),
        },
        other => ParseResult::Unknown(other.to_string()),
    }
}

enum ParseError {
    UnexpectedOption(String),
    Message(String),
}

fn parse_config_flag(
    args: &[String],
    index: &mut usize,
    config: &mut PathBuf,
) -> Result<bool, ParseError> {
    let arg = &args[*index];
    if arg == "--config" {
        *index += 1;
        let Some(value) = args.get(*index) else {
            return Err(ParseError::Message("--config needs a path".to_string()));
        };
        *config = PathBuf::from(value);
        Ok(true)
    } else if let Some(value) = arg.strip_prefix("--config=") {
        if value.is_empty() {
            return Err(ParseError::Message("--config needs a path".to_string()));
        }
        *config = PathBuf::from(value);
        Ok(true)
    } else {
        Ok(false)
    }
}

fn parse_common_config(
    args: &[String],
    allow_positional: bool,
) -> Result<(PathBuf, Option<String>, bool), ParseError> {
    let mut config = Config::default_path();
    let mut index = 0;
    let mut positional = None;
    while index < args.len() {
        if parse_config_flag(args, &mut index, &mut config)? {
            index += 1;
            continue;
        }
        let arg = &args[index];
        if arg.starts_with('-') {
            return Err(ParseError::UnexpectedOption(arg.clone()));
        }
        if !allow_positional || positional.is_some() {
            return Err(ParseError::Message("unexpected argument".to_string()));
        }
        positional = Some(arg.clone());
        index += 1;
    }
    Ok((config, positional, true))
}

fn parse_revoke(args: &[String]) -> Result<ParsedCommand, ParseError> {
    let (config, positional, _) = parse_common_config(args, true)?;
    let Some(id_text) = positional else {
        return Err(ParseError::Message("revoke needs a device id".to_string()));
    };
    let id =
        Ident::parse(&id_text).map_err(|_| ParseError::Message("invalid device id".to_string()))?;
    Ok(ParsedCommand::Revoke { config, id })
}

fn parse_pair(args: &[String]) -> Result<ParsedCommand, ParseError> {
    let mut config = Config::default_path();
    let mut permissions = Permissions {
        view: true,
        media: false,
        actions: false,
    };
    let mut text_only = false;
    let mut index = 0;
    while index < args.len() {
        if parse_config_flag(args, &mut index, &mut config)? {
            index += 1;
            continue;
        }
        let arg = &args[index];
        if arg == "--text-only" {
            text_only = true;
            index += 1;
            continue;
        }
        if arg == "--allow" || arg.starts_with("--allow=") {
            let value = if arg == "--allow" {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(ParseError::Message("--allow needs a value".to_string()));
                };
                value.clone()
            } else {
                arg.strip_prefix("--allow=").unwrap_or("").to_string()
            };
            if value.is_empty() {
                return Err(ParseError::Message("--allow needs a value".to_string()));
            }
            for item in value.split(',') {
                match item.trim() {
                    "media" => permissions.media = true,
                    "actions" => permissions.actions = true,
                    "" => return Err(ParseError::Message("--allow needs a value".to_string())),
                    _ => {
                        return Err(ParseError::Message(
                            "--allow accepts only media and actions".to_string(),
                        ));
                    }
                }
            }
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            return Err(ParseError::UnexpectedOption(arg.clone()));
        }
        return Err(ParseError::Message("unexpected argument".to_string()));
    }
    Ok(ParsedCommand::Pair {
        config,
        permissions,
        text_only,
    })
}

async fn execute(command: ParsedCommand) -> Result<u8, String> {
    match command {
        ParsedCommand::Run { config } => run_helper(config).await,
        ParsedCommand::Pair {
            config,
            permissions,
            text_only,
        } => pair_command(&config, permissions, text_only).await,
        ParsedCommand::Devices { config } => devices_command(&config).await,
        ParsedCommand::Revoke { config, id } => revoke_command(&config, &id).await,
        ParsedCommand::Status { config } => status_command(&config).await,
        ParsedCommand::Help => Ok(0),
    }
}

fn init_logging() {
    let level = match std::env::var("GLANCE_LOG").ok().as_deref() {
        Some("off") => tracing::level_filters::LevelFilter::OFF,
        Some("error") => tracing::level_filters::LevelFilter::ERROR,
        Some("warn") => tracing::level_filters::LevelFilter::WARN,
        Some("info") | None => tracing::level_filters::LevelFilter::INFO,
        Some("debug") => tracing::level_filters::LevelFilter::DEBUG,
        Some("trace") => tracing::level_filters::LevelFilter::TRACE,
        Some(_) => tracing::level_filters::LevelFilter::INFO,
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(|| logs::Tee)
        .with_ansi(false)
        .with_max_level(level)
        .try_init();
}

fn prepare_data_dir(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|_| format!("could not create data folder {}", data_dir.display()))?;
    fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| format!("could not secure data folder {}", data_dir.display()))?;
    Ok(())
}

fn acquire_lock(data_dir: &Path) -> Result<fs::File, String> {
    let lock_path = data_dir.join("helper.lock");
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true).mode(0o600);
    let file = options
        .open(&lock_path)
        .map_err(|_| format!("could not open lock in {}", data_dir.display()))?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(rustix::io::Errno::WOULDBLOCK) => {
            Err("another glance-helper is already using this data folder".to_string())
        }
        Err(_) => Err("could not lock the data folder".to_string()),
    }
}

fn build_modules(config: &Config) -> Result<Vec<Box<dyn glance_helper_core::Module>>, String> {
    let mut modules: Vec<Box<dyn glance_helper_core::Module>> = Vec::new();
    if let Some(system) = config.system.clone() {
        #[cfg(target_os = "macos")]
        let module = MacSystemModule::new(system.disks);
        #[cfg(not(target_os = "macos"))]
        let module = SystemModule::new(system);
        modules.push(Box::new(module.map_err(str::to_string)?));
    }
    if config.media {
        #[cfg(target_os = "macos")]
        modules.push(Box::new(MacMediaModule::new().map_err(str::to_string)?));
        #[cfg(not(target_os = "macos"))]
        tracing::warn!("module media works only on a Mac");
    }
    if let Some(docker) = config.docker.clone() {
        let module = DockerModule::new(docker).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(custom) = config.custom.clone() {
        let module = CustomModule::new(custom).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(downloads) = config.downloads.clone() {
        let module = DownloadsModule::new(downloads).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(media_library) = config.media_library.clone() {
        let module = MediaLibraryModule::new(media_library).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(claude_usage) = config.claude_usage.clone() {
        let module = ClaudeUsageModule::with_config(claude_usage).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(codex_usage) = config.codex_usage.clone() {
        let module = CodexUsageModule::with_config(codex_usage).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(opencode_usage) = config.opencode_usage.clone() {
        let module = OpencodeUsageModule::new(opencode_usage).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    // OpenCode's module runs whenever one of the others does.
    let opencode = config.opencode_usage.as_ref();
    if opencode.is_some() || config.claude_usage.is_some() || config.codex_usage.is_some() {
        let activity = AiActivityConfig {
            claude_dir: None,
            codex_dir: config
                .codex_usage
                .as_ref()
                .and_then(|codex| codex.sessions_dir.clone()),
            opencode_dir: opencode.and_then(|opencode| opencode.data_dir.clone()),
        };
        let module = AiActivityModule::new(activity).map_err(str::to_string)?;
        modules.push(Box::new(module));
    }
    if let Some(github) = config.github.clone() {
        match GithubModule::new(github) {
            Ok(module) => modules.push(Box::new(module)),
            Err(error) => {
                let key = if error.contains("token") {
                    "token_file"
                } else {
                    "repos"
                };
                tracing::warn!(module = "github", key, "module disabled: {error}");
            }
        }
    }
    Ok(modules)
}

/// Writes the starting settings when the Mac's own settings file does not exist yet.
#[cfg(target_os = "macos")]
async fn write_first_config(path: &Path) -> Result<(), String> {
    if path.exists() || path != Config::default_path() {
        return Ok(());
    }
    let computer = glance_helper_core::modules::computer_name().await;
    let text = config::first_config(computer.as_deref());
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, text))
        .map_err(|_| format!("could not write {}", path.display()))
}

async fn run_helper(config_path: PathBuf) -> Result<u8, String> {
    #[cfg(target_os = "macos")]
    write_first_config(&config_path).await?;
    let config = load_config(&config_path)?;
    init_logging();
    prepare_data_dir(&config.data_dir)?;
    let lock = acquire_lock(&config.data_dir)?;

    let modules = build_modules(&config)?;
    let helper_config = HelperConfig::new(
        config.data_dir.clone(),
        config.name.clone(),
        config.listen.clone(),
    );
    let helper = Helper::start(helper_config, modules)
        .await
        .map_err(|error| error.to_string())?;

    let port = helper
        .local_addrs()
        .first()
        .map(|address| address.port())
        .unwrap_or(0);
    let advertise = match config.advertise.clone() {
        Some(addresses) => addresses,
        None => discover_advertise(port),
    };
    if advertise.is_empty() {
        tracing::warn!("no advertise address found; set advertise in the config before pairing");
    }

    let socket = socket_path(&config.data_dir);
    let listener = match prepare_control_socket(&config.data_dir) {
        Ok(listener) => listener,
        Err(error) => {
            helper.shutdown().await;
            return Err(error);
        }
    };

    let (control_shutdown_tx, control_shutdown_rx) = watch::channel(false);
    let helper = Arc::new(helper);
    let state = Arc::new(RunState {
        helper: Arc::clone(&helper),
        advertise,
        config: config_path,
        restart: tokio::sync::Notify::new(),
    });
    let restart = Arc::clone(&state);
    let mut control_task = tokio::spawn(serve_control(listener, state, control_shutdown_rx));

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "could not listen for SIGTERM".to_string())?;
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|_| "could not listen for SIGINT".to_string())?;
    let again = tokio::select! {
        _ = sigterm.recv() => false,
        _ = sigint.recv() => false,
        () = restart.restart.notified() => true,
    };
    drop(restart);

    let _ = control_shutdown_tx.send(true);
    if tokio::time::timeout(Duration::from_secs(2), &mut control_task)
        .await
        .is_err()
    {
        control_task.abort();
        let _ = control_task.await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(4), helper.shutdown()).await;
    let _ = fs::remove_file(&socket);
    drop(lock);
    if again {
        return Err(start_again());
    }
    Ok(0)
}

/// Replaces this process with a fresh one, so whoever started it still watches the same process.
/// Returns only when that failed.
fn start_again() -> String {
    use std::os::unix::process::CommandExt;
    let error = match std::env::current_exe() {
        Ok(program) => std::process::Command::new(program)
            .args(std::env::args_os().skip(1))
            .exec(),
        Err(error) => error,
    };
    format!("could not start again: {error}")
}

async fn connect_control(data_dir: &Path) -> Result<UnixStream, String> {
    let socket = socket_path(data_dir);
    match tokio::time::timeout(CONTROL_IO_LIMIT, UnixStream::connect(&socket)).await {
        Ok(Ok(stream)) => Ok(stream),
        _ => Err("no helper is running for this data folder".to_string()),
    }
}

async fn write_control_request(stream: &mut UnixStream, request: &Value) -> Result<(), String> {
    let mut bytes = request.to_string().into_bytes();
    bytes.push(b'\n');
    match tokio::time::timeout(CONTROL_IO_LIMIT, stream.write_all(&bytes)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err("could not talk to the helper".to_string()),
    }
}

async fn read_control_response(reader: &mut BufReader<UnixStream>) -> Result<Value, String> {
    let mut line = String::new();
    match tokio::time::timeout(CONTROL_IO_LIMIT, reader.read_line(&mut line)).await {
        Ok(Ok(0)) => Err("helper closed the control connection".to_string()),
        Ok(Ok(_)) => serde_json::from_str(line.trim())
            .map_err(|_| "helper sent an invalid response".to_string()),
        _ => Err("helper did not answer in time".to_string()),
    }
}

fn response_error(response: &Value) -> String {
    response
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("helper request failed")
        .to_string()
}

async fn pair_command(
    config_path: &Path,
    permissions: Permissions,
    text_only: bool,
) -> Result<u8, String> {
    let config = load_config(config_path)?;
    let mut stream = connect_control(&config.data_dir).await?;
    let request = json!({"cmd": "pair", "permissions": permissions});
    write_control_request(&mut stream, &request).await?;
    let mut reader = BufReader::new(stream);
    let first = read_control_response(&mut reader).await?;
    if first.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(response_error(&first));
    }
    let uri = first
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| "helper sent no pairing code".to_string())?;
    let offer =
        PairingOffer::parse(uri).map_err(|_| "helper sent an invalid pairing code".to_string())?;

    if !text_only {
        println!("Scan this code with Glance:");
        print_qr(uri)?;
        println!();
    }
    if let Some(address) = offer.addresses.first() {
        println!("Address: {}", sanitize_terminal(address));
    }
    println!("Code: {}", offer.code.display());
    let remaining_ms = first
        .get("remainingMs")
        .and_then(Value::as_u64)
        .unwrap_or(120_000);
    let remaining_secs = remaining_ms.div_ceil(1000);
    println!("Expires in {remaining_secs}s");

    let mut line = String::new();
    let read = reader.read_line(&mut line);
    tokio::pin!(read);
    let result = tokio::select! {
        result = &mut read => result,
        _ = tokio::signal::ctrl_c() => {
            println!("Pairing cancelled.");
            return Ok(0);
        }
    };
    match result {
        Ok(0) => return Err("helper closed the control connection".to_string()),
        Ok(_) => {}
        Err(_) => return Err("could not read pairing result".to_string()),
    }
    let outcome: Value = serde_json::from_str(line.trim())
        .map_err(|_| "helper sent an invalid pairing result".to_string())?;
    if outcome.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(response_error(&outcome));
    }
    match outcome.get("status").and_then(Value::as_str).unwrap_or("") {
        "paired" => {
            let name = outcome
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let permissions: Permissions = outcome
                .get("permissions")
                .cloned()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            println!("Paired phone: {}", sanitize_terminal(&name));
            println!("Permissions: {}", format_permissions(&permissions));
        }
        "expired" => println!("Pairing code expired."),
        "replaced" => println!("Pairing code was replaced."),
        "cancelled" => println!("Pairing code cancelled."),
        _ => println!("Pairing code is still open."),
    }
    Ok(0)
}

async fn devices_command(config_path: &Path) -> Result<u8, String> {
    let config = load_config(config_path)?;
    let mut stream = connect_control(&config.data_dir).await?;
    write_control_request(&mut stream, &json!({"cmd": "devices"})).await?;
    let mut reader = BufReader::new(stream);
    let response = read_control_response(&mut reader).await?;
    if response.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(response_error(&response));
    }
    let devices = response
        .get("devices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if devices.is_empty() {
        println!("No paired phones.");
        return Ok(0);
    }
    for device in devices {
        let id = device.get("id").and_then(Value::as_str).unwrap_or("");
        let name = device.get("name").and_then(Value::as_str).unwrap_or("");
        let permissions: Permissions = device
            .get("permissions")
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        let last_seen = device.get("lastSeen").and_then(Value::as_u64).unwrap_or(0);
        println!(
            "{}  {}  {}  last seen {}",
            sanitize_terminal(id),
            sanitize_terminal(name),
            format_permissions(&permissions),
            last_seen
        );
    }
    Ok(0)
}

async fn revoke_command(config_path: &Path, id: &Ident) -> Result<u8, String> {
    let config = load_config(config_path)?;
    let mut stream = connect_control(&config.data_dir).await?;
    write_control_request(&mut stream, &json!({"cmd": "revoke", "id": id.as_str()})).await?;
    let mut reader = BufReader::new(stream);
    let response = read_control_response(&mut reader).await?;
    if response.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(response_error(&response));
    }
    println!("Revoked {id}.");
    Ok(0)
}

async fn status_command(config_path: &Path) -> Result<u8, String> {
    let config = load_config(config_path)?;
    let mut stream = connect_control(&config.data_dir).await?;
    write_control_request(&mut stream, &json!({"cmd": "status"})).await?;
    let mut reader = BufReader::new(stream);
    let response = read_control_response(&mut reader).await?;
    if response.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(response_error(&response));
    }
    let version = response
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("");
    let uptime_ms = response
        .get("uptimeMs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let connected = response
        .get("connectedPhones")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    println!("Version: {}", sanitize_terminal(version));
    println!("Uptime: {}", format_duration_ms(uptime_ms));
    println!("Connected phones: {connected}");
    if let Some(modules) = response.get("modules").and_then(Value::as_array) {
        for module in modules {
            let id = module.get("id").and_then(Value::as_str).unwrap_or("");
            println!("Module {}:", sanitize_terminal(id));
            if let Some(topics) = module.get("topics").and_then(Value::as_array) {
                for topic in topics {
                    let name = topic.get("topic").and_then(Value::as_str).unwrap_or("");
                    let age = topic.get("ageMs").and_then(Value::as_u64);
                    let age_text = match age {
                        Some(ms) => format!("{} old", format_duration_ms(ms)),
                        None => "never".to_string(),
                    };
                    println!("  {}: {}", sanitize_terminal(name), age_text);
                }
            }
        }
    }
    Ok(0)
}

fn print_qr(uri: &str) -> Result<(), String> {
    print!("{}", qr_text(uri)?);
    Ok(())
}

/// The QR code as half-block characters, two rows of modules to a line. The colours are exact
/// RGB: terminal themes change the 16 named colours, and a grey or inverted code does not scan.
/// A cell of one colour is a space, because some terminals also recolour text that matches its
/// background. The lowest error correction keeps the modules few and large.
fn qr_text(uri: &str) -> Result<String, String> {
    const RESET: &str = "\x1b[0m";
    let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::L)
        .map_err(|_| "could not encode pairing QR code".to_string())?;
    let width = code.width();
    let colors = code.to_colors();
    let quiet = 4usize;
    let size = width + quiet * 2;
    let dark = |x: usize, y: usize| -> bool {
        let inside = quiet..quiet + width;
        inside.contains(&x)
            && inside.contains(&y)
            && colors[(y - quiet) * width + (x - quiet)] == Color::Dark
    };
    let mut text = String::new();
    for y in (0..size).step_by(2) {
        for x in 0..size {
            text.push_str(match (dark(x, y), dark(x, y + 1)) {
                (true, true) => "\x1b[48;2;0;0;0m ",
                (false, false) => "\x1b[48;2;255;255;255m ",
                (true, false) => "\x1b[38;2;0;0;0;48;2;255;255;255m\u{2580}",
                (false, true) => "\x1b[38;2;0;0;0;48;2;255;255;255m\u{2584}",
            });
        }
        text.push_str(RESET);
        text.push('\n');
    }
    Ok(text)
}

fn format_permissions(permissions: &Permissions) -> String {
    let mut parts = Vec::new();
    if permissions.view {
        parts.push("view");
    }
    if permissions.media {
        parts.push("media");
    }
    if permissions.actions {
        parts.push("actions");
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(",")
    }
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

fn prepare_control_socket(data_dir: &Path) -> Result<tokio::net::UnixListener, String> {
    let socket = socket_path(data_dir);
    if socket.exists() {
        fs::remove_file(&socket)
            .map_err(|_| format!("could not remove stale socket {}", socket.display()))?;
    }
    let listener = tokio::net::UnixListener::bind(&socket)
        .map_err(|_| "could not bind the control socket".to_string())?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
        .map_err(|_| "could not secure the control socket".to_string())?;
    Ok(listener)
}

fn discover_advertise(port: u16) -> Vec<String> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let entries: Vec<(String, IpAddr)> = interfaces
        .into_iter()
        .map(|interface| (interface.name, interface.addr.ip()))
        .collect();
    select_advertise(&entries, port)
}

fn select_advertise(interfaces: &[(String, IpAddr)], port: u16) -> Vec<String> {
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for (name, ip) in interfaces {
        if skip_interface(name, *ip) {
            continue;
        }
        match ip {
            IpAddr::V4(address) => v4.push(format!("{address}:{port}")),
            IpAddr::V6(address) => v6.push(format!("[{address}]:{port}")),
        }
    }
    v4.sort();
    v4.dedup();
    v6.sort();
    v6.dedup();
    let mut result = v4;
    result.extend(v6);
    result.truncate(8);
    result
}

fn skip_interface(name: &str, ip: IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    match ip {
        IpAddr::V4(address) => {
            if address.is_link_local() {
                return true;
            }
        }
        IpAddr::V6(address) => {
            if address.is_unicast_link_local() {
                return true;
            }
        }
    }
    let lower = name.to_ascii_lowercase();
    if lower == "lo" {
        return true;
    }
    const CONTAINER_PREFIXES: &[&str] = &[
        "docker", "br-", "veth", "virbr", "podman", "cni", "flannel", "cali", "weave", "kube",
        "lxdbr",
    ];
    CONTAINER_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn qr_text_uses_exact_colours_and_draws_every_module() {
        let uri = "glance://pair?example=0123456789";
        let text = qr_text(uri).unwrap();
        let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::L).unwrap();
        let mut rows: Vec<Vec<bool>> = Vec::new();
        for line in text.lines() {
            let (mut upper, mut lower) = (Vec::new(), Vec::new());
            for cell in line.trim_end_matches("\x1b[0m").split("\x1b[").skip(1) {
                let (colour, glyph) = cell.split_once('m').unwrap();
                assert!(colour.contains("8;2;"), "named colour: {colour}");
                let (top, bottom) = match (colour, glyph) {
                    ("48;2;0;0;0", " ") => (true, true),
                    ("48;2;255;255;255", " ") => (false, false),
                    ("38;2;0;0;0;48;2;255;255;255", "\u{2580}") => (true, false),
                    ("38;2;0;0;0;48;2;255;255;255", "\u{2584}") => (false, true),
                    other => panic!("unexpected cell {other:?}"),
                };
                upper.push(top);
                lower.push(bottom);
            }
            rows.push(upper);
            rows.push(lower);
        }
        let width = code.width();
        assert!(rows.iter().all(|row| row.len() == width + 8));
        for (index, colour) in code.to_colors().into_iter().enumerate() {
            let (x, y) = (index % width, index / width);
            assert_eq!(rows[y + 4][x + 4], colour == Color::Dark, "module {x},{y}");
        }
        assert!(!rows[3].contains(&true) && !rows[width + 4].contains(&true));
    }

    #[test]
    fn advertise_filters_and_orders_addresses() {
        let interfaces = vec![
            ("lo".to_string(), "127.0.0.1".parse().unwrap()),
            ("docker0".to_string(), "192.0.2.1".parse().unwrap()),
            ("eth0".to_string(), "2001:db8::10".parse().unwrap()),
            ("eth0".to_string(), "192.0.2.10".parse().unwrap()),
            ("eth1".to_string(), "169.254.1.2".parse().unwrap()),
            ("wlan0".to_string(), "192.0.2.20".parse().unwrap()),
            ("eth2".to_string(), "fe80::1".parse().unwrap()),
        ];
        let result = select_advertise(&interfaces, 47800);
        assert_eq!(
            result,
            vec![
                "192.0.2.10:47800".to_string(),
                "192.0.2.20:47800".to_string(),
                "[2001:db8::10]:47800".to_string(),
            ]
        );
    }

    #[test]
    fn advertise_caps_at_eight() {
        let interfaces: Vec<(String, IpAddr)> = (0..12)
            .map(|i| {
                (
                    "eth0".to_string(),
                    format!("192.0.2.{}", i + 1).parse().unwrap(),
                )
            })
            .collect();
        let result = select_advertise(&interfaces, 47800);
        assert_eq!(result.len(), 8);
    }

    #[test]
    fn permissions_format_lists_enabled() {
        assert_eq!(
            format_permissions(&Permissions {
                view: true,
                media: true,
                actions: false
            }),
            "view,media"
        );
        assert_eq!(format_permissions(&Permissions::default()), "none");
    }

    fn module_fixture(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "glance-linux-modules-{}-{suffix}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn build_modules_registers_all_configured_modules() {
        let root = module_fixture("all");
        let token = root.join("github-token");
        let sonarr_key = root.join("sonarr-key");
        let radarr_key = root.join("radarr-key");
        let qbit_password = root.join("qbit-password");
        fs::write(&token, "ghp_test_token\n").unwrap();
        fs::write(&sonarr_key, "sonarr-secret\n").unwrap();
        fs::write(&radarr_key, "radarr-secret\n").unwrap();
        fs::write(&qbit_password, "qbit-secret\n").unwrap();
        let text = format!(
            r#"name = "Test helper"
[modules.system]
proc = "{root}"
[modules.docker]
url = "http://127.0.0.1:2375"
[modules.custom]
path = "{root}/custom.json"
[modules.downloads]
url = "http://127.0.0.1:8080"
username = "admin"
password_file = "{qbit}"
[modules.media_library]
sonarr_url = "http://127.0.0.1:8989"
sonarr_api_key_file = "{sonarr}"
radarr_url = "http://127.0.0.1:7878"
radarr_api_key_file = "{radarr}"
[modules.claude_usage]
tap_file = "{root}/claude-usage.json"
[modules.codex_usage]
sessions_dir = "{root}/codex"
[modules.github]
token_file = "{token}"
repos = ["owner/name"]
"#,
            root = root.display(),
            qbit = qbit_password.display(),
            sonarr = sonarr_key.display(),
            radarr = radarr_key.display(),
            token = token.display(),
        );
        let config = crate::config::parse_config(&text).unwrap();
        let modules = build_modules(&config).unwrap();
        let ids: Vec<String> = modules
            .iter()
            .map(|module| module.info().id.as_str().to_owned())
            .collect();
        assert_eq!(
            ids,
            vec![
                "system",
                "docker",
                "custom",
                "downloads",
                "media_library",
                "claude_usage",
                "codex_usage",
                "opencode_usage",
                "ai_activity",
                "github",
            ]
        );
        let media = modules
            .iter()
            .find(|module| module.info().id.as_str() == "media_library")
            .unwrap()
            .info();
        assert_eq!(
            media
                .topics
                .iter()
                .map(|topic| topic.as_str())
                .collect::<Vec<_>>(),
            vec!["activity", "upcoming"]
        );
        let github = modules
            .iter()
            .find(|module| module.info().id.as_str() == "github")
            .unwrap()
            .info();
        assert_eq!(
            github
                .topics
                .iter()
                .map(|topic| topic.as_str())
                .collect::<Vec<_>>(),
            vec!["ship", "work"]
        );
        let claude = modules
            .iter()
            .find(|module| module.info().id.as_str() == "claude_usage")
            .unwrap()
            .info();
        assert_eq!(
            claude
                .topics
                .iter()
                .map(|topic| topic.as_str())
                .collect::<Vec<_>>(),
            vec!["ai.claude"]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_github_secret_disables_only_github() {
        let root = module_fixture("missing-github");
        let text = format!(
            r#"name = "Test helper"
[modules.downloads]
url = "http://127.0.0.1:8080"
password_file = "{root}/missing"
[modules.github]
token_file = "{root}/missing-token"
"#,
            root = root.display()
        );
        let config = crate::config::parse_config(&text).unwrap();
        let modules = build_modules(&config).unwrap();
        let ids: Vec<String> = modules
            .iter()
            .map(|module| module.info().id.as_str().to_owned())
            .collect();
        assert_eq!(ids, vec!["downloads"]);

        let empty_token = root.join("empty-token");
        fs::write(&empty_token, "  \n").unwrap();
        let text = format!(
            "name = \"Test helper\"\n[modules.github]\ntoken_file = \"{}\"\n",
            empty_token.display()
        );
        let config = crate::config::parse_config(&text).unwrap();
        assert!(build_modules(&config).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_github_repos_is_skipped_without_stopping_other_modules() {
        let root = module_fixture("bad-repos");
        let token = root.join("token");
        fs::write(&token, "ghp_test_token").unwrap();
        let text = format!(
            "name = \"Test helper\"\n[modules.claude_usage]\n[modules.github]\ntoken_file = \"{}\"\nrepos = [\"no-slash\"]\n",
            token.display()
        );
        let config = crate::config::parse_config(&text).unwrap();
        let modules = build_modules(&config).unwrap();
        let ids: Vec<String> = modules
            .iter()
            .map(|module| module.info().id.as_str().to_owned())
            .collect();
        assert_eq!(ids, vec!["claude_usage", "opencode_usage", "ai_activity"]);
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod integration_tests {
    use super::*;
    use std::io::{BufRead, BufReader as StdBufReader, Read};
    use std::net::TcpListener;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    use std::time::{Duration as StdDuration, Instant as StdInstant};

    use glance_client::{ClientError, connect, pair_typed};
    use glance_protocol::{RefusedReason, ServerMessage};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    fn temp_dir(prefix: &str) -> PathBuf {
        let mut random = [0u8; 8];
        getrandom_compat(&mut random);
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        // Short, since a socket path has little room and a Mac's own temp folder is long.
        let path = Path::new("/tmp").join(format!(
            "glance-linux-{prefix}-{}-{suffix}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn getrandom_compat(dest: &mut [u8]) {
        // Use /dev/urandom through std without another crate feature in the binary.
        let mut file = fs::File::open("/dev/urandom").unwrap();
        file.read_exact(dest).unwrap();
    }

    fn write_file(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    fn make_proc_fixture(root: &Path) {
        let proc_dir = root.join("proc");
        let sys_dir = root.join("sys");
        write_file(&proc_dir.join("sys/kernel/hostname"), "helper.example\n");
        write_file(&proc_dir.join("uptime"), "123.45 67.89\n");
        write_file(&proc_dir.join("loadavg"), "0.25 0.50 0.75 1/100 1\n");
        write_file(&proc_dir.join("stat"), "cpu  10 0 5 80 5 0 0 0 0 0\n");
        write_file(
            &proc_dir.join("meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 400 kB\n",
        );
        write_file(
            &proc_dir.join("1/net/route"),
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
             eth0\t00000000\t00000000\t0003\t0\t0\t0\t00000000\t0\t0\t0\n",
        );
        write_file(
            &proc_dir.join("net/dev"),
            "h\nh\neth0: 1000 0 0 0 0 0 0 0 500 0 0 0 0 0 0 0\n",
        );
        write_file(&sys_dir.join("class/hwmon/hwmon0/name"), "coretemp\n");
        write_file(&sys_dir.join("class/hwmon/hwmon0/temp1_input"), "45000\n");
    }

    fn binary_path() -> PathBuf {
        static PATH: OnceLock<PathBuf> = OnceLock::new();
        PATH.get_or_init(|| {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
            let output = Command::new(cargo)
                .args(["build", "-p", "glance-helper", "--message-format=json"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .stderr(Stdio::null())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "could not build glance-helper binary"
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                if let Ok(value) = serde_json::from_str::<Value>(line)
                    && value.get("reason").and_then(Value::as_str) == Some("compiler-artifact")
                    && value
                        .get("target")
                        .and_then(|target| target.get("name"))
                        .and_then(Value::as_str)
                        == Some("glance-helper")
                    && let Some(executable) = value.get("executable").and_then(Value::as_str)
                {
                    return PathBuf::from(executable);
                }
            }
            panic!("could not find built glance-helper binary");
        })
        .clone()
    }

    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    async fn send_control(socket: &Path, request: &Value) -> (BufReader<UnixStream>, Value) {
        let mut stream = UnixStream::connect(socket).await.unwrap();
        let mut bytes = request.to_string().into_bytes();
        bytes.push(b'\n');
        stream.write_all(&bytes).await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let value: Value = serde_json::from_str(line.trim()).unwrap();
        (reader, value)
    }

    #[tokio::test]
    async fn control_socket_commands_and_limits() {
        let root = temp_dir("control");
        let data_dir = root.join("data");
        let config = HelperConfig::new(
            data_dir.clone(),
            "Test helper",
            vec!["127.0.0.1:0".parse().unwrap()],
        );
        let helper = Helper::start(config, Vec::new()).await.unwrap();
        let addr = helper.local_addrs()[0].to_string();
        let stale_dir = root.join("stale");
        fs::create_dir_all(&stale_dir).unwrap();
        let stale_socket = socket_path(&stale_dir);
        let _stale = std::os::unix::net::UnixListener::bind(&stale_socket).unwrap();
        assert!(stale_socket.exists());
        let _stale_listener = prepare_control_socket(&stale_dir).unwrap();

        let listener = prepare_control_socket(&data_dir).unwrap();
        let socket = socket_path(&data_dir);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let state = Arc::new(RunState {
            helper: Arc::new(helper),
            advertise: vec![addr.clone()],
            config: root.join("config.toml"),
            restart: tokio::sync::Notify::new(),
        });
        let task = tokio::spawn(serve_control(listener, Arc::clone(&state), shutdown_rx));

        let (_r, devices) = send_control(&socket, &json!({"cmd": "devices"})).await;
        assert_eq!(devices["ok"], json!(true));
        assert_eq!(devices["devices"], json!([]));

        let (_r, status) = send_control(&socket, &json!({"cmd": "status"})).await;
        assert_eq!(status["ok"], json!(true));
        assert_eq!(status["version"], json!(env!("CARGO_PKG_VERSION")));
        assert_eq!(status["connectedPhones"], json!(0));

        // Pair request: first line offer, then outcome after a phone pairs.
        let mut pair_stream = UnixStream::connect(&socket).await.unwrap();
        pair_stream
            .write_all(
                format!(
                    "{}\n",
                    json!({"cmd": "pair", "permissions": {"view": true}})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut pair_reader = BufReader::new(pair_stream);
        let mut line = String::new();
        pair_reader.read_line(&mut line).await.unwrap();
        let first: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(first["ok"], json!(true));
        let uri = first["uri"].as_str().unwrap();
        let offer = glance_protocol::PairingOffer::parse(uri).unwrap();
        let paired = pair_typed(&addr, &offer.code.display(), "Test phone")
            .await
            .unwrap();
        assert!(paired.permissions.view);
        let mut line = String::new();
        tokio::time::timeout(StdDuration::from_secs(2), pair_reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let outcome: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(outcome["status"], json!("paired"));
        assert_eq!(outcome["name"], json!("Test phone"));

        let (_r, devices) = send_control(&socket, &json!({"cmd": "devices"})).await;
        let list = devices["devices"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], json!("Test phone"));
        assert_eq!(list[0]["connected"], json!(false));
        let id = list[0]["id"].as_str().unwrap().to_string();
        assert!(list[0].get("credentialHash").is_none());

        let (_r, revoked) = send_control(&socket, &json!({"cmd": "revoke", "id": id})).await;
        assert_eq!(revoked["ok"], json!(true));
        let (_r, missing) = send_control(&socket, &json!({"cmd": "revoke", "id": id})).await;
        assert_eq!(missing["ok"], json!(false));

        let (_r, log) = send_control(&socket, &json!({"cmd": "log"})).await;
        assert!(log["lines"].is_array());

        // Broken settings keep the helper running; good ones let it start again.
        let (_r, refused) = send_control(&socket, &json!({"cmd": "restart"})).await;
        assert_eq!(refused["ok"], json!(false));
        fs::write(root.join("config.toml"), "name = \"Test helper\"\n").unwrap();
        let (_r, accepted) = send_control(&socket, &json!({"cmd": "restart"})).await;
        assert_eq!(accepted["ok"], json!(true));
        tokio::time::timeout(StdDuration::from_secs(2), state.restart.notified())
            .await
            .unwrap();

        // Oversized request is refused.
        let mut oversized = UnixStream::connect(&socket).await.unwrap();
        let big = "x".repeat(5000);
        let _ = oversized.write_all(big.as_bytes()).await;
        let _ = oversized.write_all(b"\n").await;
        let mut oversized_reader = BufReader::new(oversized);
        let mut response = String::new();
        tokio::time::timeout(
            StdDuration::from_secs(2),
            oversized_reader.read_line(&mut response),
        )
        .await
        .unwrap()
        .unwrap();
        let value: Value = serde_json::from_str(response.trim()).unwrap();
        assert_eq!(value["ok"], json!(false));

        // Second helper on same folder is refused by the lock.
        let first_lock = acquire_lock(&data_dir).unwrap();
        let second = acquire_lock(&data_dir);
        assert_eq!(
            second.unwrap_err(),
            "another glance-helper is already using this data folder"
        );
        drop(first_lock);

        let _ = shutdown_tx.send(true);
        let _ = tokio::time::timeout(StdDuration::from_secs(2), task).await;
        // Pairing state holds helper Arc; drop state so helper can shut down cleanly.
        let helper = match Arc::try_unwrap(state) {
            Ok(state) => state.helper,
            Err(shared) => {
                // The spawned control task may still hold a clone briefly; aborting it should release.
                panic!("state still shared: {}", Arc::strong_count(&shared));
            }
        };
        let helper = match Arc::try_unwrap(helper) {
            Ok(handle) => handle,
            Err(_) => panic!("helper still shared"),
        };
        helper.shutdown().await;
        let _ = fs::remove_dir_all(&root);
    }

    fn wait_for_status(config: &Path) -> bool {
        let output = Command::new(binary_path())
            .arg("status")
            .arg("--config")
            .arg(config)
            .output();
        matches!(output, Ok(output) if output.status.success())
    }

    #[tokio::test]
    async fn real_process_run_pair_revoke_and_sigterm() {
        let root = temp_dir("process");
        make_proc_fixture(&root);
        let port = free_port();
        let data_dir = root.join("data");
        let config_path = root.join("config.toml");
        let disk_path = root.join("disk");
        fs::create_dir_all(&disk_path).unwrap();
        let config_text = format!(
            "name = \"Test helper\"\nlisten = [\"127.0.0.1:{port}\"]\nadvertise = [\"127.0.0.1:{port}\"]\ndata_dir = \"{}\"\n\n[modules.system]\nproc = \"{}\"\nsys = \"{}\"\ninterface = \"eth0\"\ndisks = [{{ label = \"test\", path = \"{}\" }}]\n",
            data_dir.display(),
            root.join("proc").display(),
            root.join("sys").display(),
            disk_path.display(),
        );
        fs::write(&config_path, config_text).unwrap();
        let bin = binary_path();

        let mut run_child = Command::new(&bin)
            .arg("run")
            .arg("--config")
            .arg(&config_path)
            .env("GLANCE_LOG", "off")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let start = StdInstant::now();
        while !wait_for_status(&config_path) {
            assert!(
                start.elapsed() < StdDuration::from_secs(5),
                "helper did not start"
            );
            tokio::time::sleep(StdDuration::from_millis(30)).await;
        }

        // A second helper on the same folder is refused.
        let second = Command::new(&bin)
            .arg("run")
            .arg("--config")
            .arg(&config_path)
            .env("GLANCE_LOG", "off")
            .output()
            .unwrap();
        assert_eq!(second.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&second.stderr).contains("already using this data folder"));

        // pair --text-only prints the typed route then waits.
        let mut pair_child = Command::new(&bin)
            .arg("pair")
            .arg("--text-only")
            .arg("--config")
            .arg(&config_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = pair_child.stdout.take().unwrap();
        let mut pair_stdout = StdBufReader::new(stdout);
        let mut address = None;
        let mut code = None;
        loop {
            let mut line = String::new();
            let read = pair_stdout.read_line(&mut line).unwrap();
            assert!(read > 0, "pair command ended early");
            if let Some(value) = line.strip_prefix("Address: ") {
                address = Some(value.trim().to_string());
            }
            if let Some(value) = line.strip_prefix("Code: ") {
                code = Some(value.trim().to_string());
            }
            if address.is_some() && code.is_some() {
                break;
            }
        }
        let paired = pair_typed(
            address.as_deref().unwrap(),
            code.as_deref().unwrap(),
            "Test phone",
        )
        .await
        .unwrap();
        let pair_status = pair_child.wait().unwrap();
        assert!(pair_status.success());

        let mut connection = connect(&paired).await.unwrap();
        let system_topic = glance_protocol::Topic::parse("system").unwrap();
        connection.subscribe(&[system_topic]).await.unwrap();
        let update = tokio::time::timeout(StdDuration::from_secs(3), async {
            loop {
                match connection.next().await.unwrap() {
                    Some(ServerMessage::Update {
                        topic,
                        value,
                        ttl_ms,
                        ..
                    }) if topic.as_str() == "system" => break (value, ttl_ms),
                    Some(_) => continue,
                    None => panic!("connection closed before system update"),
                }
            }
        })
        .await
        .expect("system update timed out");
        let (value, ttl_ms) = update;
        // A Mac reads its own figures, not the prepared files.
        if cfg!(not(target_os = "macos")) {
            assert_eq!(value["host"], json!("helper.example"));
            assert_eq!(value["uptimeSec"], json!(123.45));
            assert_eq!(value["memory"]["totalBytes"], json!(1000 * 1024));
            assert_eq!(value["temperatureC"], json!(45.0));
            assert_eq!(value["network"]["interface"], json!("eth0"));
        }
        assert_eq!(ttl_ms, 10_000);

        // devices and revoke through the CLI.
        let devices_output = Command::new(&bin)
            .arg("devices")
            .arg("--config")
            .arg(&config_path)
            .output()
            .unwrap();
        assert!(devices_output.status.success());
        let devices_text = String::from_utf8_lossy(&devices_output.stdout).to_string();
        assert!(devices_text.contains("Test phone"));
        let device_id = devices_text.split_whitespace().next().unwrap().to_string();

        let status_output = Command::new(&bin)
            .arg("status")
            .arg("--config")
            .arg(&config_path)
            .output()
            .unwrap();
        assert!(status_output.status.success());
        let status_text = String::from_utf8_lossy(&status_output.stdout).to_string();
        assert!(status_text.contains(&format!("Version: {}", env!("CARGO_PKG_VERSION"))));
        assert!(status_text.contains("Module system:"));
        assert!(status_text.contains("system:"));

        let revoke_output = Command::new(&bin)
            .arg("revoke")
            .arg(&device_id)
            .arg("--config")
            .arg(&config_path)
            .output()
            .unwrap();
        assert!(revoke_output.status.success());
        let closed = tokio::time::timeout(StdDuration::from_secs(2), connection.next())
            .await
            .unwrap()
            .unwrap();
        assert!(closed.is_none());
        let refused = connect(&paired).await.err().unwrap();
        assert_eq!(refused, ClientError::Refused(RefusedReason::BadCredential));

        // A restart picks up the new settings in the same process.
        let text = fs::read_to_string(&config_path).unwrap();
        fs::write(&config_path, text.replace("Test helper", "Renamed helper")).unwrap();
        let socket = socket_path(&data_dir);
        let (_r, answer) = send_control(&socket, &json!({"cmd": "restart"})).await;
        assert_eq!(answer["ok"], json!(true));
        let start = StdInstant::now();
        loop {
            assert!(
                start.elapsed() < StdDuration::from_secs(10),
                "helper did not come back"
            );
            tokio::time::sleep(StdDuration::from_millis(100)).await;
            if wait_for_status(&config_path) {
                let (_r, status) = send_control(&socket, &json!({"cmd": "status"})).await;
                if status["name"] == json!("Renamed helper") {
                    break;
                }
            }
        }
        assert!(run_child.try_wait().unwrap().is_none());

        // SIGTERM stops the helper cleanly within 5 s.
        let pid = run_child.id();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).unwrap(),
            rustix::process::Signal::TERM,
        );
        let stop = StdInstant::now();
        let status = loop {
            if let Some(status) = run_child.try_wait().unwrap() {
                break status;
            }
            assert!(
                stop.elapsed() < StdDuration::from_secs(5),
                "helper did not stop in time"
            );
            tokio::time::sleep(StdDuration::from_millis(30)).await;
        };
        assert!(status.success());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_arguments_exit_codes() {
        let bin = binary_path();
        let unknown = Command::new(&bin).arg("wat").output().unwrap();
        assert_eq!(unknown.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&unknown.stdout).contains("Usage:"));
        let help = Command::new(&bin).arg("--help").output().unwrap();
        assert_eq!(help.status.code(), Some(0));
        let version = Command::new(&bin).arg("--version").output().unwrap();
        assert_eq!(version.status.code(), Some(0));
        assert!(String::from_utf8_lossy(&version.stdout).contains(env!("CARGO_PKG_VERSION")));
        let missing = Command::new(&bin).arg("revoke").output().unwrap();
        assert_eq!(missing.status.code(), Some(1));
        let stdout = missing.stdout.clone();
        assert!(stdout.is_empty());
    }
}
