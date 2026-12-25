// rune.exe is a windowed program; commands run from a terminal attach to it in main().
#![cfg_attr(windows, windows_subsystem = "windows")]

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

mod audio;
mod card;
mod cardview;
mod chatgpt;
mod chrome;
mod desktop;
mod flow;
mod float;
mod tray;
mod gateway;
mod pwsh;
mod sysproxy;
mod update_relay;

const APP_NAME: &str = "Rune";
const DEFAULT_UI_PORT: u16 = 8765;

/// Route set up by `activate`: the Cloudflare Tunnel hostname that publishes the Rune
/// proxy, and the proxy's address behind the tunnel. The access key is the password.
const KEY_ROUTE_HOST: &str = "proxy.rune.ing";
const KEY_ROUTE_DESTINATION: &str = "127.0.0.1:8444";
const KEY_PROXY_ID: &str = "rune-key";
const KEY_PROFILE_ID: &str = "main";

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
    /// false: start ChatGPT with its normal data folder. A single-account setup needs
    /// this so the sign-in callback reaches the same running app.
    isolated: bool,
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
    let args: Vec<String> = env::args().skip(1).collect();
    // A double-clicked .runecard file arrives as the only argument.
    let window = args.is_empty() || (args.len() == 1 && card::is_card_path(&args[0]));
    if !window {
        desktop::attach_parent_console();
    }
    if let Err(error) = run() {
        if window {
            desktop::show_error(&error);
        } else {
            eprintln!("error: {error}");
        }
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // Double-clicking rune.exe opens the Rune window.
        None => desktop::run(None),
        Some(path) if args.len() == 1 && card::is_card_path(path) => {
            desktop::run(Some(PathBuf::from(path)))
        }
        Some("activate") => activate_command(&args[1..]),
        Some("selftest") => selftest_command(),
        Some("help") | Some("--help") | Some("-h") => {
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
        Some("chatgpt") => chatgpt_command(&args[1..]),
        Some("powershell") => powershell_command(&args[1..]),
        Some("chrome") => chrome_command(&args[1..]),
        Some("doctor") => doctor_command(),
        Some("ui") => ui_command(&args[1..]),
        Some("card") => card::command(&args[1..]),
        Some(command) => Err(format!(
            "unknown command '{command}'. Use 'help' to see commands."
        )),
    }
}

fn print_usage() {
    println!(
        r#"{APP_NAME}

Run without a command to open the Rune window.

Commands:
  activate ACCESS-KEY
      Set up the Rune route from an access key and check it.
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
  chatgpt status
      Show the installed ChatGPT desktop app and the latest published version.
  chatgpt install | chatgpt update
      Install ChatGPT, or update it to the latest version. Try Microsoft Store,
      then the official MSIX directly, then the authenticated direct VPS relay.
  powershell status
      Show the PowerShell that Rune runs its scripts in.
  powershell install | powershell update
      Use an installed PowerShell 7.4 or newer; without one, download the official
      portable PowerShell 7 (LTS) into Rune's folder, or update Rune's copy.
  chrome status
      Show the installed Google Chrome and the latest stable version.
  chrome install | chrome update
      Install Chrome, or update it to the latest stable version, with Google's signed
      offline installer. Updating a Chrome installed for all users asks for permission.
  chrome download DIR
      Download the installer into DIR and check its signature, without running it.
  doctor
  ui [--port PORT]
      Advanced: a local web page for several profiles and custom routes.
  card pack --layers DIR --meta FILE [--view-only | --gift FILE | --key-file FILE] [--audio FILE]... --out FILE.runecard
  card audio FILE.runecard --audio FILE [--audio FILE]... --out NEW.runecard
  card info FILE.runecard
  card render FILE.runecard --out FILE.png [--yaw DEG] [--pitch DEG] [--time S] [--width PX]
      Build, inspect or preview a Rune flash card. Use --view-only to omit the key.
  selftest

The web page listens on 127.0.0.1 only. Each isolated profile receives its own
user-data-dir and CODEX_HOME. Proxy settings are scoped to the child process; on
Windows the browser's ChatGPT sign-in pages use the same route while ChatGPT runs.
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
                isolated: true,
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
    sysproxy::recover_stale();
    launch_profile(
        &config,
        profile_id,
        proxy_override.as_deref(),
        executable,
        dry_run,
        &|status| println!("{status}"),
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
        "$ErrorActionPreference='Stop'; $release=Invoke-RestMethod -TimeoutSec 30 -Headers @{'User-Agent'='Rune'} -Uri '",
    ) + &api_url
        + "'; $asset=$release.assets | Where-Object { $_.name -eq 'rune-windows-x64.zip' } | Select-Object -First 1; if ($asset) { [Console]::WriteLine($release.tag_name + '|' + $asset.browser_download_url) } else { [Console]::WriteLine($release.tag_name + '|') }";
    let output = pwsh::command()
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
    let output = pwsh::command()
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
    // Rune runs without administrator rights. Only when its folder is not writable does
    // the copy ask for approval through UAC; Rune itself restarts as the normal user.
    let script = r#"param([string]$Source, [string]$Target, [Parameter(ValueFromRemainingArguments = $true)][string[]]$Arguments)
Start-Sleep -Seconds 2
$SourceDirectory = Split-Path -Parent $Source
$TargetDirectory = Split-Path -Parent $Target
$BundledCloudflared = Join-Path $SourceDirectory 'cloudflared.exe'
$TargetCloudflared = Join-Path $TargetDirectory 'cloudflared.exe'
try {
  Copy-Item -LiteralPath $Source -Destination $Target -Force -ErrorAction Stop
  if (Test-Path -LiteralPath $BundledCloudflared) { Copy-Item -LiteralPath $BundledCloudflared -Destination $TargetCloudflared -Force -ErrorAction Stop }
} catch {
  $q = { param($value) "'" + ($value -replace "'", "''") + "'" }
  $copy = "Copy-Item -LiteralPath $(& $q $Source) -Destination $(& $q $Target) -Force; if (Test-Path -LiteralPath $(& $q $BundledCloudflared)) { Copy-Item -LiteralPath $(& $q $BundledCloudflared) -Destination $(& $q $TargetCloudflared) -Force }"
  $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($copy))
  try { Start-Process -FilePath powershell -Verb RunAs -Wait -ArgumentList "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $encoded" } catch { }
}
Remove-Item -LiteralPath $Source -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
if ($Arguments -and $Arguments.Count -gt 0) { Start-Process -FilePath $Target -ArgumentList $Arguments } else { Start-Process -FilePath $Target }
"#;
    fs::write(&script_path, script).map_err(|error| format!("write update helper: {error}"))?;
    pwsh::command()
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

fn chatgpt_command(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("status") => {
            match chatgpt::installed() {
                Some(app) => println!(
                    "Installed: ChatGPT {} ({})\n    {}",
                    app.version,
                    app.package,
                    app.executable.display()
                ),
                None => println!("Installed: no"),
            }
            match chatgpt::latest() {
                Ok(release) => println!(
                    "WinGet catalogue: {}\n    Store: {}\n    MSIX fallback: {}",
                    release.version, chatgpt::store_url(), release.url
                ),
                Err(error) => println!("Latest: unknown ({error})"),
            }
            Ok(())
        }
        Some("install") | Some("update") => {
            let path = config_path()?;
            let directory = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
            let message = ensure_latest_chatgpt(&load_config()?, &directory, &|status, fraction| {
                // Download progress rewrites one line; other steps get their own line.
                if fraction.is_some() {
                    print!("\r{status}    ");
                    let _ = std::io::stdout().flush();
                } else {
                    println!("{status}");
                }
            })?;
            println!();
            println!("{message}");
            Ok(())
        }
        _ => Err(String::from("use 'chatgpt status', 'chatgpt install' or 'chatgpt update'")),
    }
}

/// Opens the activated Rune route for a download. Returns `None` when no key is
/// activated or the route cannot be opened; the download then goes direct.
fn download_route(
    config: &AppConfig,
    report: Progress,
) -> Option<(ProxyRuntime, gateway::Gateway)> {
    if !key_activated(config) {
        return None;
    }
    let proxy = find_proxy(config, KEY_PROXY_ID).ok()?;
    report("正在连接线路…", None);
    let opened = prepare_proxy(proxy).and_then(|runtime| {
        let upstream = runtime
            .upstream
            .clone()
            .ok_or_else(|| String::from("the Rune route has no upstream"))?;
        let gateway = gateway::start(upstream, "DIRECT")?;
        Ok((runtime, gateway))
    });
    match opened {
        Ok(route) => Some(route),
        Err(error) => {
            report(&format!("线路暂时连不上（{error}），改为直接下载…"), None);
            None
        }
    }
}

/// Reports a step of a long task: what is happening and, for a download, how much of it
/// is done (0.0 to 1.0).
type Progress<'a> = &'a dyn Fn(&str, Option<f32>);

/// Installs ChatGPT when it is missing, or updates it when a newer version is published.
fn ensure_latest_chatgpt(
    config: &AppConfig,
    config_dir: &Path,
    report: Progress,
) -> Result<String, String> {
    if !cfg!(windows) {
        return Err(String::from("ChatGPT installs are available on Windows"));
    }
    if chatgpt_running() {
        return Err(String::from("ChatGPT 正在运行。请先完全退出它（也看看右下角的托盘），再更新。"));
    }
    let current = chatgpt::installed().map(|app| app.version);
    let before = current.as_deref();
    report("正在通过 Microsoft Store 下载并安装 ChatGPT…", None);
    let store = chatgpt::run_store(before.is_some());
    // Store can finish even if WinGet reports an error. Re-read the actual package.
    let after = chatgpt::installed().map(|app| app.version);
    let done = |version: &str| match before {
        Some(old) if old == version => format!("ChatGPT 已经是最新版本（{version}）。"),
        Some(_) => format!("ChatGPT 已更新到 {version}。"),
        None => format!("ChatGPT {version} 已安装好。"),
    };
    report("正在核对 ChatGPT 版本…", None);
    let release = chatgpt::latest();
    if let Some(version) = after.as_deref() {
        if chatgpt::reached_target(before, version, release.as_ref().ok()) {
            return Ok(done(version));
        }
    }
    let reason = store
        .err()
        .unwrap_or_else(|| String::from("商店未安装目标版本"));
    let release = release.map_err(|error| {
        format!("{reason}，无法核对备用安装包（{error}）。请在 Microsoft Store 中检查更新。")
    })?;
    if before.is_some_and(|old| !chatgpt::compare_versions(old, &release.version).is_lt()) {
        return Err("无法确认当前 ChatGPT 的安装状态，请重新检查。".into());
    }
    if chatgpt_running() {
        return Err(String::from("请先退出 ChatGPT，再更新。"));
    }
    report("商店未完成更新，正在直连 OpenAI 下载安装包…", None);
    let file = chatgpt::download(&release, &config_dir.join("downloads"), report, |file| {
        report("直连 OpenAI 失败，正在通过 CF 隧道验证密钥并获取直连地址…", None);
        update_relay::download(config, &release, file, report)
    })?;
    if chatgpt_running() {
        return Err(String::from("请先退出 ChatGPT，再更新。"));
    }
    report(&format!("正在校验并安装 ChatGPT {}…", release.version), None);
    chatgpt::install_package(&file, &release.sha256)?;
    let _ = fs::remove_file(&file);
    match chatgpt::installed() {
        Some(app) if chatgpt::reached_target(before, &app.version, Some(&release)) => {
            Ok(done(&app.version))
        }
        _ => Err(format!("未检测到 ChatGPT {} 或更高版本。请在 Microsoft Store 中检查更新。", release.version)),
    }
}

fn powershell_command(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("status") => {
            match pwsh::refresh() {
                Some(shell) => println!(
                    "PowerShell {} ({})\n    {}",
                    shell.version,
                    if shell.bundled { "Rune's copy" } else { "installed" },
                    shell.path.display()
                ),
                None => println!("PowerShell 7: none (7.4 or newer is used)"),
            }
            println!(
                "Windows PowerShell: {}",
                pwsh::windows_version().unwrap_or_else(|| String::from("not found"))
            );
            match pwsh::latest(None) {
                Ok(version) => println!("Latest LTS: {version}"),
                Err(error) => println!("Latest LTS: unknown ({error})"),
            }
            Ok(())
        }
        Some("install") | Some("update") => {
            let shell = ensure_powershell(&load_config()?, &|status, fraction| {
                if fraction.is_some() {
                    print!("\r{status}    ");
                    let _ = std::io::stdout().flush();
                } else {
                    println!("{status}");
                }
            })?;
            println!();
            println!(
                "PowerShell {}（{}）：{}",
                shell.version,
                if shell.bundled { "Rune 自带" } else { "系统已安装" },
                shell.path.display()
            );
            Ok(())
        }
        _ => Err(String::from(
            "use 'powershell status', 'powershell install' or 'powershell update'",
        )),
    }
}

/// Makes sure Rune's scripts run in PowerShell 7. An installed PowerShell 7.4 or newer is
/// used as it is; otherwise Rune downloads the latest LTS into its own folder, or updates
/// its copy, through the Rune route when a key is activated. Until it is ready, and when
/// this fails, scripts keep running in Windows PowerShell 5.1 (or Rune's older copy).
fn ensure_powershell(config: &AppConfig, report: Progress) -> Result<pwsh::Shell, String> {
    if !cfg!(windows) {
        return Err(String::from("PowerShell 7 is set up on Windows"));
    }
    report("正在查找 PowerShell 7…", None);
    let current = pwsh::refresh();
    if let Some(shell) = current.as_ref().filter(|shell| !shell.bundled) {
        return Ok(shell.clone());
    }
    report("正在检查 PowerShell 7 的最新版本…", None);
    // The version list is small and usually reachable directly; the route is opened only
    // when it is not, or for the download itself.
    let mut route = None;
    let latest = match pwsh::latest(None) {
        Ok(version) => version,
        Err(direct_error) => {
            route = download_route(config, report);
            let proxy = route.as_ref().map(|(_, gateway)| gateway.proxy_url());
            match (pwsh::latest(proxy.as_deref()), current.clone()) {
                (Ok(version), _) => version,
                (Err(_), Some(shell)) => return Ok(shell),
                (Err(error), None) if route.is_some() => return Err(error),
                (Err(_), None) => return Err(direct_error),
            }
        }
    };
    if let Some(shell) = current.filter(|shell| !pwsh::needs_download(Some(shell), &latest)) {
        return Ok(shell);
    }
    if route.is_none() {
        route = download_route(config, report);
    }
    let proxy = route.as_ref().map(|(_, gateway)| gateway.proxy_url());
    let installed = pwsh::install(&latest, proxy.as_deref(), report);
    drop(route);
    installed
}

fn chrome_command(args: &[String]) -> Result<(), String> {
    let print = |status: &str, fraction: Option<f32>| {
        if fraction.is_some() {
            print!("\r{status}    ");
            let _ = std::io::stdout().flush();
        } else {
            println!("{status}");
        }
    };
    match args.first().map(String::as_str) {
        None | Some("status") => {
            match chrome::installed() {
                Some(app) => {
                    println!(
                        "Chrome {} ({})",
                        app.version,
                        if app.system { "all users" } else { "this user" }
                    );
                    if let Some(pending) = &app.pending {
                        println!("    {pending} is ready and takes over when Chrome restarts");
                    }
                    println!("    {}", app.executable.display());
                }
                None => println!("Chrome: not installed"),
            }
            match chrome::latest(None) {
                Ok(version) => println!("Latest stable: {version}"),
                Err(error) => println!("Latest stable: unknown ({error})"),
            }
            Ok(())
        }
        Some("install") | Some("update") => {
            let path = config_path()?;
            let config_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let (message, _) = ensure_chrome(&load_config()?, &config_dir, &print)?;
            println!();
            println!("{message}");
            Ok(())
        }
        Some("download") => {
            let directory = args
                .get(1)
                .map(PathBuf::from)
                .ok_or_else(|| String::from("use 'chrome download DIR'"))?;
            let config = load_config()?;
            let system = chrome::installed().is_some_and(|app| app.system);
            let (latest, route) = chrome_latest(&config, &print)?;
            let route = route.or_else(|| download_route(&config, &print));
            let proxy = route.as_ref().map(|(_, gateway)| gateway.proxy_url());
            let file = chrome::download(&latest, system, proxy.as_deref(), &directory, &print)?;
            drop(route);
            let signer = chrome::verify(&file)?;
            println!();
            println!("{}\n    signed by {signer}", file.display());
            Ok(())
        }
        _ => Err(String::from(
            "use 'chrome status', 'chrome install', 'chrome update' or 'chrome download DIR'",
        )),
    }
}

/// The latest stable Chrome: asked directly, and through the Rune route when that fails.
/// Returns the route when it was opened, so a download can reuse it.
fn chrome_latest(
    config: &AppConfig,
    report: Progress,
) -> Result<(String, Option<(ProxyRuntime, gateway::Gateway)>), String> {
    match chrome::latest(None) {
        Ok(version) => Ok((version, None)),
        Err(direct_error) => {
            let route = download_route(config, report);
            let proxy = route.as_ref().map(|(_, gateway)| gateway.proxy_url());
            match chrome::latest(proxy.as_deref()) {
                Ok(version) => Ok((version, route)),
                Err(error) if route.is_some() => Err(error),
                Err(_) => Err(direct_error),
            }
        }
    }
}

/// Installs Google Chrome when it is missing, or updates it when Google has published a
/// newer stable version than the one Chrome runs after its next restart. The installer
/// downloads through the Rune route when a key is activated.
/// Returns what happened and the latest stable version.
fn ensure_chrome(
    config: &AppConfig,
    config_dir: &Path,
    report: Progress,
) -> Result<(String, String), String> {
    if !cfg!(windows) {
        return Err(String::from("Chrome installs are available on Windows"));
    }
    report("正在检查 Chrome 的最新版本…", None);
    let current = chrome::installed();
    let (latest, route) = chrome_latest(config, report)?;
    if let Some(app) = current.as_ref().filter(|app| !chrome::needs_update(app, &latest)) {
        let message = match &app.pending {
            Some(pending) => format!("Chrome {pending} 已经下载好，重启 Chrome 后生效。"),
            None => format!("Chrome 已经是最新版本（{}）。", app.version),
        };
        return Ok((message, latest));
    }
    let system = current.as_ref().is_some_and(|app| app.system);
    let route = route.or_else(|| download_route(config, report));
    let proxy = route.as_ref().map(|(_, gateway)| gateway.proxy_url());
    let file = chrome::download(&latest, system, proxy.as_deref(), &config_dir.join("downloads"), report)?;
    drop(route);
    report(
        if system {
            "正在更新 Chrome。Windows 会询问是否允许，请点「是」…"
        } else if current.is_some() {
            "正在更新 Chrome…"
        } else {
            "正在安装 Chrome，需要一两分钟…"
        },
        None,
    );
    chrome::run_installer(&file, system)?;
    let _ = fs::remove_file(&file);
    match chrome::installed() {
        Some(app) if chrome::needs_update(&app, &latest) => Err(format!(
            "Chrome 安装程序结束了，但版本还是 {}。请再试一次。",
            app.current()
        )),
        Some(app) => {
            let message = match (&app.pending, &current) {
                (Some(pending), _) => format!("Chrome {pending} 已就绪，重启 Chrome 后生效。"),
                (None, Some(_)) => format!("Chrome 已更新到 {}。", app.version),
                (None, None) => format!("Chrome {} 已安装好。", app.version),
            };
            Ok((message, latest))
        }
        None => Err(String::from("安装程序完成了，但没有找到 Chrome。")),
    }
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
    match pwsh::selected() {
        Some(shell) => println!(
            "PowerShell: {}{} ({})",
            shell.version,
            if shell.bundled { ", Rune's copy" } else { "" },
            shell.path.display()
        ),
        None => println!(
            "PowerShell: Windows PowerShell {} (no PowerShell 7.4+; run 'powershell install')",
            pwsh::windows_version().unwrap_or_default()
        ),
    }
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
    let address = format!("http://127.0.0.1:{port}/");
    if TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(300),
    )
    .is_ok()
    {
        println!("{APP_NAME} is already running: {address}");
        open_browser(&address);
        return Ok(());
    }
    sysproxy::recover_stale();
    maybe_auto_update(&config);
    let state = Arc::new(ServerState {
        config: Mutex::new(config),
        config_path: config_path()?,
        update_status: Mutex::new(String::from("Checking GitHub releases...")),
        launch: Mutex::new(LaunchState::default()),
        app: Mutex::new(AppState::default()),
    });
    spawn_update_check(&state);
    spawn_app_scan(&state);
    println!("{APP_NAME} UI: {address}");
    println!("Rune 正在运行。使用 ChatGPT 期间请不要关闭这个窗口。");
    open_browser(&address);
    serve_ui(state, port)
}

fn launch_profile(
    config: &AppConfig,
    profile_id: &str,
    proxy_override: Option<&str>,
    executable_override: Option<PathBuf>,
    dry_run: bool,
    report: &dyn Fn(&str),
) -> Result<(), String> {
    let profile = config
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| format!("profile '{profile_id}' does not exist"))?;
    if !profile.enabled {
        return Err(format!("profile '{profile_id}' is disabled"));
    }
    if profile.isolated {
        fs::create_dir_all(&profile.user_data_dir)
            .map_err(|error| format!("create user data directory: {error}"))?;
        fs::create_dir_all(&profile.codex_home)
            .map_err(|error| format!("create CODEX_HOME directory: {error}"))?;
    } else if !dry_run && chatgpt_running() {
        return Err(String::from(
            "ChatGPT 已经在运行（也可能缩在右下角的托盘里）。请先完全退出它，再从 Rune 启动，这样它才会走 Rune 的线路。",
        ));
    }
    // A pinned path goes stale when an update moves the app to a new package folder.
    let executable = executable_override
        .or_else(|| config.chatgpt_executable.clone().filter(|path| path.is_file()))
        .or_else(discover_chatgpt)
        .ok_or_else(|| {
            String::from("没有找到官方 ChatGPT 桌面版。请先点「安装 ChatGPT」（命令行：rune chatgpt install），或用 --executable 指定 ChatGPT.exe。")
        })?;

    let proxy_id = proxy_override.or(profile.proxy_id.as_deref());
    let proxy = proxy_id.map(|id| find_proxy(config, id)).transpose()?;
    let mut command = Command::new(&executable);
    if profile.isolated {
        command
            .arg(format!("--user-data-dir={}", profile.user_data_dir.display()))
            .env("CODEX_HOME", &profile.codex_home)
            .env("CODEX_ELECTRON_USER_DATA_PATH", &profile.user_data_dir);
    }
    command.stdin(Stdio::null());

    // Released in reverse order when this function returns: browser setting first,
    // then the local gateway, then the tunnel.
    let mut _runtime = None;
    let mut _gateway = None;
    let mut _browser_route = None;
    let mut browser_note = None;
    if let Some(proxy) = proxy {
        report("正在连接线路…");
        let runtime = prepare_proxy(proxy)?;
        if let Some(upstream) = runtime.upstream.clone() {
            gateway::open(&upstream, "chatgpt.com", 443).map_err(|error| route_error(&error))?;
            let gateway = gateway::start(upstream, &sysproxy::fallback_rule())?;
            let endpoint = gateway.proxy_url();
            command.arg(format!("--proxy-server={endpoint}"));
            command.arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");
            command
                .env("HTTP_PROXY", &endpoint)
                .env("HTTPS_PROXY", &endpoint)
                .env("ALL_PROXY", &endpoint)
                .env("NO_PROXY", &proxy.no_proxy);
            if !dry_run {
                match sysproxy::apply(&gateway.pac_url()) {
                    Ok(sysproxy::Applied::Routed(guard)) => _browser_route = Some(guard),
                    Ok(sysproxy::Applied::Skipped(reason)) => browser_note = Some(reason),
                    Err(error) => browser_note = Some(format!("浏览器登录页没有接入线路：{error}")),
                }
            }
            _gateway = Some(gateway);
        }
        _runtime = Some(runtime);
    }

    println!("Launching profile '{profile_id}'");
    println!("Command: {}", command_line_preview(&command));
    if dry_run {
        return Ok(());
    }
    report("正在启动 ChatGPT…");
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 ChatGPT 失败：{error}"))?;
    let started = match (&_gateway, &browser_note) {
        (None, _) => String::from("ChatGPT 已启动（直连，没有使用线路）。"),
        (Some(_), None) if cfg!(windows) => String::from(
            "ChatGPT 已启动，正在走 Rune 线路。登录时打开的浏览器页面也会走这条线路。",
        ),
        (Some(_), None) => String::from("ChatGPT 已启动，正在走 Rune 线路。"),
        (Some(_), Some(note)) => format!("ChatGPT 已启动，正在走 Rune 线路。注意：{note}"),
    };
    report(&started);
    let status = child
        .wait()
        .map_err(|error| format!("wait for ChatGPT: {error}"))?;
    println!("ChatGPT exited with {status}.");
    Ok(())
}

fn route_error(error: &gateway::OpenError) -> String {
    match error.kind {
        gateway::OpenErrorKind::AuthRejected => String::from(
            "线路拒绝了这个密钥：它可能输错了，或已经停用。",
        ),
        gateway::OpenErrorKind::Unreachable => {
            format!("连不上 Rune 线路，请检查网络后重试（{}）", error.message)
        }
        gateway::OpenErrorKind::Refused => {
            format!("线路已连上，但打不开 chatgpt.com（{}）", error.message)
        }
    }
}

/// Every message launch_profile reports once ChatGPT has started begins with this.
const LAUNCHED: &str = "ChatGPT 已启动";

/// Ends ChatGPT and waits until it is really gone. taskkill returns before Windows has
/// torn the processes down, so a check straight after it can still see them; ChatGPT's
/// helpers can also take a moment, so it is asked again every few seconds.
fn close_chatgpt() -> Result<(), String> {
    if !cfg!(windows) {
        return Err(String::from("only available on Windows"));
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut asked = None::<Instant>;
    loop {
        if asked.map_or(true, |at| at.elapsed() >= Duration::from_secs(3)) {
            background_command("taskkill")
                .args(["/IM", "ChatGPT.exe", "/T", "/F"])
                .output()
                .map_err(|error| format!("关闭 ChatGPT 失败：{error}"))?;
            asked = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(400));
        if !chatgpt_running() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(String::from("ChatGPT 没有完全退出。请在右下角托盘里退出它。"));
        }
    }
}

fn chatgpt_running() -> bool {
    if !cfg!(windows) {
        return false;
    }
    background_command("tasklist")
        .args(["/FI", "IMAGENAME eq ChatGPT.exe", "/NH"])
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .to_ascii_lowercase()
                .contains("chatgpt.exe")
        })
        .unwrap_or(false)
}

/// A prepared route: where the local gateway sends connections, and the tunnel process
/// (SSH or cloudflared) that has to stay up meanwhile.
struct ProxyRuntime {
    upstream: Option<gateway::Upstream>,
    tunnel: Option<Child>,
}

impl Drop for ProxyRuntime {
    fn drop(&mut self) {
        if let Some(tunnel) = self.tunnel.as_mut() {
            let _ = tunnel.kill();
            let _ = tunnel.wait();
        }
    }
}

fn free_local_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .unwrap_or(18084)
}

fn route_credentials(proxy: &ProxyProfile) -> Option<(String, String)> {
    match (&proxy.proxy_username, &proxy.proxy_password) {
        (Some(username), Some(password)) => Some((username.clone(), password.clone())),
        _ => {
            // Credentials written into the endpoint itself: scheme://user:password@host:port
            let rest = proxy.endpoint.split_once("://").map(|(_, rest)| rest)?;
            let (userinfo, _) = rest.split('/').next()?.rsplit_once('@')?;
            let (username, password) = userinfo.split_once(':')?;
            Some((String::from(username), String::from(password)))
        }
    }
}

fn prepare_proxy(proxy: &ProxyProfile) -> Result<ProxyRuntime, String> {
    let credentials = route_credentials(proxy);
    match proxy.kind {
        ProxyKind::Direct => Ok(ProxyRuntime {
            upstream: None,
            tunnel: None,
        }),
        ProxyKind::Http => Ok(ProxyRuntime {
            upstream: Some(gateway::Upstream::Http {
                address: endpoint_host_port(&normalized_proxy_endpoint(proxy)?)?,
                credentials,
            }),
            tunnel: None,
        }),
        ProxyKind::Socks5 => Ok(ProxyRuntime {
            upstream: Some(gateway::Upstream::Socks5 {
                address: endpoint_host_port(&normalized_proxy_endpoint(proxy)?)?,
                credentials,
            }),
            tunnel: None,
        }),
        ProxyKind::SshSocks5 => {
            let target = proxy
                .ssh_target
                .as_deref()
                .ok_or_else(|| String::from("ssh-socks5 proxy has no ssh target"))?;
            let port = proxy.ssh_local_port.unwrap_or(10808);
            let mut ssh = background_command("ssh");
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
            let runtime = ProxyRuntime {
                upstream: Some(gateway::Upstream::Socks5 {
                    address: format!("127.0.0.1:{port}"),
                    credentials: None,
                }),
                tunnel: Some(
                    ssh.spawn()
                        .map_err(|error| format!("start ssh tunnel: {error}"))?,
                ),
            };
            if !wait_for_tcp("127.0.0.1", port, Duration::from_secs(5)) {
                return Err(format!(
                    "SSH tunnel did not open 127.0.0.1:{port} within 5 seconds"
                ));
            }
            Ok(runtime)
        }
        ProxyKind::CloudflareTcp => {
            let hostname = normalize_domain(&proxy.endpoint)?;
            let destination = proxy
                .cloudflare_destination
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(KEY_ROUTE_DESTINATION);
            let destination = endpoint_host_port(destination)?;
            let port = proxy.ssh_local_port.unwrap_or_else(free_local_port);
            let mut cloudflared = background_command(cloudflared_executable());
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
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let runtime = ProxyRuntime {
                upstream: Some(gateway::Upstream::Http {
                    address: format!("127.0.0.1:{port}"),
                    credentials,
                }),
                tunnel: Some(cloudflared.spawn().map_err(|error| {
                    format!("start Cloudflare TCP bridge (cloudflared): {error}")
                })?),
            };
            if !wait_for_tcp("127.0.0.1", port, Duration::from_secs(10)) {
                return Err(format!(
                    "Cloudflare TCP bridge did not open 127.0.0.1:{port} within 10 seconds"
                ));
            }
            Ok(runtime)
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
    let domain = match domain {
        Some(domain) => normalize_domain(domain)?,
        None => String::from("chatgpt.com"),
    };
    let runtime = prepare_proxy(proxy)?;
    match &runtime.upstream {
        None => {
            open_socket(&format!("{domain}:443"), Duration::from_secs(8))?;
            Ok(format!("direct TCP connection to {domain}:443 succeeded"))
        }
        Some(upstream) => gateway::open(upstream, &domain, 443)
            .map(|_| format!("{} route connected to {domain}:443", proxy.kind.as_str()))
            .map_err(|error| error.message),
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

/// Splits an access key such as `ABC-XXXX-XXXX-XXXX-XXXX` into the route's user name
/// (first two groups) and password (the whole key).
fn parse_access_key(raw: &str) -> Result<(String, String), String> {
    let key: String = raw
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| match character {
            '—' | '–' | '－' | '‐' | '_' => '-',
            other => other.to_ascii_uppercase(),
        })
        .collect();
    let parts: Vec<&str> = key.split('-').collect();
    let valid = parts.len() == 5
        && (2..=8).contains(&parts[0].len())
        && parts.iter().all(|part| part.chars().all(|c| c.is_ascii_alphanumeric()))
        && parts[1..].iter().all(|part| part.len() == 4);
    if !valid {
        return Err(String::from(
            "密钥格式不对。它由 5 段组成，像 ABC-XXXX-XXXX-XXXX-XXXX 这样。",
        ));
    }
    Ok((format!("{}-{}", parts[0], parts[1]), key))
}

fn key_activated(config: &AppConfig) -> bool {
    config
        .proxies
        .iter()
        .any(|proxy| proxy.id == KEY_PROXY_ID && proxy.proxy_password.is_some())
        && config
            .profiles
            .iter()
            .any(|profile| profile.id == KEY_PROFILE_ID)
}

/// The access key the Rune route uses now, if one is activated.
fn active_key(config: &AppConfig) -> Option<&str> {
    config
        .proxies
        .iter()
        .find(|proxy| proxy.id == KEY_PROXY_ID)
        .and_then(|proxy| proxy.proxy_password.as_deref())
}

/// Checks the key against the Rune route and returns a config that uses it.
fn activate_key(config: &AppConfig, config_dir: &Path, raw_key: &str) -> Result<AppConfig, String> {
    let (username, key) = parse_access_key(raw_key)?;
    let proxy = ProxyProfile {
        id: String::from(KEY_PROXY_ID),
        name: String::from("Rune route"),
        kind: ProxyKind::CloudflareTcp,
        endpoint: String::from(KEY_ROUTE_HOST),
        ssh_target: None,
        ssh_local_port: None,
        cloudflare_destination: Some(String::from(KEY_ROUTE_DESTINATION)),
        proxy_username: Some(username),
        proxy_password: Some(key),
        identity_file: None,
        no_proxy: String::from("127.0.0.1,localhost"),
    };
    let runtime = prepare_proxy(&proxy)
        .map_err(|error| format!("连不上 Rune 线路，请检查网络后重试（{error}）"))?;
    let upstream = runtime
        .upstream
        .clone()
        .ok_or_else(|| String::from("the Rune route has no upstream"))?;
    gateway::open(&upstream, "chatgpt.com", 443).map_err(|error| match error.kind {
        gateway::OpenErrorKind::AuthRejected => {
            String::from("这个密钥无效或已经停用。请检查有没有输错。")
        }
        _ => route_error(&error),
    })?;
    drop(runtime);

    let mut config = config.clone();
    config.proxies.retain(|existing| existing.id != KEY_PROXY_ID);
    config.proxies.push(proxy);
    config.profiles.retain(|existing| existing.id != KEY_PROFILE_ID);
    let root = config_dir.join("profiles").join(KEY_PROFILE_ID);
    config.profiles.push(AccountProfile {
        id: String::from(KEY_PROFILE_ID),
        name: String::from("ChatGPT"),
        user_data_dir: root.join("user-data"),
        codex_home: root.join("codex-home"),
        proxy_id: Some(String::from(KEY_PROXY_ID)),
        enabled: true,
        created_at: now_string(),
        isolated: false,
    });
    Ok(config)
}

fn activate_command(args: &[String]) -> Result<(), String> {
    let key = args
        .first()
        .ok_or_else(|| String::from("activate requires the access key"))?;
    let path = config_path()?;
    let directory = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    println!("Checking the key through {KEY_ROUTE_HOST}...");
    let config = activate_key(&load_config()?, &directory, key)?;
    save_config(&path, &config)?;
    println!("激活成功。打开 Rune 点「启动 ChatGPT」，或运行 rune launch {KEY_PROFILE_ID}。");
    Ok(())
}

/// Checks the local gateway and, on Windows, the browser setting round trip.
fn selftest_command() -> Result<(), String> {
    let mut failures = 0;
    let mut check = |name: &str, result: Result<String, String>| match result {
        Ok(detail) => println!("PASS {name}: {detail}"),
        Err(error) => {
            failures += 1;
            println!("FAIL {name}: {error}");
        }
    };
    let exchange = |address: &str, request: &str| -> Result<String, String> {
        let mut stream = open_socket(address, Duration::from_secs(20))?;
        stream
            .write_all(request.as_bytes())
            .map_err(|error| format!("write: {error}"))?;
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        Ok(String::from_utf8_lossy(&answer).into_owned())
    };
    let gateway = gateway::start(gateway::Upstream::Direct, "DIRECT")?;
    let address = format!("127.0.0.1:{}", gateway.port);
    check(
        "pac",
        exchange(&address, "GET /rune.pac HTTP/1.1\r\nHost: localhost\r\n\r\n").and_then(|pac| {
            if pac.contains("\"chatgpt.com\"")
                && pac.contains(&format!("PROXY 127.0.0.1:{}", gateway.port))
            {
                Ok(String::from("served"))
            } else {
                Err(format!("unexpected PAC: {}", pac.lines().next().unwrap_or_default()))
            }
        }),
    );
    check(
        "http-connect",
        open_socket(&address, Duration::from_secs(20)).and_then(|mut stream| {
            stream
                .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
                .map_err(|error| format!("write: {error}"))?;
            let mut reply = [0_u8; 64];
            let length = stream.read(&mut reply).map_err(|error| format!("read: {error}"))?;
            let line = String::from_utf8_lossy(&reply[..length]).into_owned();
            if line.contains(" 200 ") {
                Ok(String::from("tunnel opened"))
            } else {
                Err(line)
            }
        }),
    );
    check(
        "plain-http",
        exchange(&address, "GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n").and_then(
            |answer| {
                let line = answer.lines().next().unwrap_or_default().to_string();
                if line.starts_with("HTTP/1.") { Ok(line) } else { Err(line) }
            },
        ),
    );
    check(
        "socks5",
        gateway::open(
            &gateway::Upstream::Socks5 {
                address: address.clone(),
                credentials: None,
            },
            "example.com",
            80,
        )
        .map_err(|error| error.message)
        .and_then(|mut stream| {
            stream
                .write_all(b"GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n")
                .map_err(|error| format!("write: {error}"))?;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer);
            let line = String::from_utf8_lossy(&answer).lines().next().unwrap_or_default().to_string();
            if line.starts_with("HTTP/1.") { Ok(line) } else { Err(line) }
        }),
    );
    if cfg!(windows) {
        check(
            "browser-pac",
            (|| {
                let before = sysproxy::read()?;
                match sysproxy::apply(&gateway.pac_url())? {
                    sysproxy::Applied::Routed(guard) => {
                        let during = sysproxy::read()?;
                        if during.auto_config_url != gateway.pac_url() {
                            return Err(format!("PAC URL is '{}'", during.auto_config_url));
                        }
                        drop(guard);
                        let after = sysproxy::read()?;
                        if after.auto_config_url != before.auto_config_url {
                            return Err(format!("not restored: '{}'", after.auto_config_url));
                        }
                        Ok(String::from("set while running and restored afterwards"))
                    }
                    sysproxy::Applied::Skipped(reason) => Ok(format!("skipped: {reason}")),
                }
            })(),
        );
    }
    if failures > 0 {
        Err(format!("{failures} self-test check(s) failed"))
    } else {
        Ok(())
    }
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
        out.push_str(&format!("isolated={}\n", profile.isolated));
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
                    isolated: optional_value(values, "isolated")
                        .map(|value| value != "false")
                        .unwrap_or(true),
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
    if !cfg!(windows) {
        return None;
    }
    if let Some(app) = chatgpt::installed() {
        return Some(app.executable);
    }
    // Installer builds outside the Microsoft Store.
    for base in [env::var_os("LOCALAPPDATA"), env::var_os("ProgramFiles")]
        .into_iter()
        .flatten()
    {
        for relative in [
            r"Programs\ChatGPT\ChatGPT.exe",
            r"ChatGPT\ChatGPT.exe",
            r"OpenAI\ChatGPT\ChatGPT.exe",
        ] {
            let candidate = PathBuf::from(&base).join(relative);
            if candidate.is_file() {
                return Some(candidate);
            }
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

/// A helper process (PowerShell, curl, cloudflared, …). On Windows it gets no console
/// window of its own, so nothing flashes on screen when the windowed app runs it.
pub(crate) fn background_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Windows PowerShell 5.1, hidden: the fallback until PowerShell 7 is ready (see
/// `pwsh::command`, which every script uses). A PSModulePath inherited from a PowerShell 7
/// terminal points 5.1 at Core-only modules, and then even Get-FileHash is "not
/// recognized"; without the variable 5.1 builds its own default.
pub(crate) fn windows_powershell() -> Command {
    let mut command = background_command("powershell");
    command.env_remove("PSModulePath");
    command
}

/// Starts every PowerShell script: output and errors in UTF-8, not the
/// console code page, so Rust can read Chinese messages.
pub(crate) const POWERSHELL_PRELUDE: &str =
    "[Console]::OutputEncoding = [Text.Encoding]::UTF8; $OutputEncoding = [Text.Encoding]::UTF8";

fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        let _ = background_command("cmd").args(["/C", "start", "", url]).spawn();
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
    launch: Mutex<LaunchState>,
    app: Mutex<AppState>,
}

#[derive(Default)]
struct LaunchState {
    running: bool,
    ok: bool,
    status: String,
}

/// The ChatGPT desktop app as the home page shows it.
#[derive(Default)]
struct AppState {
    checked: bool,
    installed: Option<String>,
    latest: Option<String>,
    busy: bool,
    ok: bool,
    status: String,
}

fn scan_app(state: &ServerState) {
    let installed = chatgpt::installed().map(|app| app.version);
    let latest = chatgpt::latest();
    if let Err(error) = &latest {
        eprintln!("ChatGPT version check skipped: {error}");
    }
    if let Ok(mut app) = state.app.lock() {
        app.checked = true;
        app.installed = installed;
        app.latest = latest.ok().map(|release| release.version);
    }
}

fn spawn_app_scan(state: &Arc<ServerState>) {
    let state = Arc::clone(state);
    thread::spawn(move || scan_app(&state));
}

fn app_json(app: &AppState) -> String {
    let optional = |value: &Option<String>| {
        value
            .as_deref()
            .map(|value| format!("\"{}\"", json_escape(value)))
            .unwrap_or_else(|| String::from("null"))
    };
    format!(
        r#"{{"checked":{},"installed":{},"latest":{},"busy":{},"ok":{},"status":"{}"}}"#,
        app.checked,
        optional(&app.installed),
        optional(&app.latest),
        app.busy,
        app.ok,
        json_escape(&app.status)
    )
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
        ("GET", "/") => write_response(&mut stream, 200, "text/html; charset=utf-8", HOME_HTML),
        ("GET", "/advanced") => {
            write_response(&mut stream, 200, "text/html; charset=utf-8", UI_HTML)
        }
        ("GET", "/api/home") => {
            let activated = state
                .config
                .lock()
                .map(|config| key_activated(&config))
                .unwrap_or(false);
            let (running, ok, status) = state
                .launch
                .lock()
                .map(|launch| (launch.running, launch.ok, launch.status.clone()))
                .unwrap_or_default();
            let update = state
                .update_status
                .lock()
                .map(|status| status.clone())
                .unwrap_or_default();
            let app = state
                .app
                .lock()
                .map(|app| app_json(&app))
                .unwrap_or_else(|_| String::from("null"));
            let json = format!(
                r#"{{"activated":{activated},"running":{running},"ok":{ok},"status":"{}","version":"{}","update":"{}","app":{app}}}"#,
                json_escape(&status),
                env!("CARGO_PKG_VERSION"),
                json_escape(&update)
            );
            write_response(&mut stream, 200, "application/json; charset=utf-8", &json)
        }
        ("POST", "/api/chatgpt") => {
            {
                // Lock order: launch, then app (the launch handler uses the same order).
                let launch = state
                    .launch
                    .lock()
                    .map_err(|_| String::from("launch lock poisoned"))?;
                if launch.running {
                    return api_result(
                        &mut stream,
                        Err(String::from("ChatGPT 正在通过 Rune 运行。请先退出 ChatGPT，再安装或更新。")),
                    );
                }
                let mut app = state
                    .app
                    .lock()
                    .map_err(|_| String::from("app lock poisoned"))?;
                if app.busy {
                    return api_result(&mut stream, Err(String::from("正在安装或更新 ChatGPT，请稍等。")));
                }
                app.busy = true;
                app.ok = true;
                app.status = String::from("正在检查 ChatGPT 的最新版本…");
            }
            let worker = Arc::clone(&state);
            thread::spawn(move || {
                let set = |status: &str, ok: bool, busy: bool| {
                    if let Ok(mut app) = worker.app.lock() {
                        app.status = String::from(status);
                        app.ok = ok;
                        app.busy = busy;
                    }
                };
                let config = worker.config.lock().ok().map(|config| config.clone());
                let directory = worker
                    .config_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                let result = match config {
                    Some(config) => ensure_latest_chatgpt(&config, &directory, &|status, _| {
                        set(status, true, true)
                    }),
                    None => Err(String::from("config lock poisoned")),
                };
                // Rescan before clearing `busy` so the page never shows a stale version.
                scan_app(&worker);
                match result {
                    Ok(message) => set(&message, true, false),
                    Err(error) => {
                        eprintln!("ChatGPT install error: {error}");
                        set(&error, false, false);
                    }
                }
            });
            api_result(&mut stream, Ok(String::from("install request accepted")))
        }
        ("POST", "/api/chatgpt-store") => {
            open_browser(&chatgpt::store_url());
            api_result(
                &mut stream,
                Ok(String::from("已打开 Microsoft Store 里的 ChatGPT 页面。")),
            )
        }
        ("POST", "/api/activate") => {
            let fields = parse_form(&body);
            let key = fields.get("key").cloned().unwrap_or_default();
            let result = state
                .config
                .lock()
                .map(|config| config.clone())
                .map_err(|_| String::from("config lock poisoned"))
                .and_then(|current| {
                    let directory = state
                        .config_path
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .to_path_buf();
                    let updated = activate_key(&current, &directory, &key)?;
                    save_config(&state.config_path, &updated)?;
                    if let Ok(mut config) = state.config.lock() {
                        *config = updated;
                    }
                    Ok(String::from("激活成功，线路已经可以使用。"))
                });
            api_result(&mut stream, result)
        }
        ("POST", "/api/close-chatgpt") => {
            let result = close_chatgpt()
                .map(|()| String::from("已关闭正在运行的 ChatGPT，现在可以从 Rune 启动了。"));
            api_result(&mut stream, result)
        }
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
            {
                let mut launch = state
                    .launch
                    .lock()
                    .map_err(|_| String::from("launch lock poisoned"))?;
                if launch.running {
                    return api_result(
                        &mut stream,
                        Err(String::from("ChatGPT 已经通过 Rune 在运行了。")),
                    );
                }
                if state.app.lock().map(|app| app.busy).unwrap_or(false) {
                    return api_result(
                        &mut stream,
                        Err(String::from("正在安装或更新 ChatGPT，完成后再启动。")),
                    );
                }
                *launch = LaunchState {
                    running: true,
                    ok: true,
                    status: String::from("正在准备…"),
                };
            }
            let state_for_launch = Arc::clone(&state);
            thread::spawn(move || {
                let set = |status: &str, ok: bool, running: bool| {
                    if let Ok(mut launch) = state_for_launch.launch.lock() {
                        *launch = LaunchState {
                            running,
                            ok,
                            status: String::from(status),
                        };
                    }
                };
                let config = state_for_launch
                    .config
                    .lock()
                    .ok()
                    .map(|config| config.clone());
                let result = match config {
                    Some(config) => launch_profile(
                        &config,
                        &profile_id,
                        proxy_id.as_deref(),
                        None,
                        false,
                        &|status| set(status, true, true),
                    ),
                    None => Err(String::from("config lock poisoned")),
                };
                match result {
                    Ok(()) => set("ChatGPT 已退出。需要时再点「启动 ChatGPT」。", true, false),
                    Err(error) => {
                        eprintln!("UI launch error: {error}");
                        set(&error, false, false);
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
        isolated: true,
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

/// First page: enter the access key once, then start ChatGPT with one button.
const HOME_HTML: &str = r##"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Rune</title>
  <style>
    :root { color-scheme: dark; font-family: "Microsoft YaHei UI", "PingFang SC", ui-sans-serif, system-ui, sans-serif; background: #101318; color: #eef2f6; }
    * { box-sizing: border-box; }
    body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: radial-gradient(circle at 20% 0%, #243248 0, #101318 42rem); }
    main { width: min(560px, calc(100vw - 32px)); padding: 40px 0; }
    h1 { margin: 0 0 6px; font-size: 2.6rem; letter-spacing: -0.03em; }
    .lead { margin: 0 0 26px; color: #a8b3c2; }
    .card { background: rgba(25, 30, 40, .9); border: 1px solid #2e394b; border-radius: 18px; padding: 24px; }
    label { display: block; font-weight: 700; margin-bottom: 10px; }
    input { width: 100%; padding: 14px 16px; border-radius: 12px; border: 1px solid #3a4760; background: #0d1117; color: #eef2f6; font: 600 1.05rem ui-monospace, Consolas, monospace; letter-spacing: .06em; }
    input:focus { outline: 2px solid #88a6ff; outline-offset: 2px; }
    button { min-height: 48px; padding: 0 22px; border: 0; border-radius: 12px; font: inherit; font-weight: 700; cursor: pointer; }
    button:disabled { opacity: .55; cursor: default; }
    .primary { width: 100%; margin-top: 16px; background: #88a6ff; color: #0d1220; font-size: 1.05rem; }
    .secondary { margin-top: 12px; background: #2a3446; color: #eef2f6; }
    #status { min-height: 1.5em; margin: 16px 0 0; line-height: 1.6; }
    .good { color: #9fdbb4; } .bad { color: #ff9c9c; } .info { color: #c8d2df; }
    ol { margin: 20px 0 0; padding-left: 1.3em; color: #a8b3c2; line-height: 1.75; }
    .links { margin-top: 22px; display: flex; gap: 18px; flex-wrap: wrap; font-size: .9rem; }
    .links a, .links button { color: #88a6ff; background: none; padding: 0; min-height: 0; font-weight: 600; text-decoration: none; }
    #ver { margin-top: 18px; color: #6f7b8c; font-size: .8rem; }
    #app { margin-top: 14px; padding: 16px 20px; }
    #app-text { color: #c8d2df; line-height: 1.6; }
    #app-status { margin: 6px 0 0; line-height: 1.6; }
    #app .row { display: flex; gap: 16px; align-items: center; flex-wrap: wrap; }
    #app .row .secondary { margin-top: 12px; }
    .linkbtn { margin-top: 12px; color: #88a6ff; background: none; padding: 0; min-height: 0; font-weight: 600; }
  </style>
</head>
<body>
<main>
  <h1>Rune</h1>
  <p class="lead">用密钥连上 Rune 线路，再从这里启动 ChatGPT。</p>
  <section class="card" id="activate" hidden>
    <form id="key-form">
      <label for="key">输入密钥</label>
      <input id="key" name="key" autocomplete="off" spellcheck="false" placeholder="ABC-XXXX-XXXX-XXXX-XXXX" required>
      <button class="primary" id="activate-btn" type="submit">激活</button>
    </form>
  </section>
  <section class="card" id="ready" hidden>
    <button class="primary" id="launch" type="button">启动 ChatGPT</button>
    <button class="secondary" id="close" type="button" hidden>关闭正在运行的 ChatGPT</button>
    <ol>
      <li>第一次启动后，在 ChatGPT 里用你自己的账号登录。登录页会在浏览器里打开，它也走这条线路。</li>
      <li>使用 ChatGPT 期间，不要关闭 Rune 的黑色窗口。</li>
      <li>只有 ChatGPT 和它的登录页走这条线路，其他网站和软件照常。</li>
    </ol>
  </section>
  <section class="card" id="app" hidden>
    <div id="app-text">正在检查 ChatGPT…</div>
    <p id="app-status"></p>
    <div class="row">
      <button class="secondary" id="app-btn" type="button" hidden></button>
      <button class="linkbtn" id="store-btn" type="button" hidden>在 Microsoft Store 打开</button>
    </div>
  </section>
  <p id="status" role="status"></p>
  <div class="links">
    <button type="button" id="change-key" hidden>更换密钥</button>
    <a href="/advanced">高级设置</a>
  </div>
  <div id="ver"></div>
</main>
<script>
const $ = selector => document.querySelector(selector);
let busy = false, changingKey = false;
const say = (text, kind) => { $('#status').textContent = text || ''; $('#status').className = kind || 'info'; };
const post = async (url, data) => (await fetch(url, {method: 'POST', headers: {'Content-Type': 'application/x-www-form-urlencoded'}, body: new URLSearchParams(data || {})})).json();
async function refresh() {
  let home;
  try { home = await (await fetch('/api/home')).json(); } catch { say('Rune 已经关闭。请重新打开 rune.exe。', 'bad'); return; }
  $('#activate').hidden = home.activated && !changingKey;
  $('#ready').hidden = !home.activated || changingKey;
  $('#change-key').hidden = !home.activated || changingKey;
  const app = home.app || {};
  const missing = app.checked && !app.installed;
  $('#launch').disabled = home.running || busy || app.busy || missing;
  $('#launch').textContent = home.running ? 'ChatGPT 运行中' : missing ? '请先安装 ChatGPT' : '启动 ChatGPT';
  $('#close').hidden = !((home.status || '').includes('已经在运行') || (!app.busy && (app.status || '').includes('正在运行')));
  if (!busy && home.status) say(home.status, home.ok ? 'good' : 'bad');
  showApp(app, home);
  $('#ver').textContent = 'Rune v' + home.version + (home.update ? ' · ' + home.update : '');
}
const newer = (a, b) => {
  const x = String(a).split('.').map(Number), y = String(b).split('.').map(Number);
  for (let i = 0; i < Math.max(x.length, y.length); i++) { const d = (x[i] || 0) - (y[i] || 0); if (d) return d > 0; }
  return false;
};
function showApp(app, home) {
  $('#app').hidden = !app.checked && !app.busy;
  let text, action = '';
  if (!app.installed) {
    text = '这台电脑还没有安装 ChatGPT 桌面版。将优先从 Microsoft Store 安装。';
    action = '安装 ChatGPT';
  } else if (app.latest && newer(app.latest, app.installed)) {
    text = 'ChatGPT ' + app.installed + '，可以更新到 ' + app.latest + '。';
    action = '更新 ChatGPT';
  } else {
    text = 'ChatGPT ' + app.installed + (app.latest ? '，已是最新版本。' : '，暂时无法查询版本。');
    if (!app.latest) action = '通过商店更新';
  }
  $('#app-text').textContent = text;
  $('#app-status').textContent = app.status || '';
  $('#app-status').className = app.busy ? 'info' : app.ok ? 'good' : 'bad';
  $('#app-btn').hidden = !action || app.busy;
  $('#app-btn').textContent = action;
  $('#app-btn').disabled = home.running;
  $('#store-btn').hidden = app.busy || !(!app.installed || (app.status && !app.ok));
}
$('#app-btn').onclick = async () => {
  $('#app-btn').disabled = true;
  const result = await post('/api/chatgpt');
  if (!result.ok) { $('#app-status').textContent = result.message; $('#app-status').className = 'bad'; }
  refresh();
};
$('#store-btn').onclick = async () => { const result = await post('/api/chatgpt-store'); say(result.message, result.ok ? 'good' : 'bad'); };
$('#key-form').onsubmit = async event => {
  event.preventDefault();
  busy = true; $('#activate-btn').disabled = true;
  say('正在检查密钥，大约需要十几秒…', 'info');
  try {
    const result = await post('/api/activate', {key: $('#key').value});
    say(result.message, result.ok ? 'good' : 'bad');
    if (result.ok) { changingKey = false; $('#key').value = ''; }
  } catch { say('Rune 没有响应，请重新打开 rune.exe。', 'bad'); }
  busy = false; $('#activate-btn').disabled = false;
  refresh();
};
$('#launch').onclick = async () => {
  busy = true; $('#launch').disabled = true; say('正在连接线路…', 'info');
  const result = await post('/api/launch', {profile_id: 'main'});
  if (!result.ok) say(result.message, 'bad');
  busy = false; refresh();
};
$('#close').onclick = async () => { const result = await post('/api/close-chatgpt'); say(result.message, result.ok ? 'good' : 'bad'); };
$('#change-key').onclick = () => { changingKey = true; say('', 'info'); refresh(); };
refresh();
setInterval(refresh, 1500);
</script>
</body>
</html>
"##;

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
