# Rune

A Windows-focused launcher for running multiple official ChatGPT desktop instances with isolated login profiles and process-scoped network routes.

## What it does

- Creates one user-data-dir and one CODEX_HOME per account profile.
- Starts the official ChatGPT executable without modifying its installed files or update channel.
- Applies --proxy-server and HTTP_PROXY, HTTPS_PROXY, ALL_PROXY, and NO_PROXY only to the launched process tree.
- Supports direct, HTTP, SOCKS5, SSH dynamic SOCKS5, and Cloudflare Tunnel TCP routes.
- Finds a Microsoft Store installation candidate with PowerShell on Windows.
- Checks GitHub Releases and can download and replace a newer Rune build automatically.
- Requests administrator approval through the Windows UAC manifest.
- Uses the supplied dog illustration as the Windows application icon.
- Offers a local browser control panel bound to 127.0.0.1.
- Performs domain-aware HTTP CONNECT and SOCKS5 CONNECT checks through configured routes.

The manager does not read OAuth tokens, store ChatGPT credentials, decrypt HTTPS traffic, replace OpenAI endpoints, or change the Windows system proxy. Explicit proxy credentials can be stored for routes that require them.

## Download site

The public Rune download site is available at [rune.ing](https://rune.ing). Its static source lives in `website/` and links to the latest GitHub Release for Windows downloads.

## Build

The project has no third-party Rust dependencies.

~~~text
cargo build --release
~~~

For a Windows release build on Windows, run build-windows.ps1. GitHub Actions also builds x86_64-pc-windows-msvc and publishes the executable as a workflow artifact.

~~~powershell
.\build-windows.ps1
~~~

## Quick start

~~~text
rune.exe init
rune.exe proxy add --id de-vps --name "Germany VPS" --kind socks5 --endpoint 127.0.0.1:1080
rune.exe profile add --id work --name "Work account" --proxy de-vps
rune.exe launch work --executable "C:\Path\To\ChatGPT.exe"
~~~

Run the ui command to open the local management panel.

~~~text
rune.exe ui
~~~

Set the domain used for route verification, then test the proxy handshake through that domain.

~~~text
rune.exe set-domain --domain your-domain.example
rune.exe test-proxy de-vps --domain your-domain.example
~~~

SSH dynamic forwarding starts and stops with the ChatGPT instance.

~~~text
rune.exe proxy add --id vps-ssh --name "SSH VPS" --kind ssh-socks5 --ssh-target user@example.com --local-port 10808 --identity-file C:\Users\me\.ssh\id_ed25519
~~~

Check for a newer GitHub Release or apply it on Windows.

~~~text
rune.exe check-update
rune.exe update
~~~

For a Cloudflare Tunnel TCP route, install cloudflared.exe beside rune.exe or add it to PATH. The Tunnel hostname should publish the DE VPS proxy service.

rune.exe proxy add --id de-cloudflare --name "DE VPS through Cloudflare" --kind cloudflare-tcp --endpoint proxy.rune.ing --cloudflare-destination 127.0.0.1:8444 --local-port 18084 --username USER --password PASSWORD
    rune.exe test-proxy de-cloudflare --domain rune.ing

## Configuration

On Windows the configuration is stored at %APPDATA%\\ChatGPTManager\\config.conf. Profiles are stored below the same directory in profiles\\<id>\\.

The format is intentionally small and human-readable. It stores proxy endpoints, local paths, and optional proxy credentials. Keep the configuration file protected when a proxy password is configured.

## Design

The manager has three boundaries.

1. The profile boundary keeps login state and Codex state in separate directories.
2. The route boundary creates process-only proxy settings and an optional SSH tunnel.
3. The official-client boundary launches the installed executable and leaves its package files and update mechanism alone.

See docs/design.md for the detailed flow, security model, and known platform assumptions.

## License

MIT
