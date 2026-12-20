use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const APP_NAME: &str = "Rune";
const DEFAULT_UI_PORT: u16 = 8765;

#[derive(Clone, Debug)]
struct AppConfig {
    version: u32,
    ui_port: u16,
    github_repo: String,
    auto_update: bool,
    test_domain: Option<String>,
    chatgpt_executable: Option<PathBuf>,
    proxies: Vec<ProxyProfile>,
    profiles: Vec<AccountProfile>,
}

#[derive(Clone, Debug)]
struct ProxyProfile {
    id: String,
    name: String,
    kind: ProxyKind,
    endpoint: String,
    ssh_target: Option<String>,
    ssh_local_port: Option<u16>,
    cloudflare_destination: Option<String>,
    proxy_username: Option<String>,
    proxy_password: Option<String>,
    identity_file: Option<PathBuf>,
    no_proxy: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ProxyKind {
    Direct,
    Http,
    Socks5,
    SshSocks5,
    CloudflareTcp,
}

#[derive(Clone, Debug)]
struct AccountProfile {
    id: String,
    name: String,
    user_data_dir: PathBuf,
    codex_home: PathBuf,
    proxy_id: Option<String>,
    enabled: bool,
    created_at: String,
}

impl AppConfig {
    fn empty() -> Self {
        Self {
            version: 1,
            ui_port: DEFAULT_UI_PORT,
            github_repo: String::from("Sonder4/Rune"),
            auto_update: true,
            test_domain: None,
            chatgpt_executable: None,
            proxies: Vec::new(),
            profiles: Vec::new(),
        }
    }
}

impl ProxyKind {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Http => "http",
            Self::Socks5 => "socks5",
            Self::SshSocks5 => "ssh-socks5",
            Self::CloudflareTcp => "cloudflare-tcp",
        }
    }

    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "http" | "https" => Self::Http,
            "socks5" | "socks" => Self::Socks5,
            "ssh-socks5" | "ssh" => Self::SshSocks5,
            "cloudflare-tcp" | "cloudflare" => Self::CloudflareTcp,
            _ => Self::Direct,
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("help") | Some("--help") | Some("-h") => {
            print_usage();
            Ok(())
        }
        Some("init") => init_command(),
        Some("profile") => profile_command(&args[1..]),
        Some("proxy") => proxy_command(&args[1..]),
        Some("launch") => launch_command(&args[1..]),
        Some("test-proxy") => test_proxy_command(&args[1..]),
        Some("set-domain") => set_domain_command(&args[1..]),
        Some("check-update") => update_command(false),
        Some("update") => update_command(true),
        Some("discover") => discover_command(),
        Some("doctor") => doctor_command(),
        Some("ui") => ui_command(&args[1..]),
        Some(command) => Err(format!(
            "unknown command '{command}'. Use 'help' to see commands."
        )),
    }
}

fn print_usage() {
    println!(
        r#"{APP_NAME}

Commands:
  init
      Create the local configuration file.
  profile list
  profile add --id ID --name NAME [--proxy PROXY_ID] [--data-dir PATH] [--codex-home PATH]
  profile remove --id ID
  proxy list
  proxy add --id ID --name NAME --kind direct|http|socks5|ssh-socks5|cloudflare-tcp
             [--endpoint HOST:PORT] [--ssh-target USER@HOST]
             [--local-port PORT] [--identity-file PATH]
             [--cloudflare-destination HOST:PORT] [--username USER --password PASSWORD]
  proxy remove --id ID
  launch PROFILE_ID [--proxy PROXY_ID] [--executable PATH] [--dry-run]
  test-proxy PROXY_ID [--domain DOMAIN]
  set-domain --domain DOMAIN
  check-update
  update
  discover
  doctor
  ui [--port PORT]

The UI listens on 127.0.0.1 only. Each launched profile receives its own
user-data-dir and CODEX_HOME. Proxy settings are scoped to the child process.
No OAuth tokens are read, stored, or forwarded by this program.
"#
    );
}

fn init_command() -> Result<(), String> {
    let path = config_path()?;
    if !path.exists() {
        save_config(&path, &AppConfig::empty())?;
    }
    println!("Initialized {APP_NAME}");
    println!("Config: {}", path.display());
    Ok(())
}

fn profile_command(args: &[String]) -> Result<(), String> {
    let path = config_path()?;
    let mut config = load_config()?;
    match args.first().map(String::as_str) {
        Some("list") => {
            if config.profiles.is_empty() {
                println!("No account profiles configured.");
            }
            for profile in config.profiles {
                println!(
                    "{}  {}  proxy={}  enabled={}\n    user-data={}\n    codex-home={}",
                    profile.id,
                    profile.name,
                    profile.proxy_id.as_deref().unwrap_or("direct"),
                    profile.enabled,
                    profile.user_data_dir.display(),
                    profile.codex_home.display()
                );
            }
            Ok(())
        }
        Some("add") => {
            let id = required_option(args, "--id")?;
            validate_id(&id)?;
            let name = required_option(args, "--name")?;
            if config.profiles.iter().any(|profile| profile.id == id) {
                return Err(format!("profile '{id}' already exists"));
            }
            let root = profile_root(&id)?;
            let user_data_dir = optional_option(args, "--data-dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("user-data"));
            let codex_home = optional_option(args, "--codex-home")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("codex-home"));
            let proxy_id = optional_option(args, "--proxy");
            if let Some(proxy_id) = &proxy_id {
                ensure_proxy_exists(&config, proxy_id)?;
            }
            fs::create_dir_all(&user_data_dir)
                .map_err(|error| format!("create user data directory: {error}"))?;
            fs::create_dir_all(&codex_home)
                .map_err(|error| format!("create CODEX_HOME directory: {error}"))?;
            config.profiles.push(AccountProfile {
                id: id.clone(),
                name,
                user_data_dir,
                codex_home,
                proxy_id,
                enabled: true,
                created_at: now_string(),
            });
            save_config(&path, &config)?;
            println!("Added profile '{id}'.");
            Ok(())
        }
        Some("remove") => {
            let id = required_option(args, "--id")?;
            let old_len = config.profiles.len();
            config.profiles.retain(|profile| profile.id != id);
            if config.profiles.len() == old_len {
                return Err(format!("profile '{id}' does not exist"));
            }
            save_config(&path, &config)?;
            println!("Removed profile '{id}' from the manager. Profile data was kept on disk.");
            Ok(())
        }
        _ => Err(String::from(
            "use 'profile list', 'profile add', or 'profile remove'",
        )),
    }
}

fn proxy_command(args: &[String]) -> Result<(), String> {
    let path = config_path()?;
    let mut config = load_config()?;
    match args.first().map(String::as_str) {
        Some("list") => {
            if config.proxies.is_empty() {
                println!("No proxy profiles configured.");
            }
            for proxy in config.proxies {
                let extra = proxy
                    .ssh_target
                    .as_deref()
                    .map(|target| format!("  ssh={target}"))
                    .unwrap_or_default();
                println!(
                    "{}  {}  kind={}  endpoint={}{}",
                    proxy.id,
                    proxy.name,
                    proxy.kind.as_str(),
                    if proxy.endpoint.is_empty() {
                        "-"
                    } else {
                        &proxy.endpoint
                    },
                    extra
                );
            }
            Ok(())
        }
        Some("add") => {
            let id = required_option(args, "--id")?;
            validate_id(&id)?;
            let name = required_option(args, "--name")?;
            if config.proxies.iter().any(|proxy| proxy.id == id) {
                return Err(format!("proxy '{id}' already exists"));
            }
            let kind = ProxyKind::parse(&required_option(args, "--kind")?);
            let endpoint = optional_option(args, "--endpoint").unwrap_or_default();
            let ssh_target = optional_option(args, "--ssh-target");
            let ssh_local_port = optional_option(args, "--local-port")
                .map(|value| {
                    value
                        .parse::<u16>()
                        .map_err(|_| "--local-port must be a number")
                })
                .transpose()?;
            let cloudflare_destination = optional_option(args, "--cloudflare-destination");
            let proxy_username = optional_option(args, "--username");
            let proxy_password = optional_option(args, "--password");
            let identity_file = optional_option(args, "--identity-file").map(PathBuf::from);
            if kind == ProxyKind::SshSocks5 && ssh_target.is_none() {
                return Err(String::from("ssh-socks5 requires --ssh-target USER@HOST"));
            }
            if kind == ProxyKind::CloudflareTcp && endpoint.trim().is_empty() {
                return Err(String::from("cloudflare-tcp requires --endpoint HOSTNAME"));
            }
            if proxy_username.is_some() != proxy_password.is_some() {
                return Err(String::from(
                    "--username and --password must be provided together",
                ));
            }
            config.proxies.push(ProxyProfile {
                id: id.clone(),
                name,
                kind,
                endpoint,
                ssh_target,
                ssh_local_port,
                cloudflare_destination,
                proxy_username,
                proxy_password,
                identity_file,
                no_proxy: String::from("127.0.0.1,localhost"),
            });
            save_config(&path, &config)?;
            println!("Added proxy '{id}'.");
            Ok(())
        }
        Some("remove") => {
            let id = required_option(args, "--id")?;
            let old_len = config.proxies.len();
            config.proxies.retain(|proxy| proxy.id != id);
            if config.proxies.len() == old_len {
                return Err(format!("proxy '{id}' does not exist"));
            }
            save_config(&path, &config)?;
            println!("Removed proxy '{id}'. Profiles referring to it will fail until updated.");
            Ok(())
        }
        _ => Err(String::from(
            "use 'proxy list', 'proxy add', or 'proxy remove'",
        )),
    }
}

fn launch_command(args: &[String]) -> Result<(), String> {
    let profile_id = args
        .first()
        .ok_or_else(|| String::from("launch requires a profile ID"))?;
    let config = load_config()?;
    maybe_auto_update(&config);
    let executable = optional_option(args, "--executable").map(PathBuf::from);
    let proxy_override = optional_option(args, "--proxy");
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    launch_profile(
        &config,
        profile_id,
        proxy_override.as_deref(),
        executable,
        dry_run,
    )
}

fn test_proxy_command(args: &[String]) -> Result<(), String> {
    let proxy_id = args
        .first()
        .ok_or_else(|| String::from("test-proxy requires a proxy ID"))?;
    let config = load_config()?;
    let proxy = find_proxy(&config, proxy_id)?;
    let domain = optional_option(args, "--domain").or_else(|| config.test_domain.clone());
    println!("{}", test_proxy(proxy, domain.as_deref())?);
    Ok(())
}

fn set_domain_command(args: &[String]) -> Result<(), String> {
    let domain = required_option(args, "--domain")?;
    let domain = normalize_domain(&domain)?;
    let path = config_path()?;
    let mut config = load_config()?;
    config.test_domain = Some(domain.clone());
    save_config(&path, &config)?;
    println!("Connection test domain set to {domain}");
    Ok(())
}

#[derive(Clone, Debug)]
struct ReleaseInfo {
    tag: String,
    asset_url: String,
}

fn update_command(apply: bool) -> Result<(), String> {
    let config = load_config()?;
    let release = latest_release(&config.github_repo)?;
    if version_key(&release.tag) <= version_key(env!("CARGO_PKG_VERSION")) {
        println!("Rune is up to date at v{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    println!("Latest Rune release is {}", release.tag);
    if !apply {
        return Ok(());
    }
    if !cfg!(windows) {
        return Err(String::from("self-update is available in Windows builds"));
    }
    let source = download_update_asset(&release.asset_url)?;
    schedule_self_update(&source, &[])?;
    println!("Update downloaded. Rune will restart after this process exits.");
    std::process::exit(0);
}

fn maybe_auto_update(config: &AppConfig) {
    if !cfg!(windows) || !config.auto_update {
        return;
    }
    match latest_release(&config.github_repo) {
        Ok(release) if version_key(&release.tag) > version_key(env!("CARGO_PKG_VERSION")) => {
            eprintln!("Rune update {} is available, downloading...", release.tag);
            match download_update_asset(&release.asset_url).and_then(|source| {
                schedule_self_update(&source, &env::args().skip(1).collect::<Vec<_>>())
            }) {
                Ok(()) => std::process::exit(0),
                Err(error) => eprintln!("automatic update skipped: {error}"),
            }
        }
        Ok(_) => {}
        Err(error) => eprintln!("GitHub update check skipped: {error}"),
    }
}

fn spawn_update_check(state: &Arc<ServerState>) {
    let state = Arc::clone(state);
    thread::spawn(move || {
        let config = state.config.lock().ok().map(|config| config.clone());
        let status = match config {
            Some(config) => match latest_release(&config.github_repo) {
                Ok(release)
                    if version_key(&release.tag) > version_key(env!("CARGO_PKG_VERSION")) =>
                {
                    format!("Update available: {}. Run rune update.", release.tag)
                }
                Ok(_) => format!("Rune is up to date at v{}.", env!("CARGO_PKG_VERSION")),
                Err(error) => format!("Update check unavailable: {error}"),
            },
            None => String::from("Update check unavailable: config lock poisoned"),
        };
        if let Ok(mut update_status) = state.update_status.lock() {
            *update_status = status;
        }
    });
}

fn latest_release(repo: &str) -> Result<ReleaseInfo, String> {
    if !cfg!(windows) {
        return Err(String::from("GitHub release checks run in Windows builds"));
    }
    if !valid_repository_name(repo) {
        return Err(format!("invalid GitHub repository '{repo}'"));
    }
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let script = String::from(
        "$ErrorActionPreference='Stop'; $release=Invoke-RestMethod -Headers @{'User-Agent'='Rune'} -Uri '",
    ) + &api_url
        + "'; $asset=$release.assets | Where-Object { $_.name -eq 'rune-windows-x64.zip' } | Select-Object -First 1; if ($asset) { [Console]::WriteLine($release.tag_name + '|' + $asset.browser_download_url) } else { [Console]::WriteLine($release.tag_name + '|') }";
    let output = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .output()
        .map_err(|error| format!("start PowerShell update check: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "GitHub release query failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let line = format!("{}", String::from_utf8_lossy(&output.stdout).trim());
    let (tag, asset_url) = line
        .split_once('|')
        .ok_or_else(|| String::from("GitHub release response was incomplete"))?;
    if asset_url.is_empty() {
        return Err(String::from(
            "latest GitHub release has no rune-windows-x64.zip asset",
        ));
    }
    if !asset_url.starts_with("https://") {
        return Err(String::from("GitHub release asset URL must use HTTPS"));
    }
    Ok(ReleaseInfo {
        tag: String::from(tag),
        asset_url: String::from(asset_url),
    })
}

fn download_update_asset(asset_url: &str) -> Result<PathBuf, String> {
    if !asset_url.starts_with("https://") {
        return Err(String::from("update asset URL must use HTTPS"));
    }
    let script = String::from(
        "$ErrorActionPreference='Stop'; $zip=Join-Path $env:TEMP 'Rune-latest.zip'; $dir=Join-Path $env:TEMP ('Rune-update-' + [guid]::NewGuid()); Invoke-WebRequest -UseBasicParsing -Uri '",
    ) + asset_url
        + "' -OutFile $zip; Expand-Archive -LiteralPath $zip -DestinationPath $dir -Force; $source=Get-ChildItem -LiteralPath $dir -Filter 'rune.exe' -File -Recurse | Select-Object -First 1; if (-not $source) { throw 'rune.exe was not found in the release archive' }; [Console]::WriteLine($source.FullName)";
    let output = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .output()
        .map_err(|error| format!("start PowerShell update download: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "GitHub update download failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let path = format!("{}", String::from_utf8_lossy(&output.stdout).trim());
    if path.is_empty() {
        return Err(String::from(
            "GitHub update download returned no executable path",
        ));
    }
    Ok(PathBuf::from(path))
}

fn schedule_self_update(source: &Path, arguments: &[String]) -> Result<(), String> {
    let target = env::current_exe().map_err(|error| format!("locate Rune executable: {error}"))?;
    let script_path = env::temp_dir().join(format!("rune-update-{}.ps1", std::process::id()));
    let script = r#"param([string]$Source,[string]$Target,[string[]]$Arguments)
Start-Sleep -Seconds 2
Copy-Item -LiteralPath $Source -Destination $Target -Force
$SourceDirectory = Split-Path -Parent $Source
$TargetDirectory = Split-Path -Parent $Target
$BundledCloudflared = Join-Path $SourceDirectory 'cloudflared.exe'
if (Test-Path -LiteralPath $BundledCloudflared) {
  Copy-Item -LiteralPath $BundledCloudflared -Destination (Join-Path $TargetDirectory 'cloudflared.exe') -Force
}
Remove-Item -LiteralPath $Source -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
Start-Process -FilePath $Target -ArgumentList $Arguments
"#;
    fs::write(&script_path, script).map_err(|error| format!("write update helper: {error}"))?;
    Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script_path)
        .arg(source)
        .arg(&target)
        .args(arguments)
        .spawn()
        .map_err(|error| format!("schedule Rune restart: {error}"))?;
    Ok(())
}

fn version_key(value: &str) -> (u64, u64, u64) {
    let value = value.trim().trim_start_matches('v');
    let mut parts = value.split('.').map(|part| {
        part.chars()
            .take_while(|character| character.is_ascii_digit())
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn valid_repository_name(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && owner
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
}

fn discover_command() -> Result<(), String> {
    match discover_chatgpt() {
        Some(path) => println!("ChatGPT executable candidate: {}", path.display()),
        None => println!("No ChatGPT executable candidate found. Set --executable when launching."),
    }
    Ok(())
}

fn doctor_command() -> Result<(), String> {
    let path = config_path()?;
    let config = load_config()?;
    println!("Config: {}", path.display());
    println!("Profiles: {}", config.profiles.len());
    println!("Proxy profiles: {}", config.proxies.len());
    println!(
        "GitHub updates: {} (auto={})",
        config.github_repo, config.auto_update
    );
    println!(
        "Test domain: {}",
        config.test_domain.as_deref().unwrap_or("not configured")
    );
    println!(
        "ChatGPT executable: {}",
        config
            .chatgpt_executable
            .as_ref()
            .map(|path| format!("{}", path.display()))
            .unwrap_or_else(|| String::from("auto-discover"))
    );
    for profile in &config.profiles {
        println!(
            "profile {}: user-data={} [{}], CODEX_HOME={} [{}]",
            profile.id,
            profile.user_data_dir.display(),
            if profile.user_data_dir.is_dir() {
                "ready"
            } else {
                "missing"
            },
            profile.codex_home.display(),
            if profile.codex_home.is_dir() {
                "ready"
            } else {
                "missing"
            }
        );
    }
    Ok(())
}

fn ui_command(args: &[String]) -> Result<(), String> {
    let config = load_config()?;
    let port = optional_option(args, "--port")
        .map(|value| value.parse::<u16>().map_err(|_| "--port must be a number"))
        .transpose()?
        .unwrap_or(config.ui_port);
    maybe_auto_update(&config);
    let state = Arc::new(ServerState {
        config: Mutex::new(config),
        config_path: config_path()?,
        update_status: Mutex::new(String::from("Checking GitHub releases...")),
    });
    spawn_update_check(&state);
    let address = format!("http://127.0.0.1:{port}/");
    println!("{APP_NAME} UI: {address}");
    open_browser(&address);
    serve_ui(state, port)
}

fn launch_profile(
    config: &AppConfig,
    profile_id: &str,
    proxy_override: Option<&str>,
    executable_override: Option<PathBuf>,
    dry_run: bool,
) -> Result<(), String> {
    let profile = config
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| format!("profile '{profile_id}' does not exist"))?;
    if !profile.enabled {
        return Err(format!("profile '{profile_id}' is disabled"));
    }
    fs::create_dir_all(&profile.user_data_dir)
        .map_err(|error| format!("create user data directory: {error}"))?;
    fs::create_dir_all(&profile.codex_home)
        .map_err(|error| format!("create CODEX_HOME directory: {error}"))?;
    let executable = executable_override
        .or_else(|| config.chatgpt_executable.clone())
        .or_else(discover_chatgpt)
        .ok_or_else(|| {
            String::from("ChatGPT executable not found. Use --executable PATH or set chatgpt_executable in the config.")
        })?;

    let proxy_id = proxy_override.or(profile.proxy_id.as_deref());
    let proxy = proxy_id.map(|id| find_proxy(config, id)).transpose()?;
    let mut tunnel = None;
    let mut command = Command::new(&executable);
    command
        .arg(format!(
            "--user-data-dir={}",
            format!("{}", profile.user_data_dir.display())
        ))
        .env("CODEX_HOME", &profile.codex_home)
        .env("CODEX_ELECTRON_USER_DATA_PATH", &profile.user_data_dir)
        .stdin(Stdio::null());
    if let Some(proxy) = proxy {
        let runtime = prepare_proxy(proxy)?;
        tunnel = runtime.tunnel;
        if let Some(chromium_proxy) = runtime.chromium_proxy {
            command.arg(format!("--proxy-server={chromium_proxy}"));
        }
        for (key, value) in runtime.environment {
            command.env(key, value);
        }
    }

    println!("Launching profile '{profile_id}'");
    println!("Command: {}", command_line_preview(&command));
    if dry_run {
        drop(tunnel);
        return Ok(());
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("launch ChatGPT: {error}"))?;
    let status = child
        .wait()
        .map_err(|error| format!("wait for ChatGPT: {error}"))?;
    if let Some(mut tunnel) = tunnel {
        let _ = tunnel.kill();
        let _ = tunnel.wait();
    }
    println!("ChatGPT exited with {status}.");
    Ok(())
}

struct ProxyRuntime {
    chromium_proxy: Option<String>,
    environment: BTreeMap<String, String>,
    tunnel: Option<Child>,
}

fn prepare_proxy(proxy: &ProxyProfile) -> Result<ProxyRuntime, String> {
    match proxy.kind {
        ProxyKind::Direct => Ok(ProxyRuntime {
            chromium_proxy: None,
            environment: BTreeMap::new(),
            tunnel: None,
        }),
        ProxyKind::Http | ProxyKind::Socks5 => {
            let endpoint = normalized_proxy_endpoint(proxy)?;
            let mut environment = BTreeMap::new();
            environment.insert(String::from("HTTP_PROXY"), endpoint.clone());
            environment.insert(String::from("HTTPS_PROXY"), endpoint.clone());
            environment.insert(String::from("ALL_PROXY"), endpoint.clone());
            environment.insert(String::from("NO_PROXY"), proxy.no_proxy.clone());
            Ok(ProxyRuntime {
                chromium_proxy: Some(endpoint),
                environment,
                tunnel: None,
            })
        }
        ProxyKind::SshSocks5 => {
            let target = proxy
                .ssh_target
                .as_deref()
                .ok_or_else(|| String::from("ssh-socks5 proxy has no ssh target"))?;
            let port = proxy.ssh_local_port.unwrap_or(10808);
            let mut ssh = Command::new("ssh");
            ssh.arg("-N")
                .arg("-D")
                .arg(format!("127.0.0.1:{port}"))
                .arg("-o")
                .arg("ExitOnForwardFailure=yes")
                .arg("-o")
                .arg("ServerAliveInterval=30");
            if let Some(identity_file) = &proxy.identity_file {
                ssh.arg("-i").arg(identity_file);
            }
            ssh.arg(target).stdout(Stdio::null()).stderr(Stdio::null());
            let mut tunnel = ssh
                .spawn()
                .map_err(|error| format!("start ssh tunnel: {error}"))?;
            if !wait_for_tcp("127.0.0.1", port, Duration::from_secs(5)) {
                let _ = tunnel.kill();
                let _ = tunnel.wait();
                return Err(format!(
                    "SSH tunnel did not open 127.0.0.1:{port} within 5 seconds"
                ));
            }
            let endpoint = format!("socks5://127.0.0.1:{port}");
            let mut environment = BTreeMap::new();
            environment.insert(String::from("HTTP_PROXY"), endpoint.clone());
            environment.insert(String::from("HTTPS_PROXY"), endpoint.clone());
            environment.insert(String::from("ALL_PROXY"), endpoint.clone());
            environment.insert(String::from("NO_PROXY"), proxy.no_proxy.clone());
            Ok(ProxyRuntime {
                chromium_proxy: Some(endpoint),
                environment,
                tunnel: Some(tunnel),
            })
        }
        ProxyKind::CloudflareTcp => {
            let hostname = normalize_domain(&proxy.endpoint)?;
            let destination = proxy
                .cloudflare_destination
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or("127.0.0.1:8444");
            let destination = endpoint_host_port(destination)?;
            let port = proxy.ssh_local_port.unwrap_or(18084);
            let mut cloudflared = Command::new(cloudflared_executable());
            cloudflared
                .args([
                    "access",
                    "tcp",
                    "--hostname",
                    &hostname,
                    "--destination",
                    &destination,
                    "--url",
                    &format!("127.0.0.1:{port}"),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut tunnel = cloudflared
                .spawn()
                .map_err(|error| format!("start Cloudflare TCP bridge: {error}"))?;
            if !wait_for_tcp("127.0.0.1", port, Duration::from_secs(8)) {
                let _ = tunnel.kill();
                let _ = tunnel.wait();
                return Err(format!(
                    "Cloudflare TCP bridge did not open 127.0.0.1:{port} within 8 seconds"
                ));
            }
            let endpoint = proxy_endpoint_with_auth(
                "http",
                &format!("127.0.0.1:{port}"),
                proxy.proxy_username.as_deref(),
                proxy.proxy_password.as_deref(),
            );
            let mut environment = BTreeMap::new();
            environment.insert(String::from("HTTP_PROXY"), endpoint.clone());
            environment.insert(String::from("HTTPS_PROXY"), endpoint.clone());
            environment.insert(String::from("ALL_PROXY"), endpoint.clone());
            environment.insert(String::from("NO_PROXY"), proxy.no_proxy.clone());
            Ok(ProxyRuntime {
                chromium_proxy: Some(endpoint),
                environment,
                tunnel: Some(tunnel),
            })
        }
    }
}

fn cloudflared_executable() -> PathBuf {
    let executable_name = if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    if let Ok(current_executable) = env::current_exe() {
        if let Some(directory) = current_executable.parent() {
            let bundled = directory.join(executable_name);
            if bundled.is_file() {
                return bundled;
            }
        }
    }
    PathBuf::from(executable_name)
}

fn proxy_endpoint_with_auth(
    scheme: &str,
    address: &str,
    username: Option<&str>,
    password: Option<&str>,
) -> String {
    match (username, password) {
        (Some(username), Some(password)) => format!(
            "{scheme}://{}:{}@{address}",
            percent_encode(username),
            percent_encode(password)
        ),
        _ => format!("{scheme}://{address}"),
    }
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn normalized_proxy_endpoint(proxy: &ProxyProfile) -> Result<String, String> {
    if proxy.endpoint.trim().is_empty() {
        return Err(format!("proxy '{}' has no endpoint", proxy.id));
    }
    let endpoint = proxy.endpoint.trim();
    if endpoint.contains("://") {
        return Ok(String::from(endpoint));
    }
    let scheme = match proxy.kind {
        ProxyKind::Http => "http",
        ProxyKind::Socks5 => "socks5",
        _ => {
            return Err(String::from(
                "this proxy mode does not use a fixed endpoint",
            ))
        }
    };
    Ok(format!("{scheme}://{endpoint}"))
}

fn test_proxy(proxy: &ProxyProfile, domain: Option<&str>) -> Result<String, String> {
    if let Some(domain) = domain {
        return test_route(proxy, domain);
    }
    if proxy.kind == ProxyKind::Direct {
        return Ok(String::from(
            "direct mode is selected, so there is no proxy endpoint to test",
        ));
    }
    if proxy.kind == ProxyKind::SshSocks5 {
        let runtime = prepare_proxy(proxy)?;
        let local = proxy.ssh_local_port.unwrap_or(10808);
        let mut tunnel = runtime.tunnel;
        let result = if wait_for_tcp("127.0.0.1", local, Duration::from_secs(1)) {
            format!("SSH SOCKS5 tunnel is reachable at 127.0.0.1:{local}")
        } else {
            format!("SSH SOCKS5 tunnel is not reachable at 127.0.0.1:{local}")
        };
        if let Some(ref mut tunnel) = tunnel {
            let _ = tunnel.kill();
            let _ = tunnel.wait();
        }
        return Ok(result);
    }
    if proxy.kind == ProxyKind::CloudflareTcp {
        let runtime = prepare_proxy(proxy)?;
        let local = proxy.ssh_local_port.unwrap_or(18084);
        let result = if wait_for_tcp("127.0.0.1", local, Duration::from_secs(1)) {
            format!("Cloudflare TCP bridge is reachable at 127.0.0.1:{local}")
        } else {
            format!("Cloudflare TCP bridge is not reachable at 127.0.0.1:{local}")
        };
        if let Some(mut tunnel) = runtime.tunnel {
            let _ = tunnel.kill();
            let _ = tunnel.wait();
        }
        return Ok(result);
    }
    let endpoint = normalized_proxy_endpoint(proxy)?;
    let address = endpoint_host_port(&endpoint)?;
    if wait_for_socket(&address, Duration::from_secs(5)) {
        Ok(format!("TCP endpoint {address} is reachable"))
    } else {
        Ok(format!("TCP endpoint {address} is not reachable"))
    }
}

fn test_route(proxy: &ProxyProfile, domain: &str) -> Result<String, String> {
    let domain = normalize_domain(domain)?;
    match proxy.kind {
        ProxyKind::Direct => {
            let address = format!("{domain}:443");
            open_socket(&address, Duration::from_secs(8))?;
            Ok(format!("direct TCP connection to {domain}:443 succeeded"))
        }
        ProxyKind::Http => {
            let endpoint = normalized_proxy_endpoint(proxy)?;
            let address = endpoint_host_port(&endpoint)?;
            let mut stream = open_socket(&address, Duration::from_secs(8))?;
            http_proxy_connect(&mut stream, &domain, proxy_credentials(proxy))?;
            Ok(format!("HTTP proxy connected to {domain}:443"))
        }
        ProxyKind::Socks5 => {
            let endpoint = normalized_proxy_endpoint(proxy)?;
            let address = endpoint_host_port(&endpoint)?;
            let stream = open_socket(&address, Duration::from_secs(8))?;
            socks5_connect(stream, &domain, proxy_credentials(proxy))?;
            Ok(format!("SOCKS5 proxy connected to {domain}:443"))
        }
        ProxyKind::SshSocks5 => {
            let runtime = prepare_proxy(proxy)?;
            let local = proxy.ssh_local_port.unwrap_or(10808);
            let address = format!("127.0.0.1:{local}");
            let result = open_socket(&address, Duration::from_secs(8))
                .and_then(|stream| socks5_connect(stream, &domain, proxy_credentials(proxy)));
            if let Some(mut tunnel) = runtime.tunnel {
                let _ = tunnel.kill();
                let _ = tunnel.wait();
            }
            result.map(|_| format!("SSH SOCKS5 tunnel connected to {domain}:443"))
        }
        ProxyKind::CloudflareTcp => {
            let runtime = prepare_proxy(proxy)?;
            let local = proxy.ssh_local_port.unwrap_or(18084);
            let address = format!("127.0.0.1:{local}");
            let result = open_socket(&address, Duration::from_secs(8)).and_then(|mut stream| {
                http_proxy_connect(&mut stream, &domain, proxy_credentials(proxy))
            });
            if let Some(mut tunnel) = runtime.tunnel {
                let _ = tunnel.kill();
                let _ = tunnel.wait();
            }
            result.map(|_| format!("Cloudflare TCP bridge connected to {domain}:443"))
        }
    }
}

fn normalize_domain(value: &str) -> Result<String, String> {
    let without_scheme = value
        .trim()
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(value.trim());
    let authority = without_scheme.split('/').next().unwrap_or_default();
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    let host = if authority.starts_with('[') {
        authority
            .strip_prefix('[')
            .and_then(|value| value.split(']').next())
            .unwrap_or_default()
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if port.chars().all(|character| character.is_ascii_digit()) {
            host
        } else {
            authority
        }
    } else {
        authority
    };
    if host.is_empty()
        || host.chars().any(|character| character.is_whitespace())
        || host.contains(':')
    {
        return Err(format!("invalid test domain '{value}'"));
    }
    Ok(String::from(host))
}

fn http_proxy_connect(
    stream: &mut TcpStream,
    domain: &str,
    credentials: Option<(&str, &str)>,
) -> Result<(), String> {
    let authorization = credentials
        .map(|(username, password)| {
            format!(
                "Proxy-Authorization: Basic {}\r\n",
                base64_encode(format!("{username}:{password}").as_bytes())
            )
        })
        .unwrap_or_default();
    let request = format!(
        "CONNECT {domain}:443 HTTP/1.1\r\nHost: {domain}:443\r\n{authorization}Proxy-Connection: Keep-Alive\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write HTTP CONNECT: {error}"))?;
    let mut response = [0_u8; 4096];
    let length = stream
        .read(&mut response)
        .map_err(|error| format!("read HTTP CONNECT response: {error}"))?;
    let response = String::from_utf8_lossy(&response[..length]);
    let status_line = response.lines().next().unwrap_or_default();
    if status_line.contains(" 200 ") {
        Ok(())
    } else {
        Err(format!("HTTP proxy rejected CONNECT with '{status_line}'"))
    }
}

fn socks5_connect(
    mut stream: TcpStream,
    domain: &str,
    credentials: Option<(&str, &str)>,
) -> Result<(), String> {
    let greeting = if credentials.is_some() {
        [5, 2, 0, 2]
    } else {
        [5, 1, 0, 0]
    };
    stream
        .write_all(&greeting[..if credentials.is_some() { 4 } else { 3 }])
        .map_err(|error| format!("write SOCKS5 greeting: {error}"))?;
    let mut greeting = [0_u8; 2];
    stream
        .read_exact(&mut greeting)
        .map_err(|error| format!("read SOCKS5 greeting: {error}"))?;
    if greeting[0] != 5 {
        return Err(format!(
            "SOCKS5 proxy selected unsupported method {}",
            greeting[1]
        ));
    }
    if let Some((username, password)) = credentials {
        if greeting[1] != 2 {
            return Err(format!(
                "SOCKS5 proxy selected unsupported method {}",
                greeting[1]
            ));
        }
        if username.len() > 255 || password.len() > 255 {
            return Err(String::from("SOCKS5 credentials are longer than 255 bytes"));
        }
        let mut authentication = Vec::with_capacity(username.len() + password.len() + 3);
        authentication.push(1);
        authentication.push(username.len() as u8);
        authentication.extend(username.as_bytes());
        authentication.push(password.len() as u8);
        authentication.extend(password.as_bytes());
        stream
            .write_all(&authentication)
            .map_err(|error| format!("write SOCKS5 authentication: {error}"))?;
        let mut authentication_response = [0_u8; 2];
        stream
            .read_exact(&mut authentication_response)
            .map_err(|error| format!("read SOCKS5 authentication response: {error}"))?;
        if authentication_response != [1, 0] {
            return Err(String::from("SOCKS5 proxy rejected username and password"));
        }
    } else if greeting[1] != 0 {
        return Err(format!(
            "SOCKS5 proxy selected unsupported method {}",
            greeting[1]
        ));
    }
    let domain_bytes = domain.as_bytes();
    if domain_bytes.len() > 255 {
        return Err(String::from("test domain is longer than 255 bytes"));
    }
    let mut request = Vec::with_capacity(domain_bytes.len() + 7);
    request.extend([5, 1, 0, 3, domain_bytes.len() as u8]);
    request.extend(domain_bytes);
    request.extend([1, 187]);
    stream
        .write_all(&request)
        .map_err(|error| format!("write SOCKS5 CONNECT: {error}"))?;
    let mut header = [0_u8; 4];
    stream
        .read_exact(&mut header)
        .map_err(|error| format!("read SOCKS5 CONNECT response: {error}"))?;
    if header[1] != 0 {
        return Err(format!(
            "SOCKS5 proxy rejected CONNECT with reply {}",
            header[1]
        ));
    }
    let address_length = match header[3] {
        1 => 4,
        3 => {
            let mut length = [0_u8; 1];
            stream
                .read_exact(&mut length)
                .map_err(|error| format!("read SOCKS5 domain response: {error}"))?;
            length[0] as usize
        }
        4 => 16,
        other => {
            return Err(format!(
                "SOCKS5 proxy returned unknown address type {other}"
            ))
        }
    };
    let mut address = vec![0_u8; address_length + 2];
    stream
        .read_exact(&mut address)
        .map_err(|error| format!("read SOCKS5 address response: {error}"))?;
    Ok(())
}

fn proxy_credentials(proxy: &ProxyProfile) -> Option<(&str, &str)> {
    match (
        proxy.proxy_username.as_deref(),
        proxy.proxy_password.as_deref(),
    ) {
        (Some(username), Some(password)) => Some((username, password)),
        _ => None,
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    let mut index = 0;
    while index < bytes.len() {
        let first = bytes[index];
        let second = bytes.get(index + 1).copied();
        let third = bytes.get(index + 2).copied();
        output.push(TABLE[(first >> 2) as usize] as char);
        output.push(TABLE[((first & 0x03) << 4 | second.unwrap_or(0) >> 4) as usize] as char);
        output.push(match second {
            Some(second) => {
                TABLE[((second & 0x0f) << 2 | third.unwrap_or(0) >> 6) as usize] as char
            }
            None => '=',
        });
        output.push(match third {
            Some(third) => TABLE[(third & 0x3f) as usize] as char,
            None => '=',
        });
        index += 3;
    }
    output
}

fn endpoint_host_port(endpoint: &str) -> Result<String, String> {
    let without_scheme = endpoint
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(endpoint);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    let authority = authority
        .rsplit_once('@')
        .map(|(_, value)| value)
        .unwrap_or(authority);
    if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| format!("invalid endpoint '{endpoint}'"))?;
        let host = &authority[..=end];
        let port = authority[end + 1..]
            .strip_prefix(':')
            .ok_or_else(|| format!("endpoint '{endpoint}' needs a port"))?;
        return Ok(format!("{host}:{port}"));
    }
    let (host, port) = authority
        .rsplit_once(':')
        .ok_or_else(|| format!("endpoint '{endpoint}' needs HOST:PORT"))?;
    if host.is_empty() || port.is_empty() {
        return Err(format!("invalid endpoint '{endpoint}'"));
    }
    Ok(format!("{host}:{port}"))
}

fn open_socket(address: &str, timeout: Duration) -> Result<TcpStream, String> {
    let addresses = address
        .to_socket_addrs()
        .map_err(|error| format!("resolve {address}: {error}"))?;
    for address in addresses {
        if let Ok(stream) = TcpStream::connect_timeout(&address, timeout) {
            let _ = stream.set_read_timeout(Some(timeout));
            let _ = stream.set_write_timeout(Some(timeout));
            return Ok(stream);
        }
    }
    Err(format!("could not connect to {address}"))
}

fn wait_for_socket(address: &str, timeout: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if open_socket(address, Duration::from_millis(200)).is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn wait_for_tcp(host: &str, port: u16, timeout: Duration) -> bool {
    wait_for_socket(&format!("{host}:{port}"), timeout)
}

fn find_proxy<'a>(config: &'a AppConfig, id: &str) -> Result<&'a ProxyProfile, String> {
    config
        .proxies
        .iter()
        .find(|proxy| proxy.id == id)
        .ok_or_else(|| format!("proxy '{id}' does not exist"))
}

fn ensure_proxy_exists(config: &AppConfig, id: &str) -> Result<(), String> {
    find_proxy(config, id).map(|_| ())
}

fn profile_root(id: &str) -> Result<PathBuf, String> {
    Ok(config_path()?
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("profiles")
        .join(id))
}

fn config_path() -> Result<PathBuf, String> {
    let base = if cfg!(windows) {
        env::var_os("APPDATA")
            .or_else(|| env::var_os("LOCALAPPDATA"))
            .map(PathBuf::from)
            .ok_or_else(|| String::from("APPDATA is not set"))?
    } else if let Some(path) = env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(path)
    } else {
        PathBuf::from(env::var_os("HOME").ok_or_else(|| String::from("HOME is not set"))?)
            .join(".config")
    };
    Ok(base.join("ChatGPTManager").join("config.conf"))
}

fn load_config() -> Result<AppConfig, String> {
    let path = config_path()?;
    if !path.is_file() {
        return Ok(AppConfig::empty());
    }
    let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    parse_config(&text)
}

fn save_config(path: &Path, config: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let temporary = path.with_extension("conf.tmp");
    fs::write(&temporary, serialize_config(config))
        .map_err(|error| format!("write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path).map_err(|error| format!("replace {}: {error}", path.display()))
}

fn serialize_config(config: &AppConfig) -> String {
    let mut out = format!(
        "version={}\nui_port={}\ngithub_repo={}\nauto_update={}\ntest_domain={}\n",
        config.version,
        config.ui_port,
        escape(&config.github_repo),
        config.auto_update,
        escape(config.test_domain.as_deref().unwrap_or_default())
    );
    if let Some(executable) = &config.chatgpt_executable {
        out.push_str(&format!(
            "chatgpt_executable={}\n",
            escape(&format!("{}", executable.display()))
        ));
    }
    for proxy in &config.proxies {
        out.push_str(&format!("\n[proxy {}]\n", proxy.id));
        out.push_str(&format!("name={}\n", escape(&proxy.name)));
        out.push_str(&format!("kind={}\n", proxy.kind.as_str()));
        out.push_str(&format!("endpoint={}\n", escape(&proxy.endpoint)));
        out.push_str(&format!(
            "ssh_target={}\n",
            escape(proxy.ssh_target.as_deref().unwrap_or_default())
        ));
        out.push_str(&format!(
            "ssh_local_port={}\n",
            proxy
                .ssh_local_port
                .map(|port| format!("{}", port))
                .unwrap_or_default()
        ));
        out.push_str(&format!(
            "cloudflare_destination={}\n",
            escape(proxy.cloudflare_destination.as_deref().unwrap_or_default())
        ));
        out.push_str(&format!(
            "proxy_username={}\n",
            escape(proxy.proxy_username.as_deref().unwrap_or_default())
        ));
        out.push_str(&format!(
            "proxy_password={}\n",
            escape(proxy.proxy_password.as_deref().unwrap_or_default())
        ));
        out.push_str(&format!(
            "identity_file={}\n",
            escape(
                &proxy
                    .identity_file
                    .as_deref()
                    .map(|path| format!("{}", path.display()))
                    .map(|value| value)
                    .unwrap_or_default()
            )
        ));
        out.push_str(&format!("no_proxy={}\n", escape(&proxy.no_proxy)));
    }
    for profile in &config.profiles {
        out.push_str(&format!("\n[profile {}]\n", profile.id));
        out.push_str(&format!("name={}\n", escape(&profile.name)));
        out.push_str(&format!(
            "user_data_dir={}\n",
            escape(&format!("{}", profile.user_data_dir.display()))
        ));
        out.push_str(&format!(
            "codex_home={}\n",
            escape(&format!("{}", profile.codex_home.display()))
        ));
        out.push_str(&format!(
            "proxy_id={}\n",
            escape(profile.proxy_id.as_deref().unwrap_or_default())
        ));
        out.push_str(&format!("enabled={}\n", profile.enabled));
        out.push_str(&format!("created_at={}\n", escape(&profile.created_at)));
    }
    out
}

fn parse_config(text: &str) -> Result<AppConfig, String> {
    let mut config = AppConfig::empty();
    let mut section: Option<(String, String)> = None;
    let mut values = BTreeMap::new();
    let flush = |config: &mut AppConfig,
                 section: &mut Option<(String, String)>,
                 values: &mut BTreeMap<String, String>|
     -> Result<(), String> {
        let current = section.take();
        if let Some((kind, id)) = current {
            if kind == "proxy" {
                config.proxies.push(ProxyProfile {
                    id,
                    name: get_value(values, "name"),
                    kind: ProxyKind::parse(&get_value(values, "kind")),
                    endpoint: get_value(values, "endpoint"),
                    ssh_target: optional_value(values, "ssh_target"),
                    ssh_local_port: parse_optional_port(values, "ssh_local_port")?,
                    cloudflare_destination: optional_value(values, "cloudflare_destination"),
                    proxy_username: optional_value(values, "proxy_username"),
                    proxy_password: optional_value(values, "proxy_password"),
                    identity_file: optional_value(values, "identity_file").map(PathBuf::from),
                    no_proxy: optional_value(values, "no_proxy")
                        .unwrap_or_else(|| String::from("127.0.0.1,localhost")),
                });
            } else if kind == "profile" {
                config.profiles.push(AccountProfile {
                    id,
                    name: get_value(values, "name"),
                    user_data_dir: PathBuf::from(get_value(values, "user_data_dir")),
                    codex_home: PathBuf::from(get_value(values, "codex_home")),
                    proxy_id: optional_value(values, "proxy_id"),
                    enabled: optional_value(values, "enabled")
                        .map(|value| value == "true")
                        .unwrap_or(true),
                    created_at: optional_value(values, "created_at").unwrap_or_else(now_string),
                });
            }
        } else {
            if let Some(value) = values.get("version") {
                config.version = value
                    .parse()
                    .map_err(|_| String::from("version must be a number"))?;
            }
            if let Some(value) = values.get("ui_port") {
                config.ui_port = value
                    .parse()
                    .map_err(|_| String::from("ui_port must be a number"))?;
            }
            if let Some(value) = optional_value(values, "github_repo") {
                config.github_repo = value;
            }
            if let Some(value) = optional_value(values, "auto_update") {
                config.auto_update = value == "true";
            }
            config.test_domain = optional_value(values, "test_domain");
            config.chatgpt_executable =
                optional_value(values, "chatgpt_executable").map(PathBuf::from);
        }
        values.clear();
        Ok(())
    };

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            flush(&mut config, &mut section, &mut values)?;
            let mut parts = header.splitn(2, ' ');
            let kind = String::from(parts.next().unwrap_or_default());
            let id = String::from(parts.next().unwrap_or_default().trim());
            if (kind != "proxy" && kind != "profile") || id.is_empty() {
                return Err(format!("invalid section '{header}'"));
            }
            section = Some((kind, id));
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            values.insert(String::from(key.trim()), unescape(value.trim()));
        }
    }
    flush(&mut config, &mut section, &mut values)?;
    Ok(config)
}

fn get_value(values: &BTreeMap<String, String>, key: &str) -> String {
    values.get(key).cloned().unwrap_or_default()
}

fn optional_value(values: &BTreeMap<String, String>, key: &str) -> Option<String> {
    values.get(key).filter(|value| !value.is_empty()).cloned()
}

fn parse_optional_port(
    values: &BTreeMap<String, String>,
    key: &str,
) -> Result<Option<u16>, String> {
    optional_value(values, key)
        .map(|value| {
            value
                .parse::<u16>()
                .map_err(|_| format!("{key} must be a number"))
        })
        .transpose()
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\n")
        .replace('\r', "\r")
}

fn unescape(value: &str) -> String {
    let mut result = String::new();
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            result.push(match character {
                'n' => '\n',
                'r' => '\r',
                other => other,
            });
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else {
            result.push(character);
        }
    }
    if escaped {
        result.push('\\');
    }
    result
}

fn required_option(args: &[String], name: &str) -> Result<String, String> {
    optional_option(args, name).ok_or_else(|| format!("missing required option {name}"))
}

fn optional_option(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|window| window[0] == name)
        .map(|window| window[1].clone())
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Err(String::from(
            "IDs may contain only ASCII letters, numbers, '-' and '_'",
        ));
    }
    Ok(())
}

fn now_string() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| format!("{}", duration.as_secs()))
        .unwrap_or_else(|_| String::from("0"))
}

fn discover_chatgpt() -> Option<PathBuf> {
    if cfg!(windows) {
        let script = r#"$package = Get-AppxPackage -Name 'OpenAI.ChatGPT' -ErrorAction SilentlyContinue | Select-Object -First 1; if ($package) { $candidate = Get-ChildItem -LiteralPath $package.InstallLocation -Filter 'ChatGPT.exe' -File -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1; if ($candidate) { $candidate.FullName } }"#;
        let output = Command::new("powershell")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .output()
            .ok()?;
        let path = format!("{}", String::from_utf8_lossy(&output.stdout).trim());
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    None
}

fn command_line_preview(command: &Command) -> String {
    let program = format!("{:?}", command.get_program());
    let args = command
        .get_args()
        .map(|arg| format!("{:?}", arg))
        .collect::<Vec<_>>()
        .join(" ");
    if args.is_empty() {
        program
    } else {
        format!("{program} {args}")
    }
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
}

struct ServerState {
    config: Mutex<AppConfig>,
    config_path: PathBuf,
    update_status: Mutex<String>,
}

fn serve_ui(state: Arc<ServerState>, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .map_err(|error| format!("bind UI on 127.0.0.1:{port}: {error}"))?;
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state = Arc::clone(&state);
                thread::spawn(move || {
                    if let Err(error) = handle_http(stream, state) {
                        eprintln!("UI request error: {error}");
                    }
                });
            }
            Err(error) => eprintln!("UI accept error: {error}"),
        }
    }
    Ok(())
}

fn handle_http(mut stream: TcpStream, state: Arc<ServerState>) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| format!("{}", error))?;
    let mut buffer = vec![0_u8; 64 * 1024];
    let length = stream
        .read(&mut buffer)
        .map_err(|error| format!("{}", error))?;
    if length == 0 {
        return Ok(());
    }
    let request = String::from_utf8_lossy(&buffer[..length]);
    let (header_text, initial_body) = request.split_once("\r\n\r\n").unwrap_or((&request, ""));
    let request_line = header_text.lines().next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path);
    let content_length = header_text
        .lines()
        .find_map(|line| {
            line.strip_prefix("Content-Length:")
                .or_else(|| line.strip_prefix("content-length:"))
        })
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > 1024 * 1024 {
        return write_response(
            &mut stream,
            413,
            "text/plain; charset=utf-8",
            "request too large",
        );
    }
    let body = if initial_body.len() < content_length {
        let mut bytes = initial_body.as_bytes().to_vec();
        let mut remaining = vec![0_u8; content_length - bytes.len()];
        stream
            .read_exact(&mut remaining)
            .map_err(|error| format!("{}", error))?;
        bytes.extend(remaining);
        format!("{}", String::from_utf8_lossy(&bytes))
    } else {
        String::from(&initial_body[..content_length.min(initial_body.len())])
    };

    match (method, path) {
        ("GET", "/") => write_response(&mut stream, 200, "text/html; charset=utf-8", UI_HTML),
        ("GET", "/api/state") => {
            let config = state
                .config
                .lock()
                .map_err(|_| String::from("config lock poisoned"))?;
            let update_status = state
                .update_status
                .lock()
                .map_err(|_| String::from("update status lock poisoned"))?;
            let json = config_json(&config, &state.config_path, &update_status);
            write_response(&mut stream, 200, "application/json; charset=utf-8", &json)
        }
        ("POST", "/api/profile") => {
            let fields = parse_form(&body);
            api_result(&mut stream, add_profile_from_form(&state, &fields))
        }
        ("POST", "/api/proxy") => {
            let fields = parse_form(&body);
            api_result(&mut stream, add_proxy_from_form(&state, &fields))
        }
        ("POST", "/api/launch") => {
            let fields = parse_form(&body);
            let profile_id = fields.get("profile_id").cloned().unwrap_or_default();
            let proxy_id = fields
                .get("proxy_id")
                .filter(|value| !value.is_empty())
                .cloned();
            let state_for_launch = Arc::clone(&state);
            thread::spawn(move || {
                let config = state_for_launch
                    .config
                    .lock()
                    .ok()
                    .map(|config| config.clone());
                if let Some(config) = config {
                    if let Err(error) =
                        launch_profile(&config, &profile_id, proxy_id.as_deref(), None, false)
                    {
                        eprintln!("UI launch error: {error}");
                    }
                }
            });
            api_result(&mut stream, Ok(String::from("launch request accepted")))
        }
        ("POST", "/api/domain") => {
            let fields = parse_form(&body);
            api_result(&mut stream, set_domain_from_form(&state, &fields))
        }
        ("POST", "/api/update") => {
            let result = update_status_message(&state);
            api_result(&mut stream, result)
        }
        ("POST", "/api/test-proxy") => {
            let fields = parse_form(&body);
            let result = state
                .config
                .lock()
                .map_err(|_| String::from("config lock poisoned"))
                .and_then(|config| {
                    let id = fields
                        .get("proxy_id")
                        .ok_or_else(|| String::from("proxy_id is required"))?;
                    let proxy = find_proxy(&config, id)?;
                    let domain = fields
                        .get("domain")
                        .filter(|value| !value.is_empty())
                        .cloned()
                        .or_else(|| config.test_domain.clone());
                    test_proxy(proxy, domain.as_deref())
                });
            api_result(&mut stream, result)
        }
        _ => write_response(&mut stream, 404, "text/plain; charset=utf-8", "not found"),
    }
}

fn update_status_message(state: &ServerState) -> Result<String, String> {
    let config = state
        .config
        .lock()
        .map_err(|_| String::from("config lock poisoned"))?
        .clone();
    let message = match latest_release(&config.github_repo) {
        Ok(release) if version_key(&release.tag) > version_key(env!("CARGO_PKG_VERSION")) => {
            format!(
                "Update available: {}. Run rune update to apply it.",
                release.tag
            )
        }
        Ok(_) => format!("Rune is up to date at v{}.", env!("CARGO_PKG_VERSION")),
        Err(error) => format!("Update check unavailable: {error}"),
    };
    if let Ok(mut status) = state.update_status.lock() {
        *status = message.clone();
    }
    Ok(message)
}

fn add_profile_from_form(
    state: &ServerState,
    fields: &BTreeMap<String, String>,
) -> Result<String, String> {
    let id = fields.get("id").cloned().unwrap_or_default();
    let name = fields.get("name").cloned().unwrap_or_default();
    validate_id(&id)?;
    if name.trim().is_empty() {
        return Err(String::from("profile name is required"));
    }
    let mut config = state
        .config
        .lock()
        .map_err(|_| String::from("config lock poisoned"))?;
    if config.profiles.iter().any(|profile| profile.id == id) {
        return Err(format!("profile '{id}' already exists"));
    }
    let root = state
        .config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("profiles")
        .join(&id);
    let user_data_dir = root.join("user-data");
    let codex_home = root.join("codex-home");
    let proxy_id = fields
        .get("proxy_id")
        .filter(|value| !value.is_empty())
        .cloned();
    if let Some(proxy_id) = &proxy_id {
        ensure_proxy_exists(&config, proxy_id)?;
    }
    fs::create_dir_all(&user_data_dir)
        .map_err(|error| format!("create user data directory: {error}"))?;
    fs::create_dir_all(&codex_home)
        .map_err(|error| format!("create CODEX_HOME directory: {error}"))?;
    config.profiles.push(AccountProfile {
        id: id.clone(),
        name,
        user_data_dir,
        codex_home,
        proxy_id,
        enabled: true,
        created_at: now_string(),
    });
    save_config(&state.config_path, &config)?;
    Ok(format!("profile '{id}' added"))
}

fn set_domain_from_form(
    state: &ServerState,
    fields: &BTreeMap<String, String>,
) -> Result<String, String> {
    let value = fields.get("domain").cloned().unwrap_or_default();
    let domain = normalize_domain(&value)?;
    let mut config = state
        .config
        .lock()
        .map_err(|_| String::from("config lock poisoned"))?;
    config.test_domain = Some(domain.clone());
    save_config(&state.config_path, &config)?;
    Ok(format!("test domain set to {domain}"))
}

fn add_proxy_from_form(
    state: &ServerState,
    fields: &BTreeMap<String, String>,
) -> Result<String, String> {
    let id = fields.get("id").cloned().unwrap_or_default();
    let name = fields.get("name").cloned().unwrap_or_default();
    validate_id(&id)?;
    if name.trim().is_empty() {
        return Err(String::from("proxy name is required"));
    }
    let kind = ProxyKind::parse(fields.get("kind").map(String::as_str).unwrap_or("direct"));
    let endpoint = fields.get("endpoint").cloned().unwrap_or_default();
    let ssh_target = fields
        .get("ssh_target")
        .filter(|value| !value.is_empty())
        .cloned();
    let ssh_local_port = fields
        .get("local_port")
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u16>()
                .map_err(|_| String::from("local port must be a number"))
        })
        .transpose()?;
    let cloudflare_destination = fields
        .get("cloudflare_destination")
        .filter(|value| !value.is_empty())
        .cloned();
    let proxy_username = fields
        .get("username")
        .filter(|value| !value.is_empty())
        .cloned();
    let proxy_password = fields
        .get("password")
        .filter(|value| !value.is_empty())
        .cloned();
    if kind == ProxyKind::SshSocks5 && ssh_target.is_none() {
        return Err(String::from("SSH SOCKS5 requires an SSH target"));
    }
    if kind == ProxyKind::CloudflareTcp && id.is_empty() {
        return Err(String::from("Cloudflare TCP requires a proxy ID"));
    }
    if proxy_username.is_some() != proxy_password.is_some() {
        return Err(String::from(
            "username and password must be provided together",
        ));
    }
    let mut config = state
        .config
        .lock()
        .map_err(|_| String::from("config lock poisoned"))?;
    if config.proxies.iter().any(|proxy| proxy.id == id) {
        return Err(format!("proxy '{id}' already exists"));
    }
    config.proxies.push(ProxyProfile {
        id: id.clone(),
        name,
        kind,
        endpoint,
        ssh_target,
        ssh_local_port,
        cloudflare_destination,
        proxy_username,
        proxy_password,
        identity_file: None,
        no_proxy: String::from("127.0.0.1,localhost"),
    });
    save_config(&state.config_path, &config)?;
    Ok(format!("proxy '{id}' added"))
}

fn api_result(stream: &mut TcpStream, result: Result<String, String>) -> Result<(), String> {
    match result {
        Ok(message) => {
            let body = format!(r#"{{"ok":true,"message":"{}"}}"#, json_escape(&message));
            write_response(stream, 200, "application/json; charset=utf-8", &body)
        }
        Err(error) => {
            let body = format!(r#"{{"ok":false,"message":"{}"}}"#, json_escape(&error));
            write_response(stream, 400, "application/json; charset=utf-8", &body)
        }
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
) -> Result<(), String> {
    let status_text = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {status_text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.as_bytes().len()
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|error| format!("{}", error))
}

fn parse_form(body: &str) -> BTreeMap<String, String> {
    body.split('&')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            Some((url_decode(key), url_decode(value)))
        })
        .collect()
}

fn url_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'+' {
            output.push(b' ');
            index += 1;
        } else if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                output.push((high * 16 + low) as u8);
                index += 3;
            } else {
                output.push(bytes[index]);
                index += 1;
            }
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    format!("{}", String::from_utf8_lossy(&output))
}

fn config_json(config: &AppConfig, config_path: &Path, update_status: &str) -> String {
    let profiles = config
        .profiles
        .iter()
        .map(|profile| {
            format!(
                r#"{{"id":"{}","name":"{}","proxy_id":"{}","user_data_dir":"{}","codex_home":"{}","enabled":{}}}"#,
                json_escape(&profile.id),
                json_escape(&profile.name),
                json_escape(profile.proxy_id.as_deref().unwrap_or_default()),
                json_escape(&format!("{}", profile.user_data_dir.display())),
                json_escape(&format!("{}", profile.codex_home.display())),
                profile.enabled
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let proxies = config
        .proxies
        .iter()
        .map(|proxy| {
            format!(
                r#"{{"id":"{}","name":"{}","kind":"{}","endpoint":"{}","ssh_target":"{}","cloudflare_destination":"{}","auth_configured":{}}}"#,
                json_escape(&proxy.id),
                json_escape(&proxy.name),
                proxy.kind.as_str(),
                json_escape(&proxy.endpoint),
                json_escape(proxy.ssh_target.as_deref().unwrap_or_default()),
                json_escape(
                    proxy
                        .cloudflare_destination
                        .as_deref()
                        .unwrap_or_default()
                ),
                proxy.proxy_username.is_some() && proxy.proxy_password.is_some()
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let executable = config
        .chatgpt_executable
        .as_ref()
        .map(|path| format!("{}", path.display()))
        .unwrap_or_default();
    format!(
        r#"{{"config_path":"{}","ui_port":{},"github_repo":"{}","auto_update":{},"test_domain":"{}","update_status":"{}","chatgpt_executable":"{}","profiles":[{}],"proxies":[{}]}}"#,
        json_escape(&format!("{}", config_path.display())),
        config.ui_port,
        json_escape(&config.github_repo),
        config.auto_update,
        json_escape(config.test_domain.as_deref().unwrap_or_default()),
        json_escape(update_status),
        json_escape(&executable),
        profiles,
        proxies
    )
}

fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\n")
        .replace('\r', "\r")
}

const UI_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Rune</title>
  <style>
    :root { color-scheme: dark; font-family: Inter, ui-sans-serif, system-ui, sans-serif; background: #101318; color: #eef2f6; }
    * { box-sizing: border-box; }
    body { margin: 0; background: radial-gradient(circle at 20% 0%, #243248 0, #101318 42rem); min-height: 100vh; }
    main { max-width: 1180px; margin: 0 auto; padding: 34px 20px 60px; }
    header { display: flex; justify-content: space-between; gap: 20px; align-items: flex-end; margin-bottom: 30px; }
    h1 { margin: 0; letter-spacing: -0.04em; font-size: clamp(2rem, 5vw, 4rem); line-height: .96; }
    .eyebrow { color: #88a6ff; text-transform: uppercase; letter-spacing: .16em; font-size: .72rem; font-weight: 800; }
    .subtle { color: #9da8b7; font-size: .92rem; }
    .grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 18px; }
    .card { background: rgba(25, 30, 40, .88); border: 1px solid #2e394b; border-radius: 20px; padding: 20px; box-shadow: 0 16px 55px rgba(0,0,0,.2); }
    .card h2 { margin: 0 0 14px; font-size: 1.1rem; }
    .wide { grid-column: 1 / -1; }
    .items { display: grid; gap: 10px; }
    .item { border: 1px solid #303b4e; border-radius: 14px; padding: 14px; display: flex; gap: 12px; justify-content: space-between; align-items: center; }
    .item strong { display: block; font-size: 1rem; }
    .item code { color: #aab8cf; font-size: .78rem; word-break: break-all; }
    form { display: grid; gap: 10px; }
    label { color: #adb7c5; font-size: .78rem; font-weight: 700; }
    input, select { width: 100%; background: #111720; border: 1px solid #39475c; border-radius: 10px; color: #f0f4fa; padding: 11px 12px; margin-top: 5px; }
    button { border: 0; border-radius: 10px; padding: 10px 13px; font-weight: 800; cursor: pointer; color: #0c1118; background: #8eb0ff; }
    button.secondary { background: #29374b; color: #dce7ff; }
    .actions { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
    .status { min-height: 1.3em; margin: 14px 0 0; color: #9fdbb4; }
    .meta { border-top: 1px solid #2e394b; margin-top: 22px; padding-top: 16px; }
    @media (max-width: 720px) { header { display: block; } .grid { grid-template-columns: 1fr; } .wide { grid-column: auto; } }
  </style>
</head>
<body>
<main>
  <header>
    <div><div class="eyebrow">Process-scoped networking</div><h1>Rune</h1></div>
    <div class="subtle">Isolated profiles · local-only control panel</div>
  </header>
  <section class="grid">
    <div class="card wide"><h2>Connection test</h2>
      <form id="domain-form">
        <label>Domain<input id="test-domain" name="domain" placeholder="your-domain.example" required></label>
        <div class="actions"><button type="submit">Save test domain</button><button class="secondary" type="button" id="update-check">Check GitHub update</button></div>
      </form>
    </div>
    <div class="card wide"><h2>Account instances</h2><div id="profiles" class="items"></div></div>
    <div class="card"><h2>Add account instance</h2>
      <form id="profile-form">
        <label>ID<input name="id" placeholder="work" required pattern="[A-Za-z0-9_-]+"></label>
        <label>Display name<input name="name" placeholder="Work account" required></label>
        <label>Proxy binding<select id="profile-proxy" name="proxy_id"><option value="">Direct connection</option></select></label>
        <button type="submit">Create isolated profile</button>
      </form>
    </div>
    <div class="card"><h2>Add proxy profile</h2>
      <form id="proxy-form">
        <label>ID<input name="id" placeholder="de-vps" required pattern="[A-Za-z0-9_-]+"></label>
        <label>Display name<input name="name" placeholder="Germany VPS" required></label>
        <label>Mode<select name="kind"><option value="socks5">SOCKS5</option><option value="http">HTTP</option><option value="ssh-socks5">SSH dynamic SOCKS5</option><option value="cloudflare-tcp">Cloudflare Tunnel TCP</option><option value="direct">Direct</option></select></label>
        <label>Endpoint or Cloudflare hostname<input name="endpoint" placeholder="127.0.0.1:1080 or proxy.rune.ing"></label>
        <label>SSH target<input name="ssh_target" placeholder="user@server.example"></label>
        <label>SSH local port<input name="local_port" placeholder="10808"></label>
        <label>Cloudflare destination<input name="cloudflare_destination" placeholder="127.0.0.1:8444"></label>
        <label>Proxy username<input name="username" placeholder="optional"></label>
        <label>Proxy password<input type="password" name="password" placeholder="optional"></label>
        <button type="submit">Save proxy profile</button>
      </form>
    </div>
    <div class="card wide"><h2>Proxy profiles</h2><div id="proxies" class="items"></div></div>
  </section>
  <div id="status" class="status"></div>
  <div id="meta" class="meta subtle"></div>
</main>
<script>
const $ = selector => document.querySelector(selector);
const esc = value => String(value).replace(/[&<>"']/g, character => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[character]));
const post = async (url, form) => { const response = await fetch(url, {method:'POST', headers:{'Content-Type':'application/x-www-form-urlencoded'}, body:new URLSearchParams(new FormData(form))}); return response.json(); };
const notify = (message, good = true) => { $('#status').textContent = message; $('#status').style.color = good ? '#9fdbb4' : '#ff9c9c'; };
async function refresh() {
  const state = await (await fetch('/api/state')).json();
  $('#profile-proxy').innerHTML = '<option value="">Direct connection</option>' + state.proxies.map(p => '<option value="' + esc(p.id) + '">' + esc(p.name) + ' · ' + esc(p.kind) + '</option>').join('');
  $('#profiles').innerHTML = state.profiles.length ? state.profiles.map(p => '<div class="item"><div><strong>' + esc(p.name) + '</strong><code>' + esc(p.id) + ' · ' + esc(p.proxy_id || 'direct') + '<br>' + esc(p.user_data_dir) + '</code></div><div class="actions"><button data-launch="' + esc(p.id) + '">Launch</button></div></div>').join('') : '<div class="subtle">No profiles yet. Add one to create an isolated login environment.</div>';
  $('#proxies').innerHTML = state.proxies.length ? state.proxies.map(p => '<div class="item"><div><strong>' + esc(p.name) + '</strong><code>' + esc(p.id) + ' · ' + esc(p.kind) + ' · ' + esc(p.endpoint || p.ssh_target || 'local') + '</code></div><div class="actions"><button class="secondary" data-test="' + esc(p.id) + '">Test</button></div></div>').join('') : '<div class="subtle">No proxy profiles yet. Direct mode is available per account.</div>';
  $('#test-domain').value = state.test_domain || '';
  $('#meta').textContent = 'Config ' + state.config_path + ' · ' + state.update_status + ' · UI bound to 127.0.0.1';
  document.querySelectorAll('[data-launch]').forEach(button => button.onclick = async () => { const data = new URLSearchParams({profile_id:button.dataset.launch}); const r = await (await fetch('/api/launch', {method:'POST', headers:{'Content-Type':'application/x-www-form-urlencoded'}, body:data})).json(); notify(r.message, r.ok); });
  document.querySelectorAll('[data-test]').forEach(button => button.onclick = async () => { const data = new URLSearchParams({proxy_id:button.dataset.test, domain:$('#test-domain').value}); const r = await (await fetch('/api/test-proxy', {method:'POST', headers:{'Content-Type':'application/x-www-form-urlencoded'}, body:data})).json(); notify(r.message, r.ok); });
}
$('#domain-form').onsubmit = async event => { event.preventDefault(); const r = await post('/api/domain', event.target); notify(r.message, r.ok); if (r.ok) { await refresh(); } };
$('#update-check').onclick = async () => { const r = await (await fetch('/api/update', {method:'POST'})).json(); notify(r.message, r.ok); await refresh(); };
$('#profile-form').onsubmit = async event => { event.preventDefault(); const r = await post('/api/profile', event.target); notify(r.message, r.ok); if (r.ok) { event.target.reset(); await refresh(); } };
$('#proxy-form').onsubmit = async event => { event.preventDefault(); const r = await post('/api/proxy', event.target); notify(r.message, r.ok); if (r.ok) { event.target.reset(); await refresh(); } };
refresh().catch(error => notify(String(error), false));
</script>
</body>
</html>"#;
