//! Routes the system browser's ChatGPT sign-in through Rune while ChatGPT runs.
//!
//! The ChatGPT app opens its sign-in page in the default browser, which ignores the
//! app's own proxy settings. While a Rune-launched ChatGPT runs, Rune points the
//! current user's proxy auto-configuration (PAC) URL at its gateway. The PAC script
//! sends only ChatGPT and sign-in sites through the route and everything else where it
//! went before. The previous setting is saved first and put back when ChatGPT exits,
//! and on the next start if Rune was closed before it could clean up.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const KEY: &str = r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const MARKER: &str = "/rune.pac";

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The current user's browser proxy settings.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Settings {
    pub auto_config_url: String,
    pub proxy_enable: bool,
    pub proxy_server: String,
}

/// Restores the previous setting when dropped.
pub struct PacGuard {
    _private: (),
}

impl Drop for PacGuard {
    fn drop(&mut self) {
        if let Err(error) = restore() {
            eprintln!("restore browser proxy setting: {error}");
        }
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

pub enum Applied {
    Routed(PacGuard),
    /// Nothing changed; the text says why, for the status line.
    Skipped(String),
}

/// What the PAC script returns for sites that are not ChatGPT: the user's own manual
/// proxy if one is switched on, otherwise a direct connection.
pub fn fallback_rule() -> String {
    match read() {
        Ok(settings) if settings.proxy_enable && !settings.proxy_server.trim().is_empty() => {
            match manual_proxy_address(&settings.proxy_server) {
                Some(address) => format!("PROXY {address}; DIRECT"),
                None => String::from("DIRECT"),
            }
        }
        _ => String::from("DIRECT"),
    }
}

fn manual_proxy_address(server: &str) -> Option<String> {
    let server = server.trim();
    if !server.contains('=') {
        return Some(server.trim_start_matches("http://").to_string());
    }
    // Per-protocol form: "http=host:port;https=host:port;socks=host:port"
    let entries: Vec<(&str, &str)> = server
        .split(';')
        .filter_map(|entry| entry.split_once('='))
        .collect();
    ["https", "http"].iter().find_map(|wanted| {
        entries
            .iter()
            .find(|(scheme, _)| scheme.trim().eq_ignore_ascii_case(wanted))
            .map(|(_, address)| address.trim().trim_start_matches("http://").to_string())
    })
}

/// Points the browser's PAC URL at `pac_url` until the returned guard is dropped.
pub fn apply(pac_url: &str) -> Result<Applied, String> {
    if !cfg!(windows) {
        return Ok(Applied::Skipped(String::from(
            "只有 Windows 版能让浏览器登录页走线路",
        )));
    }
    if ACTIVE.swap(true, Ordering::SeqCst) {
        return Ok(Applied::Skipped(String::from(
            "另一个从 Rune 启动的 ChatGPT 已经接管了浏览器登录页",
        )));
    }
    let result = (|| {
        let current = read()?;
        if !current.auto_config_url.is_empty() && !current.auto_config_url.contains(MARKER) {
            return Ok(Applied::Skipped(String::from(
                "浏览器已经在使用其他代理的自动配置（PAC），登录页会走你原来的代理",
            )));
        }
        if !current.auto_config_url.contains(MARKER) {
            save_backup(&current)?;
        }
        write_auto_config(Some(pac_url))?;
        Ok(Applied::Routed(PacGuard { _private: () }))
    })();
    if !matches!(result, Ok(Applied::Routed(_))) {
        ACTIVE.store(false, Ordering::SeqCst);
    }
    result
}

/// Puts back the setting saved by `apply`, if the PAC URL still points at Rune.
pub fn restore() -> Result<(), String> {
    if !cfg!(windows) {
        return Ok(());
    }
    let backup = backup_path()?;
    let current = read()?;
    if current.auto_config_url.contains(MARKER) {
        let previous = fs::read_to_string(&backup).unwrap_or_default();
        let previous = previous
            .lines()
            .find_map(|line| line.strip_prefix("auto_config_url="))
            .unwrap_or_default()
            .trim()
            .to_string();
        write_auto_config(if previous.is_empty() {
            None
        } else {
            Some(previous.as_str())
        })?;
    }
    let _ = fs::remove_file(backup);
    Ok(())
}

/// Called at start-up: cleans up after a Rune that was closed while ChatGPT ran.
pub fn recover_stale() {
    if !cfg!(windows) || ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let stale = backup_path().map(|path| path.is_file()).unwrap_or(false)
        || read()
            .map(|settings| settings.auto_config_url.contains(MARKER))
            .unwrap_or(false);
    if stale {
        if let Err(error) = restore() {
            eprintln!("restore browser proxy setting: {error}");
        }
    }
}

fn backup_path() -> Result<PathBuf, String> {
    let config = crate::config_path()?;
    Ok(config
        .parent()
        .map(|parent| parent.join("browser-proxy-backup.conf"))
        .unwrap_or_else(|| PathBuf::from("browser-proxy-backup.conf")))
}

fn save_backup(settings: &Settings) -> Result<(), String> {
    let path = backup_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::write(
        &path,
        format!("auto_config_url={}\n", settings.auto_config_url),
    )
    .map_err(|error| format!("write {}: {error}", path.display()))
}

pub fn read() -> Result<Settings, String> {
    let script = format!(
        "$p = Get-ItemProperty -Path '{KEY}' -ErrorAction SilentlyContinue; \
         [Console]::WriteLine('auto=' + $p.AutoConfigURL); \
         [Console]::WriteLine('enable=' + $p.ProxyEnable); \
         [Console]::WriteLine('server=' + $p.ProxyServer)"
    );
    let output = powershell(&script, &[])?;
    let mut settings = Settings::default();
    for line in output.lines() {
        if let Some(value) = line.strip_prefix("auto=") {
            settings.auto_config_url = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("enable=") {
            settings.proxy_enable = value.trim() == "1";
        } else if let Some(value) = line.strip_prefix("server=") {
            settings.proxy_server = value.trim().to_string();
        }
    }
    Ok(settings)
}

fn write_auto_config(url: Option<&str>) -> Result<(), String> {
    let change = match url {
        Some(_) => format!(
            "Set-ItemProperty -Path '{KEY}' -Name AutoConfigURL -Value $env:RUNE_PAC_URL -Type String"
        ),
        None => format!(
            "Remove-ItemProperty -Path '{KEY}' -Name AutoConfigURL -ErrorAction SilentlyContinue"
        ),
    };
    // Tell running browsers (WinINet users) that the settings changed.
    let script = format!(
        "$ErrorActionPreference = 'Stop'; {change}; \
         $sig = '[DllImport(\"wininet.dll\", SetLastError=true)] public static extern bool InternetSetOption(System.IntPtr h, int o, System.IntPtr b, int l);'; \
         $t = Add-Type -MemberDefinition $sig -Name WinInet -Namespace RuneProxy -PassThru; \
         [void]$t::InternetSetOption([IntPtr]::Zero, 39, [IntPtr]::Zero, 0); \
         [void]$t::InternetSetOption([IntPtr]::Zero, 37, [IntPtr]::Zero, 0)"
    );
    powershell(&script, &[("RUNE_PAC_URL", url.unwrap_or_default())]).map(|_| ())
}

fn powershell(script: &str, environment: &[(&str, &str)]) -> Result<String, String> {
    let mut command = crate::pwsh::command();
    let script = format!("{}\n{script}", crate::POWERSHELL_PRELUDE);
    command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script]);
    for (name, value) in environment {
        command.env(name, value);
    }
    let output = command
        .output()
        .map_err(|error| format!("start PowerShell: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "PowerShell failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::manual_proxy_address;

    #[test]
    fn reads_manual_proxy_forms() {
        assert_eq!(manual_proxy_address("127.0.0.1:7890").as_deref(), Some("127.0.0.1:7890"));
        assert_eq!(
            manual_proxy_address("http=127.0.0.1:7890;https=127.0.0.1:7891").as_deref(),
            Some("127.0.0.1:7891")
        );
        assert_eq!(manual_proxy_address("socks=127.0.0.1:1080"), None);
    }
}
