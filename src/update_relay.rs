//! The authenticated CONNECT goes only to the VPS's loopback ticket service.
//! curl gets a one-use ticket, never the Rune access key or a general proxy.
use crate::{chatgpt, gateway, AppConfig, Progress, ProxyKind};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;
use std::time::Duration;

const CONTROL_PORT: u16 = 18445;

pub fn download(
    config: &AppConfig,
    release: &chatgpt::Release,
    file: &Path,
    report: Progress,
) -> Result<(), String> {
    if !crate::key_activated(config) {
        return Err("商店和 OpenAI 直连均未完成下载。使用备用线路需要先激活密钥。".into());
    }
    let proxy = crate::find_proxy(config, crate::KEY_PROXY_ID)?;
    if proxy.kind != ProxyKind::CloudflareTcp
        || proxy.endpoint != crate::KEY_ROUTE_HOST
        || proxy.cloudflare_destination.as_deref() != Some(crate::KEY_ROUTE_DESTINATION)
        || crate::route_credentials(proxy).is_none()
    {
        return Err("请重新激活 Rune 线路后再试。".into());
    }
    let runtime = crate::prepare_proxy(proxy).map_err(|_| "无法建立 CF 校验隧道。")?;
    let upstream = runtime.upstream.as_ref().ok_or("CF 校验线路不可用。")?;
    let stream =
        gateway::open(upstream, "127.0.0.1", CONTROL_PORT).map_err(|error| match error.kind {
            gateway::OpenErrorKind::AuthRejected => "Rune 密钥验证失败，请重新激活。",
            _ => "无法通过 CF 连接备用下载服务。",
        })?;
    let config = exchange(stream, &release.version).ok_or("备用下载服务未返回有效的直连信息。")?;
    drop(runtime);
    report("验证通过，正在直连 VPS 下载安装包…", None);
    chatgpt::download_msix(&config, file, "ChatGPT（VPS 直连）", report)
}

fn exchange(mut stream: TcpStream, version: &str) -> Option<String> {
    let timeout = Some(Duration::from_secs(8));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    writeln!(stream, "RUNE/1 {version}").ok()?;
    let mut reply = String::new();
    BufReader::new(stream.take(1024))
        .read_line(&mut reply)
        .ok()?;
    reply.ends_with('\n').then_some(())?;
    ticket_config(&reply)
}

fn ticket_config(reply: &str) -> Option<String> {
    let ticket: serde_json::Value = serde_json::from_str(reply).ok()?;
    let ip = ticket["ip"].as_str()?.parse::<Ipv4Addr>().ok()?;
    let [a, b, ..] = ip.octets();
    if ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (18..20).contains(&b))
    {
        return None;
    }
    let port = u16::try_from(ticket["port"].as_u64()?).ok()?;
    let pin = ticket["pin"].as_str()?;
    let token = ticket["token"].as_str()?;
    if port == 0
        || token.len() != 64
        || !token.bytes().all(|c| c.is_ascii_hexdigit())
        || pin.len() != 44
        || !pin.ends_with('=')
        || !pin
            .bytes()
            .take(43)
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
    {
        return None;
    }
    // The VPS uses a self-signed certificate. The SPKI pin from the authenticated
    // tunnel is mandatory and checked by curl before it sends the bearer token.
    // No redirects: the ticket may only go to this endpoint.
    Some(format!(
        "url = \"https://{ip}:{port}/chatgpt.msix\"\ninsecure\npinnedpubkey = \"sha256//{pin}\"\nheader = \"Authorization: Bearer {token}\"\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_accepts_public_addresses_and_strict_ticket_fields() {
        let valid = json!({
            "ip": "1.1.1.1", "port": 18446, "token": "b".repeat(64),
            "pin": format!("{}=", "a".repeat(43))
        });
        let config = ticket_config(&valid.to_string()).unwrap();
        assert!(config.contains("pinnedpubkey"));
        assert!(!config.contains("location"));
        for (field, bad) in [
            ("ip", json!("localhost")),
            ("ip", json!("127.0.0.1")),
            ("ip", json!("169.254.169.254")),
            ("ip", json!("192.168.1.1")),
            ("ip", json!("10.1.2.3")),
            ("port", json!(0)),
            ("port", json!(65536)),
            ("pin", json!("")),
            ("pin", json!(format!("{}\n=", "a".repeat(42)))),
            ("token", json!(format!("{}\"", "a".repeat(63)))),
        ] {
            let mut value = valid.clone();
            value[field] = bad;
            assert!(ticket_config(&value.to_string()).is_none());
        }
    }

    #[test]
    #[ignore = "started by node relay/test.mjs with a local TLS fixture"]
    fn relay_smoke_test() {
        let port = std::env::var("RUNE_TEST_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let open = |password: &str| {
            gateway::open(
                &gateway::Upstream::Http {
                    address: format!("127.0.0.1:{port}"),
                    credentials: Some(("test".into(), password.into())),
                },
                "127.0.0.1",
                CONTROL_PORT,
            )
        };
        assert_eq!(
            open("invalid").unwrap_err().kind,
            gateway::OpenErrorKind::AuthRejected
        );
        let stream = open("fixture").unwrap();
        let config = exchange(stream, "26.1.2.3").unwrap();
        // Keep production address validation. Route the test connection to loopback.
        let tls = std::env::var("RUNE_TEST_TLS")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let config = format!("{config}connect-to = \"::127.0.0.1:{tls}\"\n");
        let file = std::env::temp_dir().join(format!("rune-test-{}.msix", std::process::id()));
        let get = |options: &str| chatgpt::download_msix(options, &file, "fixture", &|_, _| {});
        let mut wrong = config.clone();
        let start = wrong.find("sha256//").unwrap() + 8;
        wrong.replace_range(start..start + 43, &"A".repeat(43));
        assert!(get(&wrong).is_err());
        assert!(!file.exists());
        std::fs::write(file.with_extension("msix.part"), b"start").unwrap();
        get(&config).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"start-end");
        std::fs::remove_file(&file).unwrap();
        assert!(get(&config).is_err(), "one-use token was replayed");
        assert!(!file.exists());
    }
}
