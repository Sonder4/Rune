//! Finds, installs and updates the official ChatGPT desktop app.
//!
//! WinGet's msstore source handles installation and updates first. The community
//! catalogue supplies a version hint and a SHA-256 for the fallback OpenAI MSIX.
//! Both direct and relayed MSIX files go through the same hash and Appx checks.

use std::cmp::Ordering;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// winget catalogue id of the ChatGPT desktop app (source `winget`, MSIX installer).
pub const WINGET_ID: &str = "OpenAI.ChatGPT";
/// Microsoft Store product id used for both WinGet and the manual Store link.
pub const STORE_PRODUCT_ID: &str = "9PLM9XGG6VKS";

/// Package names the app has shipped under. The current ChatGPT desktop app is the
/// `OpenAI.Codex` package (display name "ChatGPT", entry point app\ChatGPT.exe).
const PACKAGE_NAMES: &[&str] = &["OpenAI.ChatGPT", "OpenAI.ChatGPT-Desktop", "OpenAI.Codex"];

/// Hosts the MSIX may be downloaded from.
const TRUSTED_HOSTS: &[&str] = &["oaistatic.com", "openai.com"];

#[derive(Clone, Debug)]
pub struct Installed {
    pub executable: PathBuf,
    pub version: String,
    pub package: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub sha256: String,
}

pub fn store_url() -> String {
    format!("ms-windows-store://pdp/?productid={STORE_PRODUCT_ID}")
}

/// PowerShell 7.6 loads the Windows-only Appx module directly; older 7.x releases need
/// it loaded through Windows PowerShell compatibility.
const APPX: &str = "if ($PSVersionTable.PSEdition -eq 'Core') { try { Import-Module Appx -ErrorAction Stop } catch { Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue } }";

fn powershell(script: &str) -> Result<std::process::Output, String> {
    let script = format!("{}\n{APPX}\n{script}", crate::POWERSHELL_PRELUDE);
    crate::pwsh::command()
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("start PowerShell: {error}"))
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// The installed Store app, with the ChatGPT.exe entry point named in its package
/// manifest. A file search is the fallback for an unexpected package layout.
pub fn installed() -> Option<Installed> {
    if !cfg!(windows) {
        return None;
    }
    let names = PACKAGE_NAMES
        .iter()
        .map(|name| quote(name))
        .collect::<Vec<_>>()
        .join(", ");
    let script = format!(
        r#"
foreach ($name in {names}) {{
  $package = Get-AppxPackage -Name $name -ErrorAction SilentlyContinue | Sort-Object {{ [version]$_.Version }} -Descending | Select-Object -First 1
  if (-not $package) {{ continue }}
  $root = $package.InstallLocation
  $path = $null
  try {{
    [xml]$manifest = Get-Content -LiteralPath (Join-Path $root 'AppxManifest.xml') -ErrorAction Stop
    $entry = @($manifest.Package.Applications.Application) | ForEach-Object {{ $_.Executable }} | Where-Object {{ $_ -match '(^|[\\/])ChatGPT\.exe$' }} | Select-Object -First 1
    if ($entry) {{
      $candidate = [System.IO.Path]::GetFullPath((Join-Path $root $entry))
      if (Test-Path -LiteralPath $candidate -PathType Leaf) {{ $path = $candidate }}
    }}
  }} catch {{}}
  if (-not $path) {{
    $found = Get-ChildItem -LiteralPath $root -Filter 'ChatGPT.exe' -File -Recurse -ErrorAction SilentlyContinue | Sort-Object {{ $_.FullName.Length }} | Select-Object -First 1
    if ($found) {{ $path = $found.FullName }}
  }}
  if ($path) {{ [Console]::WriteLine($path + '|' + $package.Version + '|' + $package.Name); return }}
}}
"#
    );
    let output = powershell(&script).ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut parts = line.split('|');
    let executable = PathBuf::from(parts.next()?);
    let version = parts.next()?.to_string();
    let package = parts.next().unwrap_or_default().to_string();
    executable.is_file().then_some(Installed {
        executable,
        version,
        package,
    })
}

fn store_args(upgrade: bool) -> Vec<&'static str> {
    let mut args = vec![
        if upgrade { "upgrade" } else { "install" },
        "--id", STORE_PRODUCT_ID, "--exact", "--source", "msstore",
        "--no-proxy", "--silent", "--disable-interactivity",
        "--accept-source-agreements", "--accept-package-agreements",
    ];
    if upgrade {
        args.push("--include-unknown");
    }
    args
}

pub fn run_store(upgrade: bool) -> Result<(), String> {
    winget(&store_args(upgrade), Duration::from_secs(600)).map(|_| ())
}

/// Bound both Store operations and catalogue checks. Drain stdout while polling
/// so WinGet progress output cannot block the child on a full pipe.
fn winget(args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = crate::background_command("winget")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| String::from("无法启动 winget（应用安装程序）"))?;
    let mut stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|_| "无法读取 winget 状态")? {
            if !status.success() {
                return Err(format!("winget {} 失败（{status}）", args[0]));
            }
            return reader.join().map_err(|_| String::from("无法读取 winget 输出"));
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("winget {} 超时", args[0]));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

// Without a catalogue, only an observable install or upgrade confirms success.
pub fn reached_target(before: Option<&str>, version: &str, target: Option<&Release>) -> bool {
    if before.is_some_and(|old| compare_versions(version, old).is_lt()) {
        return false;
    }
    match target {
        Some(release) => !compare_versions(version, &release.version).is_lt(),
        None => before.is_none_or(|old| compare_versions(version, old).is_gt()),
    }
}

/// The latest release published in the winget catalogue.
pub fn latest() -> Result<Release, String> {
    if !cfg!(windows) {
        return Err(String::from("ChatGPT installs are available on Windows"));
    }
    let text = winget(
        &[
            "show", "--id", WINGET_ID, "--exact", "--source", "winget",
            "--accept-source-agreements", "--disable-interactivity",
        ],
        Duration::from_secs(25),
    )?;
    parse_winget_show(&text).ok_or_else(|| {
        let detail = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .last()
            .unwrap_or("no output")
            .to_string();
        format!("winget 没有给出 ChatGPT 的下载信息（{detail}）")
    })
}

/// Reads the installer URL and SHA-256 from `winget show` output. Field labels are
/// localised, so only the values are matched; the version is part of the URL path
/// (…/releases/<version>/ChatGPT-x64.msix).
pub fn parse_winget_show(text: &str) -> Option<Release> {
    let url = text.lines().find_map(|line| {
        let start = line.find("https://")?;
        let url = line[start..].split_whitespace().next()?;
        url.to_ascii_lowercase().ends_with(".msix").then(|| url.to_string())
    })?;
    if !trusted_url(&url) || url.contains(['"', '\\']) || url.chars().any(char::is_control) {
        return None;
    }
    let sha256 = text.lines().find_map(|line| {
        line.split(|character: char| !character.is_ascii_hexdigit())
            .find(|token| token.len() == 64)
            .map(str::to_ascii_uppercase)
    })?;
    let version = url.rsplit('/').nth(1)?.to_string();
    let valid_version = !version.is_empty()
        && version.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    valid_version.then_some(Release {
        version,
        url,
        sha256,
    })
}

fn trusted_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if host.contains('@') || host.contains(':') {
        return false;
    }
    TRUSTED_HOSTS
        .iter()
        .any(|trusted| host == *trusted || host.ends_with(&format!(".{trusted}")))
}

/// Compares dotted version numbers such as 26.1103.3517.0.
pub fn compare_versions(left: &str, right: &str) -> Ordering {
    let parse = |value: &str| -> Vec<u64> {
        value
            .trim()
            .trim_start_matches('v')
            .split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    let (left, right) = (parse(left), parse(right));
    for index in 0..left.len().max(right.len()) {
        let ordering = left
            .get(index)
            .unwrap_or(&0)
            .cmp(right.get(index).unwrap_or(&0));
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn curl_executable() -> PathBuf {
    if cfg!(all(test, not(windows))) {
        return PathBuf::from("curl");
    }
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("curl.exe"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("curl.exe"))
}

pub(crate) fn curl(proxy: Option<&str>) -> Command {
    let mut command = crate::background_command(curl_executable());
    command.args(["--location", "--fail", "--silent", "--show-error"]);
    command.args(["--connect-timeout", "30", "--retry", "3", "--retry-delay", "3"]);
    match proxy {
        Some(proxy) => command.args(["--proxy", proxy]),
        None => command.args(["--noproxy", "*"]),
    };
    command.stdin(Stdio::null());
    command
}

fn content_length(url: &str, proxy: Option<&str>) -> Option<u64> {
    let output = curl(proxy).arg("--head").arg(url).output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<u64>().ok())
                .flatten()
        })
        .last()
}

/// Keep the same partial file across origins. The relay is opened lazily.
pub fn download(
    release: &Release,
    directory: &Path,
    report: crate::Progress,
    relay: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(directory).map_err(|error| format!("create download folder: {error}"))?;
    let file = directory.join(format!("ChatGPT-{}-x64.msix", release.version));
    if !file.is_file() {
        let config = format!("url = \"{}\"\nlocation\n", release.url);
        if download_msix(&config, &file, "ChatGPT（OpenAI 直连）", report).is_err() {
            relay(&file)?;
        }
    }
    Ok(file)
}

/// Pass the URL and any short-lived credentials over stdin. No curlrc, proxy,
/// HTTP downgrade, or curl diagnostics containing the relay address.
pub(crate) fn download_msix(
    config: &str,
    file: &Path,
    label: &str,
    report: crate::Progress,
) -> Result<(), String> {
    let partial = file.with_extension("msix.part");
    let mut child = crate::background_command(curl_executable())
        .args(["--disable", "--globoff", "--noproxy", "*", "--proto", "=https", "--silent", "--fail"])
        .args(["--connect-timeout", "10", "--speed-limit", "51200", "--speed-time", "20"])
        .args(["--max-time", "900", "--continue-at", "-", "--output"])
        .arg(&partial)
        .args(["--write-out", "%{http_code}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| String::from("无法启动 curl.exe"))?;
    if child.stdin.take().unwrap().write_all(config.as_bytes()).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(String::from("无法启动下载"));
    }
    let status = monitor(&mut child, &partial, None, label, report)?;
    let output = child.wait_with_output().map_err(|_| "读取下载结果失败")?;
    if output.stdout == b"416" || status.code() == Some(33) {
        // A stale range must not wedge all future downloads of this version.
        let _ = fs::remove_file(&partial);
    }
    if !status.success() || !matches!(output.stdout.as_slice(), b"200" | b"206") {
        return Err(format!("{label} 下载失败。重试将继续下载。"));
    }
    fs::rename(&partial, file).map_err(|error| format!("finish download: {error}"))
}

/// Downloads `url` to `file` with curl.exe, through `proxy` when given. The transfer
/// goes to `<file>.part` and resumes it, so a retry continues where the last one stopped.
/// `label` names the download in progress messages.
pub(crate) fn download_file(
    url: &str,
    proxy: Option<&str>,
    file: &Path,
    label: &str,
    report: &dyn Fn(&str, Option<f32>),
) -> Result<(), String> {
    let mut partial = file.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    let total = content_length(url, proxy);
    let mut last_error = String::new();
    // A long transfer through a tunnel can slow to a trickle without failing. curl gives
    // up on a stalled connection, and the next attempt resumes on a fresh connection.
    for attempt in 1..=DOWNLOAD_ATTEMPTS {
        let mut child = curl(proxy)
            .args(["--speed-limit", "51200", "--speed-time", "20"])
            .args(["--continue-at", "-", "--output"])
            .arg(&partial)
            .arg(url)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("start curl.exe: {error}"))?;
        let status = monitor(&mut child, &partial, total, label, report)?;
        if status.success() {
            return fs::rename(&partial, file).map_err(|error| format!("finish download: {error}"));
        }
        last_error.clear();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut last_error);
        }
        if attempt < DOWNLOAD_ATTEMPTS {
            report(
                &format!("下载变慢了，正在重新连接（第 {} 次）…", attempt + 1),
                None,
            );
            thread::sleep(Duration::from_secs(2));
        }
    }
    Err(format!(
        "下载 {label} 失败（{}）。再试一次会接着下载。",
        last_error.trim().lines().last().unwrap_or("curl.exe failed")
    ))
}

fn monitor(
    child: &mut std::process::Child,
    partial: &Path,
    total: Option<u64>,
    label: &str,
    report: crate::Progress,
) -> Result<std::process::ExitStatus, String> {
    let megabytes = |bytes: u64| bytes / (1024 * 1024);
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("wait for curl.exe: {error}"))?
        {
            return Ok(status);
        }
        let done = fs::metadata(partial).map(|meta| meta.len()).unwrap_or(0);
        let (progress, fraction) = match total {
            Some(total) if total > 0 => (
                format!(
                    "{} / {} MB（{}%）",
                    megabytes(done),
                    megabytes(total),
                    done * 100 / total
                ),
                Some(done as f32 / total as f32),
            ),
            _ => (format!("{} MB", megabytes(done)), None),
        };
        report(&format!("正在下载 {label}：{progress}"), fraction);
        thread::sleep(Duration::from_secs(1));
    }
}

const DOWNLOAD_ATTEMPTS: u32 = 5;

/// Checks the SHA-256 and installs the package for the current user. A file whose hash
/// does not match is deleted so the next attempt downloads it again.
///
/// The package carries an always-on LocalSystem service (codex-windows-sandbox-service)
/// that a user cannot stop; without -ForceApplicationShutdown every update fails with
/// 0x80073D02 "in use". Callers make sure the ChatGPT window itself is closed first.
pub fn install_package(file: &Path, sha256: &str) -> Result<(), String> {
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$path = {path}
$hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
if ($hash -ne {sha}) {{ [Console]::Error.WriteLine("SHA-256 $hash"); exit 3 }}
try {{ Add-AppxPackage -Path $path -ForceApplicationShutdown }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 4 }}
"#,
        path = quote(&file.display().to_string()),
        sha = quote(&sha256.to_ascii_uppercase()),
    );
    let output = powershell(&script)?;
    let error = first_line(&String::from_utf8_lossy(&output.stderr));
    match output.status.code() {
        Some(0) => Ok(()),
        Some(3) => {
            let _ = fs::remove_file(file);
            Err(format!(
                "下载的安装包校验不通过（{error}），已删除。请再试一次。"
            ))
        }
        _ => Err(format!("安装 ChatGPT 失败：{error}")),
    }
}

/// The first line of a PowerShell error, short enough for the status line; the rest
/// is the script position and error-record details.
pub(crate) fn first_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("PowerShell failed");
    let mut short: String = line.chars().take(140).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_first_line_of_errors() {
        let error = "\r\nGet-FileHash : 无法识别\r\n所在位置 行:4 字符: 10\r\n+ $hash = ...";
        assert_eq!(first_line(error), "Get-FileHash : 无法识别");
        assert_eq!(first_line(&"x".repeat(300)).chars().count(), 141);
    }

    const WINGET_ZH: &str = "已找到 ChatGPT [OpenAI.ChatGPT]\r\n版本: 26.1215.2850.0\r\n发布者: OpenAI\r\n安装程序:\r\n  安装程序类型： msix\r\n  安装程序 URL： https://persistent.oaistatic.com/codex-app-prod/releases/26.1215.2850.0/ChatGPT-x64.msix\r\n  安装程序 SHA256： c784cd8f3c195f21e593a54f6b918727a4b257af7b148655e08d5ada595d0bf4\r\n";

    #[test]
    fn only_requests_a_relay_after_direct_transfer_failure() {
        let mut release = parse_winget_show(WINGET_ZH).unwrap();
        let directory = std::env::temp_dir().join(format!("rune-download-{}", std::process::id()));
        // curl rejects HTTP locally due to --proto =https.
        release.url = "http://127.0.0.1/blocked".into();
        let file = download(&release, &directory, &|_, _| {}, |file| {
            fs::write(file, b"fixture").map_err(|e| e.to_string())
        }).unwrap();
        let cached = download(&release, &directory, &|_, _| {}, |_| panic!("unexpected relay"));
        assert_eq!(cached.unwrap(), file);
        fs::remove_file(file).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn store_is_scoped_to_chatgpt_and_bypasses_proxies() {
        for upgrade in [false, true] {
            let args = store_args(upgrade);
            assert_eq!(args[0], if upgrade { "upgrade" } else { "install" });
            assert!(args.windows(2).any(|p| p == ["--source", "msstore"]));
            assert!(args.windows(2).any(|p| p == ["--id", "9PLM9XGG6VKS"]));
            assert!(args.contains(&"--no-proxy"));
            assert!(args.contains(&"--exact"));
            assert_eq!(args.contains(&"--include-unknown"), upgrade);
        }
    }

    #[test]
    fn confirms_real_store_install_or_update_even_without_catalogue() {
        let release = parse_winget_show(WINGET_ZH).unwrap();
        let target = Some(&release);
        assert!(reached_target(None, "26.1", None));
        assert!(reached_target(Some("26.1"), "26.2", None));
        assert!(!reached_target(Some("26.1"), "26.1", None));
        assert!(!reached_target(Some("26.1"), "26.2", target));
        assert!(!reached_target(Some("28"), "27", target));
        assert!(reached_target(Some("26.1"), &release.version, target));
        assert!(reached_target(Some("27"), "27", target));
    }

    #[test]
    fn reads_localised_winget_output() {
        let release = parse_winget_show(WINGET_ZH).expect("release");
        assert_eq!(release.version, "26.1215.2850.0");
        assert!(release.url.ends_with("/26.1215.2850.0/ChatGPT-x64.msix"));
        assert_eq!(
            release.sha256,
            "C784CD8F3C195F21E593A54F6B918727A4B257AF7B148655E08D5ADA595D0BF4"
        );
    }

    #[test]
    fn rejects_untrusted_download_hosts() {
        let swapped = WINGET_ZH.replace("persistent.oaistatic.com", "oaistatic.com.example.net");
        assert_eq!(parse_winget_show(&swapped), None);
        assert!(!trusted_url("https://evil.example/oaistatic.com/a.msix"));
        assert!(!trusted_url("https://user@oaistatic.com.evil/a.msix"));
        assert!(trusted_url("https://persistent.oaistatic.com/a.msix"));
    }

    #[test]
    fn compares_four_part_versions() {
        assert_eq!(compare_versions("26.1103.3517.0", "26.1215.2850.0"), Ordering::Less);
        assert_eq!(compare_versions("26.1215.2850.0", "26.1215.2850"), Ordering::Equal);
        assert_eq!(compare_versions("27.1.0.0", "26.9999.0.0"), Ordering::Greater);
    }
}
