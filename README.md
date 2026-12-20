# ChatGPT Account & Network Manager

A Windows-focused launcher for running multiple official ChatGPT desktop instances with isolated login profiles and process-scoped network routes.

## What it does

- Creates one user-data-dir and one CODEX_HOME per account profile.
- Starts the official ChatGPT executable without modifying its installed files or update channel.
- Applies --proxy-server and HTTP_PROXY, HTTPS_PROXY, ALL_PROXY, and NO_PROXY only to the launched process tree.
- Supports direct, HTTP, SOCKS5, and SSH dynamic SOCKS5 routes.
- Finds a Microsoft Store installation candidate with PowerShell on Windows.
- Offers a local browser control panel bound to 127.0.0.1.
- Performs TCP reachability checks for configured proxy endpoints.

The manager does not read OAuth tokens, store credentials, decrypt HTTPS traffic, replace OpenAI endpoints, or change the Windows system proxy.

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
chatgpt-account-network-manager.exe init
chatgpt-account-network-manager.exe proxy add --id de-vps --name "Germany VPS" --kind socks5 --endpoint 127.0.0.1:1080
chatgpt-account-network-manager.exe profile add --id work --name "Work account" --proxy de-vps
chatgpt-account-network-manager.exe launch work --executable "C:\Path\To\ChatGPT.exe"
~~~

Run the ui command to open the local management panel.

~~~text
chatgpt-account-network-manager.exe ui
~~~

SSH dynamic forwarding starts and stops with the ChatGPT instance.

~~~text
chatgpt-account-network-manager.exe proxy add --id vps-ssh --name "SSH VPS" --kind ssh-socks5 --ssh-target user@example.com --local-port 10808 --identity-file C:\Users\me\.ssh\id_ed25519
~~~

## Configuration

On Windows the configuration is stored at %APPDATA%\\ChatGPTManager\\config.conf. Profiles are stored below the same directory in profiles\\<id>\\.

The format is intentionally small and human-readable. It stores proxy endpoints and local paths. It has no token or password field.

## Design

The manager has three boundaries.

1. The profile boundary keeps login state and Codex state in separate directories.
2. The route boundary creates process-only proxy settings and an optional SSH tunnel.
3. The official-client boundary launches the installed executable and leaves its package files and update mechanism alone.

See docs/design.md for the detailed flow, security model, and known platform assumptions.

## License

MIT
