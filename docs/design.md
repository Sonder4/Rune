# Design

## Scope

ChatGPT Account & Network Manager is a Windows launcher and local control panel. It manages account instance directories and process-scoped routes for the installed official ChatGPT client.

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

The connection test checks endpoint reachability. It does not inspect ChatGPT traffic or claim that every client request used the route.

## Data boundaries

The manager stores profile metadata, directory paths, route endpoints, SSH target names, and optional identity-file paths. It does not implement OAuth, token migration, API reverse proxying, TLS interception, conversation collection, or system proxy mutation.

The local control panel accepts requests only on 127.0.0.1. It has no account or credential form. The executable is intentionally configurable because Microsoft Store package paths can change between releases.

## Windows assumptions

The automatic discovery path uses PowerShell Get-AppxPackage -Name OpenAI.ChatGPT and searches the package directory for ChatGPT.exe. If the package layout changes, users can pass --executable explicitly. SSH mode expects the Windows OpenSSH ssh.exe command to be available in PATH.

## Future extension points

- Windows Credential Manager integration for proxy secrets without putting passwords in the config file.
- A signed MSIX or installer package.
- A native tray process that owns the local control panel lifecycle.
- An optional end-to-end route check implemented by an explicit user action.
