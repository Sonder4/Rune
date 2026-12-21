# Design

## Scope

Rune is a Windows launcher and local control panel. It manages account instance directories and process-scoped routes for the installed official ChatGPT client.

## Runtime flow

1. The user creates a profile such as work.
2. The manager creates profiles/work/user-data and profiles/work/codex-home.
3. The profile is optionally bound to a proxy profile.
4. A launch resolves the installed executable, starts an SSH dynamic tunnel when needed, and prepares process-local proxy settings.
5. The manager starts ChatGPT with --user-data-dir, CODEX_HOME, and CODEX_ELECTRON_USER_DATA_PATH.
6. When the ChatGPT process exits, an SSH tunnel started by the manager is terminated.

## Network modes

- direct leaves the child process environment unchanged.
- http and socks5 apply a Chromium --proxy-server argument and the standard proxy environment variables.
- ssh-socks5 starts the local Windows OpenSSH client with ssh -N -D, waits for the local port, and routes the ChatGPT process through that local SOCKS5 listener.
- cloudflare-tcp starts cloudflared access tcp with the configured hostname and destination, then routes the ChatGPT process through a local HTTP proxy endpoint.

A domain-aware connection test can issue an HTTP CONNECT or SOCKS5 CONNECT handshake for the configured domain on port 443. It reports the proxy handshake result and keeps the TLS payload untouched.

## Data boundaries

The manager stores profile metadata, directory paths, route endpoints, SSH target names, optional identity-file paths, and optional proxy credentials. It does not implement OAuth, token migration, API reverse proxying, TLS interception, conversation collection, or system proxy mutation.

The local control panel accepts requests only on 127.0.0.1. It has no account login form and accepts proxy credentials only when the user explicitly configures a proxy route. The executable is intentionally configurable because Microsoft Store package paths can change between releases.

## Windows assumptions

The automatic discovery path uses PowerShell Get-AppxPackage for the package names OpenAI.ChatGPT, OpenAI.ChatGPT-Desktop and OpenAI.Codex (the current ChatGPT desktop app ships as OpenAI.Codex with display name ChatGPT). It takes the ChatGPT.exe entry point from the package's AppxManifest.xml and falls back to searching the package directory for ChatGPT.exe. If the package layout changes, users can pass --executable explicitly. SSH mode expects the Windows OpenSSH ssh.exe command to be available in PATH. Cloudflare Tunnel mode expects cloudflared.exe beside Rune or available in PATH.

## Future extension points

- Windows Credential Manager integration for proxy secrets without putting passwords in the config file.
- A signed MSIX or installer package.
- A native tray process that owns the local control panel lifecycle.
- An optional end-to-end route check implemented by an explicit user action.

## Updates and elevation

Rune stores its GitHub repository, update preference, and test domain in the local config. Windows builds check the latest GitHub Release during launch and the local UI startup. A newer rune-windows-x64.zip is downloaded through PowerShell and a short-lived updater replaces the executable after Rune exits. The release workflow publishes that asset for tags beginning with v.

The Windows manifest (rune.manifest) requests asInvoker, so Rune starts as the normal user without a UAC prompt. build.rs embeds that file as written with /MANIFESTINPUT and /MANIFESTUAC:NO; letting link.exe generate the UAC fragment produced invalid XML and Windows refused to start the executable.

## Icon

The supplied dog illustration is stored as the source image at assets/rune-source.png and as a multi-size Windows icon at assets/rune.ico. The Windows build script embeds the icon through rc.exe.
