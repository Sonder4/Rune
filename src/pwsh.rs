//! PowerShell for Rune's helper scripts.
//!
//! Rune's scripts (ChatGPT package queries and installs, the browser proxy setting, its
//! own updates) run in PowerShell 7. Rune uses a PowerShell 7 that is already installed —
//! 7.4 or newer, from the MSI in Program Files, the Microsoft Store, or anywhere on PATH.
//! When the computer only has Windows PowerShell 5.1 (or an older 7.x), Rune downloads
//! the official portable PowerShell 7 (current LTS) from the PowerShell GitHub releases
//! into its own folder: no installer, no administrator rights, nothing outside Rune's
//! folder changes. The zip is checked against the release's SHA-256 list and pwsh.exe
//! against Microsoft's Authenticode signature. Rune keeps that copy up to date; an
//! installed PowerShell 7 updates through its own channel.
//!
//! Until a PowerShell 7 is ready, scripts run in Windows PowerShell 5.1.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// The oldest PowerShell 7 Rune uses (the oldest release still supported by Microsoft).
const MINIMUM: &str = "7.4.0";
/// The current long-term-servicing release, as published by the PowerShell team.
const BUILD_INFO: &str = "https://aka.ms/pwsh-buildinfo-lts";
const RELEASES: &str = "https://github.com/PowerShell/PowerShell/releases/download";
/// Rune's own copies live in `<config dir>\powershell\<version>\pwsh.exe`.
const FOLDER: &str = "powershell";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub path: PathBuf,
    pub version: String,
    /// Rune's own copy, which Rune keeps up to date.
    pub bundled: bool,
}

/// `None` until the first lookup; afterwards the PowerShell 7 scripts run in, if any.
static SELECTED: Mutex<Option<Option<Shell>>> = Mutex::new(None);

/// The PowerShell 7 that scripts run in, looked up on first use.
pub fn selected() -> Option<Shell> {
    let mut selected = SELECTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if selected.is_none() {
        *selected = Some(find());
    }
    selected.clone().flatten()
}

fn select(shell: Option<Shell>) {
    *SELECTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(shell);
}

/// A hidden PowerShell for a helper script: PowerShell 7 when there is one, otherwise
/// Windows PowerShell 5.1. Neither inherits PSModulePath, so each builds its own.
pub fn command() -> Command {
    match selected() {
        Some(shell) => {
            let mut command = crate::background_command(&shell.path);
            command.env_remove("PSModulePath");
            command
        }
        None => crate::windows_powershell(),
    }
}

/// The best PowerShell 7 on this computer, 7.4 or newer: the newest version, and an
/// installed one over Rune's copy of the same version.
pub fn find() -> Option<Shell> {
    if !cfg!(windows) {
        return None;
    }
    candidates()
        .into_iter()
        .filter_map(|(path, bundled)| {
            let version = probe(&path)?;
            Some(Shell {
                path,
                version,
                bundled,
            })
        })
        .filter(|shell| compare(&shell.version, MINIMUM) != Ordering::Less)
        .max_by(|a, b| compare(&a.version, &b.version).then(b.bundled.cmp(&a.bundled)))
}

fn folder() -> Result<PathBuf, String> {
    let config = crate::config_path()?;
    Ok(config.parent().unwrap_or_else(|| Path::new(".")).join(FOLDER))
}

/// Places pwsh.exe may be, Rune's newest copy first. The Microsoft Store app is an
/// app execution alias, a reparse point that `is_file` does not follow, so presence is
/// checked without following links.
fn candidates() -> Vec<(PathBuf, bool)> {
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    let mut add = |path: PathBuf, bundled: bool| {
        let known = found
            .iter()
            .any(|(other, _)| other.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
        if !known && fs::symlink_metadata(&path).is_ok() {
            found.push((path, bundled));
        }
    };
    if let Some(copy) = folder().ok().and_then(|folder| newest_copy(&folder)) {
        add(copy, true);
    }
    for variable in ["ProgramFiles", "ProgramW6432"] {
        if let Some(root) = std::env::var_os(variable) {
            add(PathBuf::from(root).join("PowerShell").join("7").join("pwsh.exe"), false);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        add(
            PathBuf::from(local)
                .join("Microsoft")
                .join("WindowsApps")
                .join("pwsh.exe"),
            false,
        );
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            add(directory.join("pwsh.exe"), false);
        }
    }
    found
}

/// pwsh.exe in the highest-numbered version folder of Rune's copies.
fn newest_copy(folder: &Path) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let executable = entry.path().join("pwsh.exe");
            (valid_version(&name) && executable.is_file()).then_some((name, executable))
        })
        .max_by(|a, b| compare(&a.0, &b.0))
        .map(|(_, executable)| executable)
}

/// The version a pwsh.exe reports, e.g. "7.6.4"; `None` when it does not run.
fn probe(path: &Path) -> Option<String> {
    let output = crate::background_command(path)
        .args(["-NoLogo", "-NoProfile", "-Version"])
        .env_remove("PSModulePath")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_version_banner(&String::from_utf8_lossy(&output.stdout))
}

/// "PowerShell 7.6.4" → "7.6.4".
fn parse_version_banner(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let version = line.strip_prefix("PowerShell ")?.trim();
    version
        .split('.')
        .next()
        .is_some_and(|major| !major.is_empty() && major.chars().all(|c| c.is_ascii_digit()))
        .then(|| version.to_string())
}

/// The Windows PowerShell version from the registry, e.g. "5.1.26100.1"; for display.
pub fn windows_version() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let output = crate::background_command("reg")
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\PowerShell\3\PowerShellEngine",
            "/v",
            "PowerShellVersion",
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| line.contains("PowerShellVersion"))
        .and_then(|line| line.split_whitespace().last())
        .filter(|version| valid_version(version))
        .map(String::from)
}

/// The latest LTS release number, e.g. "7.6.11".
pub fn latest(proxy: Option<&str>) -> Result<String, String> {
    let output = crate::chatgpt::curl(proxy)
        .args(["--max-time", "30"])
        .arg(BUILD_INFO)
        .output()
        .map_err(|error| format!("start curl.exe: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "查不到 PowerShell 的最新版本（{}）",
            crate::chatgpt::first_line(&String::from_utf8_lossy(&output.stderr))
        ));
    }
    parse_build_info(&output.stdout)
        .ok_or_else(|| String::from("PowerShell 版本信息的格式不对"))
}

/// Reads `"ReleaseTag": "v7.6.11"` from the PowerShell team's build-info JSON.
fn parse_build_info(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let tag = value.get("ReleaseTag")?.as_str()?;
    let version = tag.trim().trim_start_matches('v');
    valid_version(version).then(|| version.to_string())
}

/// Digits separated by dots, nothing else (no paths, no preview suffixes).
fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn compare(left: &str, right: &str) -> Ordering {
    crate::chatgpt::compare_versions(left, right)
}

fn architecture() -> &'static str {
    let arm = ["PROCESSOR_ARCHITEW6432", "PROCESSOR_ARCHITECTURE"]
        .iter()
        .any(|name| std::env::var(name).is_ok_and(|value| value.eq_ignore_ascii_case("ARM64")));
    if arm {
        "arm64"
    } else {
        "x64"
    }
}

/// Whether Rune should download PowerShell 7: there is none (7.4+), or Rune's own copy
/// is older than `latest`. An installed PowerShell 7 is left to its own updates.
pub fn needs_download(current: Option<&Shell>, latest: &str) -> bool {
    match current {
        None => true,
        Some(shell) => shell.bundled && compare(&shell.version, latest) == Ordering::Less,
    }
}

/// Looks for PowerShell 7 again and switches scripts to what it finds.
pub fn refresh() -> Option<Shell> {
    let found = find();
    select(found.clone());
    found
}

/// Downloads PowerShell `version` into Rune's folder, checks it, and switches scripts to
/// it. Older copies are removed when nothing is using them.
pub fn install(
    version: &str,
    proxy: Option<&str>,
    report: &dyn Fn(&str, Option<f32>),
) -> Result<Shell, String> {
    if !cfg!(windows) {
        return Err(String::from("PowerShell 7 is set up on Windows"));
    }
    if !valid_version(version) {
        return Err(format!("invalid PowerShell version '{version}'"));
    }
    let folder = folder()?;
    let downloads = folder.join("download");
    fs::create_dir_all(&downloads)
        .map_err(|error| format!("没法在 Rune 的文件夹里放 PowerShell（{error}）"))?;
    let name = format!("PowerShell-{version}-win-{}.zip", architecture());
    let base = format!("{RELEASES}/v{version}");

    report(&format!("正在获取 PowerShell {version} 的校验信息…"), None);
    let hashes = crate::chatgpt::curl(proxy)
        .args(["--max-time", "60"])
        .arg(format!("{base}/hashes.sha256"))
        .output()
        .map_err(|error| format!("start curl.exe: {error}"))?;
    if !hashes.status.success() {
        return Err(format!(
            "下载 PowerShell 校验信息失败（{}）",
            crate::chatgpt::first_line(&String::from_utf8_lossy(&hashes.stderr))
        ));
    }
    let sha256 = expected_hash(&decode_text(&hashes.stdout), &name)
        .ok_or_else(|| format!("PowerShell {version} 的校验信息里没有 {name}"))?;

    let zip = downloads.join(&name);
    if !zip.is_file() {
        crate::chatgpt::download_file(
            &format!("{base}/{name}"),
            proxy,
            &zip,
            &format!("PowerShell {version}"),
            report,
        )?;
    }

    report(&format!("正在解压并校验 PowerShell {version}…"), None);
    let target = folder.join(version);
    unpack(&zip, &sha256, &folder.join(format!("{version}.part")), &target)?;
    let _ = fs::remove_file(&zip);

    let executable = target.join("pwsh.exe");
    let reported = probe(&executable)
        .ok_or_else(|| String::from("新下载的 PowerShell 7 运行不起来"))?;
    let shell = Shell {
        path: executable,
        version: reported,
        bundled: true,
    };
    select(Some(shell.clone()));
    remove_old_copies(&folder, version);
    Ok(shell)
}

/// Checks the zip's SHA-256, extracts it beside `target`, checks that pwsh.exe carries a
/// valid Microsoft signature, and only then moves it into place. Runs in Windows
/// PowerShell 5.1, which every supported Windows has.
fn unpack(zip: &Path, sha256: &str, staging: &Path, target: &Path) -> Result<(), String> {
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "''"));
    let script = format!(
        r#"{prelude}
$ErrorActionPreference = 'Stop'
$zip = {zip}; $staging = {staging}; $target = {target}
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
if ($hash -ne '{sha256}') {{ Remove-Item -LiteralPath $zip -Force; [Console]::Error.WriteLine("SHA-256 $hash"); exit 3 }}
try {{
  if (Test-Path -LiteralPath $staging) {{ Remove-Item -LiteralPath $staging -Recurse -Force }}
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  [IO.Compression.ZipFile]::ExtractToDirectory($zip, $staging)
  $signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $staging 'pwsh.exe')
  if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {{
    Remove-Item -LiteralPath $staging -Recurse -Force
    [Console]::Error.WriteLine("signature $($signature.Status)"); exit 5
  }}
  if (Test-Path -LiteralPath $target) {{ Remove-Item -LiteralPath $target -Recurse -Force }}
  Rename-Item -LiteralPath $staging -NewName (Split-Path -Leaf $target)
}} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 4 }}
"#,
        prelude = crate::POWERSHELL_PRELUDE,
        zip = quote(zip),
        staging = quote(staging),
        target = quote(target),
        sha256 = sha256.to_ascii_uppercase(),
    );
    let output = crate::windows_powershell()
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("start Windows PowerShell: {error}"))?;
    let error = crate::chatgpt::first_line(&String::from_utf8_lossy(&output.stderr));
    match output.status.code() {
        Some(0) => Ok(()),
        Some(3) => Err(format!("下载的 PowerShell 校验不通过（{error}），已删除。请再试一次。")),
        Some(5) => Err(format!("下载的 PowerShell 没有有效的微软签名（{error}），已删除。")),
        _ => Err(format!("解压 PowerShell 失败：{error}")),
    }
}

/// Removes Rune's other PowerShell copies and leftovers. A copy that a running script
/// still uses cannot be removed now; the next update tries again.
fn remove_old_copies(folder: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name != keep && name != "download" && path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// The release's hashes.sha256 is UTF-16 with a byte-order mark; accept UTF-8 too.
fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// The SHA-256 listed for `name` in a `<hash> *<file>` list.
fn expected_hash(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_uppercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_release_metadata() {
        assert_eq!(parse_version_banner("PowerShell 7.6.4\r\n").as_deref(), Some("7.6.4"));
        assert_eq!(parse_version_banner("pwsh: bad"), None);
        let info = br#"{"ReleaseDate":"2026-12-08T19:49:42Z","BlobName":"v7-6-11","ReleaseTag":"v7.6.11"}"#;
        assert_eq!(parse_build_info(info).as_deref(), Some("7.6.11"));
        assert_eq!(parse_build_info(br#"{"ReleaseTag":"v7.6.11/../x"}"#), None);

        let list = "AE72 *PowerShell-7.6.11-win-x64.msi\r\n6be9b24d7675e053209e4c7a388f01524d95c8eb083523b45ee40523d91a463a *PowerShell-7.6.11-win-x64.zip\r\n";
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(list.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(
            expected_hash(&decode_text(&utf16), "PowerShell-7.6.11-win-x64.zip").as_deref(),
            Some("6BE9B24D7675E053209E4C7A388F01524D95C8EB083523B45EE40523D91A463A")
        );
        assert_eq!(expected_hash(list, "PowerShell-7.6.11-win-arm64.zip"), None);
    }

    #[test]
    fn downloads_only_when_rune_must() {
        let shell = |version: &str, bundled| Shell {
            path: PathBuf::from("pwsh.exe"),
            version: version.into(),
            bundled,
        };
        assert!(needs_download(None, "7.6.11"));
        assert!(needs_download(Some(&shell("7.6.4", true)), "7.6.11"));
        assert!(!needs_download(Some(&shell("7.6.11", true)), "7.6.11"));
        // An installed PowerShell 7 updates through its own channel.
        assert!(!needs_download(Some(&shell("7.4.1", false)), "7.6.11"));
    }
}
