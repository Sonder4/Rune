//! Finds, installs and updates Google Chrome.
//!
//! Rune reads the installed Chrome from its uninstall entry (per user or per machine) and
//! the version of chrome.exe. While Chrome is open, an update is staged beside it as
//! new_chrome.exe and takes over when Chrome restarts; Rune reports that as ready. The
//! latest stable version comes from Google's public version-history API.
//!
//! To install or update, Rune downloads Google's official offline installer
//! (ChromeStandaloneSetup64.exe from dl.google.com), through the Rune route when a key is
//! activated, checks that it carries a valid Google LLC Authenticode signature, and runs
//! it silently. A per-user Chrome, and a new install, need no administrator rights; a
//! Chrome installed for all users is updated by an elevated installer, so Windows asks
//! for permission first.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

const VERSION_HISTORY: &str =
    "https://versionhistory.googleapis.com/v1/chrome/platforms/win64/channels/stable/versions?pageSize=1";

/// Google's tagged offline installer for 64-bit stable Chrome, without usage statistics.
/// `needsadmin` picks a per-user or an all-users install.
const INSTALLER: &str = "https://dl.google.com/tag/s/appguid%3D%7B8A69D345-D564-463C-AFF1-A69D9E530F96%7D%26iid%3D%7B00000000-0000-0000-0000-000000000000%7D%26lang%3Dzh-CN%26browser%3D0%26usagestats%3D0%26appname%3DGoogle%2520Chrome%26needsadmin%3D{needsadmin}%26ap%3Dx64-stable-statsdef_1%26installdataindex%3Dempty/update2/installers/ChromeStandaloneSetup64.exe";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub executable: PathBuf,
    /// The version of chrome.exe, the one that runs.
    pub version: String,
    /// A newer version already downloaded by Chrome's updater (or by Rune) that takes
    /// over when Chrome restarts.
    pub pending: Option<String>,
    /// Installed for all users (Program Files) rather than for this user only.
    pub system: bool,
}

impl Installed {
    /// The version Chrome will be at after a restart.
    pub fn current(&self) -> &str {
        self.pending.as_deref().unwrap_or(&self.version)
    }
}

fn powershell(script: &str) -> Result<std::process::Output, String> {
    let script = format!("{}\n{script}", crate::POWERSHELL_PRELUDE);
    crate::pwsh::command()
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("start PowerShell: {error}"))
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// The installed Chrome: from the per-user, then the per-machine uninstall entry, then
/// the standard install folders.
pub fn installed() -> Option<Installed> {
    if !cfg!(windows) {
        return None;
    }
    let script = r#"
$roots = @()
foreach ($key in 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Google Chrome',
                 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Google Chrome',
                 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Google Chrome') {
  $location = (Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue).InstallLocation
  if ($location) { $roots += $location }
}
foreach ($base in $env:LOCALAPPDATA, $env:ProgramFiles, ${env:ProgramFiles(x86)}) {
  if ($base) { $roots += (Join-Path $base 'Google\Chrome\Application') }
}
foreach ($root in $roots) {
  $exe = Join-Path $root 'chrome.exe'
  if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { continue }
  $version = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
  $pending = ''
  $staged = Join-Path $root 'new_chrome.exe'
  if (Test-Path -LiteralPath $staged -PathType Leaf) { $pending = (Get-Item -LiteralPath $staged).VersionInfo.ProductVersion }
  $scope = 'system'
  if ($env:LOCALAPPDATA -and $exe.StartsWith($env:LOCALAPPDATA, [StringComparison]::OrdinalIgnoreCase)) { $scope = 'user' }
  [Console]::WriteLine($exe + '|' + $version + '|' + $pending + '|' + $scope)
  return
}
"#;
    let output = powershell(script).ok()?;
    parse_installed(&String::from_utf8_lossy(&output.stdout))
}

fn parse_installed(text: &str) -> Option<Installed> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut parts = line.split('|');
    let executable = PathBuf::from(parts.next()?);
    let version = parts.next()?.trim().to_string();
    let pending = parts.next().unwrap_or_default().trim().to_string();
    let system = parts.next().unwrap_or_default().trim() != "user";
    if !valid_version(&version) {
        return None;
    }
    let pending = (valid_version(&pending) && compare(&pending, &version) == Ordering::Greater)
        .then_some(pending);
    Some(Installed {
        executable,
        version,
        pending,
        system,
    })
}

/// The latest stable Chrome for 64-bit Windows, e.g. "160.0.8195.45".
pub fn latest(proxy: Option<&str>) -> Result<String, String> {
    let output = crate::chatgpt::curl(proxy)
        .args(["--max-time", "30"])
        .arg(VERSION_HISTORY)
        .output()
        .map_err(|error| format!("start curl.exe: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "查不到 Chrome 的最新版本（{}）",
            crate::chatgpt::first_line(&String::from_utf8_lossy(&output.stderr))
        ));
    }
    parse_versions(&output.stdout).ok_or_else(|| String::from("Chrome 版本信息的格式不对"))
}

/// Reads the newest `versions[].version` from the version-history API's answer.
fn parse_versions(bytes: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    value
        .get("versions")?
        .as_array()?
        .iter()
        .filter_map(|entry| entry.get("version")?.as_str())
        .filter(|version| valid_version(version))
        .max_by(|left, right| compare(left, right))
        .map(String::from)
}

/// Four numbers separated by dots, nothing else.
fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn compare(left: &str, right: &str) -> Ordering {
    crate::chatgpt::compare_versions(left, right)
}

/// Whether `latest` is newer than what Chrome runs after its next restart.
pub fn needs_update(app: &Installed, latest: &str) -> bool {
    compare(app.current(), latest) == Ordering::Less
}

fn installer_url(system: bool) -> String {
    INSTALLER.replace("{needsadmin}", if system { "true" } else { "false" })
}

/// Downloads the offline installer into `directory`, resuming an earlier partial
/// download, and checks its signature.
pub fn download(
    version: &str,
    system: bool,
    proxy: Option<&str>,
    directory: &Path,
    report: &dyn Fn(&str, Option<f32>),
) -> Result<PathBuf, String> {
    if !valid_version(version) {
        return Err(format!("invalid Chrome version '{version}'"));
    }
    fs::create_dir_all(directory).map_err(|error| format!("create download folder: {error}"))?;
    let scope = if system { "system" } else { "user" };
    let file = directory.join(format!("ChromeSetup-{version}-{scope}.exe"));
    if !file.is_file() {
        crate::chatgpt::download_file(
            &installer_url(system),
            proxy,
            &file,
            &format!("Chrome {version}"),
            report,
        )?;
    }
    report("正在检查 Chrome 安装程序的签名…", None);
    verify(&file)?;
    Ok(file)
}

/// Checks that `file` carries a valid Authenticode signature from Google LLC, and
/// returns the signer. A file that fails is deleted so the next attempt downloads again.
pub fn verify(file: &Path) -> Result<String, String> {
    run_script(file, false, false)
}

/// Checks the installer's signature again and runs it silently: elevated for a Chrome
/// installed for all users, so Windows asks for permission.
pub fn run_installer(file: &Path, system: bool) -> Result<(), String> {
    run_script(file, true, system).map(|_| ())
}

fn run_script(file: &Path, run: bool, elevate: bool) -> Result<String, String> {
    if !cfg!(windows) {
        return Err(String::from("Chrome installs are available on Windows"));
    }
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$path = {path}
$signature = Get-AuthenticodeSignature -LiteralPath $path
$subject = "$($signature.SignerCertificate.Subject)"
if ($signature.Status -ne 'Valid' -or $subject -notmatch '(^|, )O=Google LLC(,|$)') {{
  Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
  [Console]::Error.WriteLine("$($signature.Status) $subject"); exit 5
}}
[Console]::WriteLine($subject)
if (-not ${run}) {{ exit 0 }}
try {{
  if (${elevate}) {{
    $process = Start-Process -FilePath $path -ArgumentList '/silent', '/install' -Verb RunAs -Wait -PassThru
  }} else {{
    $process = Start-Process -FilePath $path -ArgumentList '/silent', '/install' -WindowStyle Hidden -Wait -PassThru
  }}
}} catch {{
  $error0 = $_.Exception
  for ($e = $error0; $e; $e = $e.InnerException) {{ if ($e.NativeErrorCode -eq 1223) {{ exit 8 }} }}
  [Console]::Error.WriteLine($error0.Message); exit 6
}}
if ($process.ExitCode -ne 0) {{ [Console]::Error.WriteLine(('0x{{0:X8}}' -f $process.ExitCode)); exit 7 }}
"#,
        path = quote(&file.display().to_string()),
        run = if run { "true" } else { "false" },
        elevate = if elevate { "true" } else { "false" },
    );
    let output = powershell(&script)?;
    let error = crate::chatgpt::first_line(&String::from_utf8_lossy(&output.stderr));
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout).trim().to_string()),
        Some(5) => Err(format!(
            "下载的 Chrome 安装程序没有有效的 Google 签名（{error}），已删除。请再试一次。"
        )),
        Some(8) => Err(String::from("没有获得管理员权限，Chrome 没有更新。")),
        Some(7) => Err(format!("Chrome 安装程序没有成功（错误码 {error}）。")),
        _ => Err(format!("运行 Chrome 安装程序失败：{error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_installed_chrome() {
        let app = parse_installed(
            "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe|158.0.8127.89|159.0.8154.108|system\r\n",
        )
        .unwrap();
        assert_eq!(app.version, "158.0.8127.89");
        assert_eq!(app.current(), "159.0.8154.108");
        assert!(app.system);
        assert!(needs_update(&app, "160.0.8195.45"));
        assert!(!needs_update(&app, "159.0.8154.108"));

        let user = parse_installed("C:\\Users\\a\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe|160.0.8195.45||user").unwrap();
        assert!(!user.system);
        assert_eq!(user.pending, None);
        assert!(!needs_update(&user, "160.0.8195.45"));
        // A leftover staged copy that is not newer is not an update.
        let stale = parse_installed("chrome.exe|160.0.8195.45|159.0.1.1|system").unwrap();
        assert_eq!(stale.pending, None);
        assert_eq!(parse_installed(""), None);
        assert_eq!(parse_installed("chrome.exe||x|system"), None);
    }

    #[test]
    fn reads_latest_version() {
        let body = br#"{"versions":[{"name":"chrome/platforms/win64/channels/stable/versions/160.0.8195.45","version":"160.0.8195.45"},{"version":"160.0.8195.44"}],"nextPageToken":"1"}"#;
        assert_eq!(parse_versions(body).as_deref(), Some("160.0.8195.45"));
        assert_eq!(parse_versions(br#"{"versions":[{"version":"1.2/../x"}]}"#), None);
        assert_eq!(parse_versions(b"not json"), None);
        assert!(installer_url(true).contains("needsadmin%3Dtrue"));
        assert!(installer_url(false).contains("needsadmin%3Dfalse"));
        assert!(installer_url(false).starts_with("https://dl.google.com/"));
    }
}
