# ChatGPT 安装包备用下载服务

只在 Microsoft Store 和 OpenAI 直连都未完成下载时启用。客户端使用现有的 `proxy.rune.ing` 隧道，向 VPS 上的代理发起带 Rune 密钥认证的 HTTP CONNECT，目标是 **VPS 本机** 的 `127.0.0.1:18445`。

认证通过后，Rune 发送一行 `RUNE/1 <四段版本号>`。服务返回公网 IPv4、HTTPS 端口、证书公钥的 SHA-256 指纹和 60 秒内可用一次的随机凭证。Rune 随即关闭这条临时隧道，使用指纹验证直连 TLS 服务，并把凭证放在请求头中。密钥只交给既有代理。凭证的 60 秒限制只适用于发起请求。连接中断后，重试会重新获取凭证并尝试断点续传。

服务只转发指定版本的 OpenAI 官方 x64 MSIX，固定路径为 `https://persistent.oaistatic.com/codex-app-prod/releases/<版本>/ChatGPT-x64.msix`。不接受任意 URL 或外部重定向。Rune 始终使用本机 WinGet 目录提供的 SHA-256，并由 Windows 验证包签名。目录无法提供可信元数据时，只能使用商店。若将来官方调整路径，需要相应更新服务端。

## 部署到 Linux VPS

- 需有 systemd、Node.js 22 或以上版本（需在 systemd 的 PATH 中）和 OpenSSL。与隧道后端代理在同一个网络命名空间中运行。
- **只让通过密钥认证的 Rune 代理用户从 CF 入口访问 `127.0.0.1:18445`**。配置方法见下节。控制接口本身信任本机进程，不适用于有不受信任本机用户的主机。不得将此端口对公网开放或映射到匿名隧道。
- 在 VPS 上从本目录安装文件。新建 `/etc/rune-update.conf`，一行写 `RUNE_PUBLIC_IP=` 后接 VPS 可直连的公网 IPv4，另一行写 `RUNE_DOWNLOAD_PORT=18446`。配置只放在 VPS 上。若地址变更，修改后重启此服务即可，客户端无需重新构建。

```sh
sudo install -D -m 0644 server.mjs /opt/rune-update/server.mjs
sudo install -m 0644 rune-update.service /etc/systemd/system/rune-update.service
sudoedit /etc/rune-update.conf
sudo systemctl daemon-reload
sudo systemctl enable --now rune-update.service
sudo systemctl status rune-update.service
```

- 在云防火墙和主机防火墙中只为此服务放行所选的 TCP 下载端口。默认是 18446。服务首次启动会在私有状态目录生成自签证书。客户端信任通过认证隧道取得的公钥指纹，不依赖公网域名证书。轮换时一起替换 `relay.key` 和 `relay.crt`，再重启服务。
- Windows 上退出 ChatGPT 后运行 `rune.exe chatgpt update`。应优先看到商店进度。用测试网络阻断商店安装和 OpenAI 安装包域名，同时保留 WinGet 版本目录与 CF 连接，可验证备用线路。撤销的密钥应在建立 CONNECT 时被拒绝。检查下载期间的流量应落在 HTTPS 端口。
- 回滚时执行 `sudo systemctl disable --now rune-update.service`，只撤销本次新增的防火墙和代理规则，保留原本存在的规则。商店和 OpenAI 直连仍可使用。

## sing-box 取票权限

当 cloudflared 通过 IPv4 回环连接本机代理时，把下面两条规则放在 `route.rules` 开头。按部署环境替换入站标签、已授权的 Rune 用户名列表和直连出站标签。每次增删密钥时同步维护用户名列表。用户名列表不能为空，不能把密钥填入示例。先备份原配置并用 `sing-box check` 验证，确认没有活跃连接后再重启代理。

```json
[
  {
    "inbound": ["<CF 后端入站标签>"],
    "network": "tcp",
    "source_ip_cidr": ["127.0.0.1/32"],
    "auth_user": ["<Rune 用户名>"],
    "ip_cidr": ["127.0.0.1/32"],
    "port": [18445],
    "action": "route",
    "outbound": "direct"
  },
  {
    "ip_cidr": ["127.0.0.1/32"],
    "port": [18445],
    "action": "reject"
  }
]
```

验证时要读取取票服务返回的完整 JSON。有些代理会先返回 HTTP CONNECT 200 再关闭被拒的连接，仅看状态码会误判。公网下载地址在没有凭证、凭证过期或已使用时应返回 403。直连端口支持形如 `Range: bytes=12345-` 的断点续传请求，成功时返回 206。

## 本地验证

在仓库根目录运行 `cargo test --locked` 和 `node relay/test.mjs`。后者需要 Node、OpenSSL 和 curl。它使用临时证书、回环监听和模拟的上游安装包，验证 Rust 客户端与服务端的协议、TLS 公钥绑定、断点续传、拒绝任意 URL 和防重放。没有连接真实 Cloudflare 或微软商店。
