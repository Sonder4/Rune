# Rune

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

A Windows-focused launcher for running multiple official ChatGPT desktop instances with isolated login profiles and process-scoped network routes.

## Android

Two independent Android projects are available in this repository.

- [Rune Cards](android-viewer/) opens layered `.runecard` files offline. It supports touch rotation, a centered floating card and OpenGL ES 3 rendering with a CPU fallback.
- [Rune Vault preview](android-vault/app/) stores logins and TOTP entries in a local KDBX 4.1 database. It uses its own app sandbox and does not request overlay or network access. The preview has not undergone an independent security audit. Keep your existing authenticator and recovery methods.

Each project has its own build instructions and signing key. Neither is included in the Windows installer.

## What it does

- Creates one user-data-dir and one CODEX_HOME per account profile.
- Starts the official ChatGPT executable without modifying its installed files or update channel.
- Applies --proxy-server and HTTP_PROXY, HTTPS_PROXY, ALL_PROXY, and NO_PROXY only to the launched process tree.
- Supports direct, HTTP, SOCKS5, SSH dynamic SOCKS5, and Cloudflare Tunnel TCP routes.
- Finds a Microsoft Store installation candidate with PowerShell on Windows.
- Checks GitHub Releases and can download and replace a newer Rune build automatically.
- Runs as the normal user. An update asks for administrator approval (UAC) only when Rune's folder is not writable.
- Sets up the Rune route from a single access key (`rune activate`), and starts ChatGPT from a one-button home page.
- Sends ChatGPT through a local gateway on 127.0.0.1, so proxy passwords never appear in a command line or URL.
- While a Rune-launched ChatGPT runs on Windows, routes the browser's ChatGPT sign-in pages through the same route with a PAC script, and restores the previous setting afterwards.
- Uses the supplied dog illustration as the Windows application icon.
- Opens 3D holographic Cards with optional embedded audio and optional access keys.
- Finds, installs and updates the ChatGPT desktop app, checks Chrome, and detects PowerShell 7.
- Minimizes to the tray while ChatGPT runs; clicking the running indicator closes ChatGPT and quits Rune.
- Offers a local browser control panel bound to 127.0.0.1.
- Performs domain-aware HTTP CONNECT and SOCKS5 CONNECT checks through configured routes.

The manager does not read OAuth tokens, store ChatGPT credentials, decrypt HTTPS traffic, replace OpenAI endpoints, or change the Windows system proxy. Explicit proxy credentials can be stored for routes that require them.

## Access key

A key such as `ABC-XXXX-XXXX-XXXX-XXXX` is all a user needs. Double-click `rune.exe`, paste the key on the home page, and press 启动 ChatGPT. From the command line:

~~~text
rune.exe activate ABC-XXXX-XXXX-XXXX-XXXX
rune.exe launch main
~~~

The key is checked through `proxy.rune.ing` before it is saved. Each key is its own account on the proxy, so one key can be revoked without touching the others.

## Rune Card

Open a `.runecard` from Explorer or choose **打开 Card** in Rune. Cards without a key open for viewing only. Drag to turn, click 翻面 to flip, or double-click to float the Card on the Windows desktop. Press Esc to bring it back. Embedded tracks start only when you press play.

For a Card with an access key, opening it from Explorer waits for 兑换. Dropping it onto the Rune window or picking it on the home page automatically redeems it and starts ChatGPT. Keep keyed Cards private.

~~~text
rune.exe card pack --layers DIR --meta META.json --view-only --out ART.runecard
rune.exe card pack --layers DIR --meta META.json --gift GIFT.json --out GIFT.runecard
rune.exe card audio ART.runecard --audio greeting.mp3 --audio sound.wav --out SOUND.runecard
rune.exe card info SOUND.runecard
rune.exe card render SOUND.runecard --out card.png
~~~

See the [Card audio specification and examples (中文)](docs/card-audio.md) for limits, format and compatibility. Adding audio to an existing Card preserves its access key. `card info` never prints the key.

## ChatGPT installs and updates

The desktop UI, web panel and `rune.exe chatgpt update` use WinGet's Microsoft Store source first ([ChatGPT, 9PLM9XGG6VKS](https://apps.microsoft.com/detail/9plm9xgg6vks)). Rune checks the installed version after the command. Background version checks still use the WinGet community catalogue. If Store cannot deliver the target version, Rune tries the official OpenAI MSIX directly, then the optional [VPS download service](relay/README.md).

Only the last step uses the activated Cloudflare route, to authenticate and request a one-use ticket, server address and TLS public key pin. The MSIX travels over a separate direct HTTPS connection. Both fallback paths require a matching catalogue SHA-256 and Windows package verification. Chrome, PowerShell, Rune self-updates and ChatGPT sign-in keep their existing routes.

## Browser sign-in

The ChatGPT app opens its sign-in page in the default browser, which does not see the app's proxy settings. While ChatGPT runs from Rune, Rune sets the current user's automatic proxy configuration (PAC) URL to its local gateway. The PAC script sends only ChatGPT, OpenAI and sign-in provider sites through the route; every other site goes where it went before, including a manual system proxy. The previous value is saved first and restored when ChatGPT exits, or on Rune's next start if it was closed early. If the browser already uses another PAC script, Rune leaves it alone and says so.

## Download site

The public Rune download site is available at [rune.ing](https://rune.ing). Its static source lives in `website/` and links to the latest GitHub Release for Windows downloads.

## Build

The Windows release uses the MSVC Rust toolchain and the Windows SDK.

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

With `auto_update=true` (the default), the native Windows window checks GitHub Releases on startup and every six hours, retrying after 15 minutes on failure. When Rune is idle, click the update button to install the new version and restart. The legacy v0.1.3 control panel checks and applies available updates at startup. Fully exit and reopen it to trigger a check.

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

## Credits

- The window is built with [Slint](https://slint.dev) under the Slint Royalty-free License; the badge above is its required attribution.
- The flash card effect is ported from [holo-card-3d](https://github.com/deepslit/holo-card-3d) (MIT).
