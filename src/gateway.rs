//! Local gateway on 127.0.0.1.
//!
//! Chromium ignores a user name and password written into `--proxy-server`, and browsers
//! cannot answer SOCKS5 password prompts at all. The gateway therefore accepts plain
//! HTTP CONNECT, plain HTTP and SOCKS5 requests without a password on the loopback
//! interface, and opens each connection on the configured upstream proxy with the
//! stored credentials. It also serves the PAC script that sends only ChatGPT sign-in
//! traffic from the system browser through the same route.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_HEADER: usize = 64 * 1024;

/// Sites that must reach OpenAI through the route: ChatGPT itself, its sign-in pages and
/// the identity providers offered on the sign-in page.
pub const CHATGPT_DOMAINS: &[&str] = &[
    "chatgpt.com",
    "chat.com",
    "openai.com",
    "oaistatic.com",
    "oaiusercontent.com",
    "sora.com",
    "auth0.com",
    "arkoselabs.com",
    "featuregates.org",
    "statsigapi.net",
    "challenges.cloudflare.com",
    "google.com",
    "gstatic.com",
    "googleapis.com",
    "googleusercontent.com",
    "login.microsoftonline.com",
    "login.live.com",
    "appleid.apple.com",
    "idmsa.apple.com",
];

#[derive(Clone, Debug)]
pub enum Upstream {
    Direct,
    Http {
        address: String,
        credentials: Option<(String, String)>,
    },
    Socks5 {
        address: String,
        credentials: Option<(String, String)>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpenErrorKind {
    /// The upstream proxy could not be reached at all.
    Unreachable,
    /// The upstream proxy refused the user name and password.
    AuthRejected,
    /// The upstream proxy answered but would not open this destination.
    Refused,
}

#[derive(Debug)]
pub struct OpenError {
    pub kind: OpenErrorKind,
    pub message: String,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

fn fail(kind: OpenErrorKind, message: impl Into<String>) -> OpenError {
    OpenError {
        kind,
        message: message.into(),
    }
}

pub struct Gateway {
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl Gateway {
    pub fn proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn pac_url(&self) -> String {
        format!("http://127.0.0.1:{}/rune.pac", self.port)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the stop flag.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Starts the gateway on a free loopback port. `fallback` is what the PAC script returns
/// for every site that is not ChatGPT, for example `DIRECT` or the user's own proxy.
pub fn start(upstream: Upstream, fallback: &str) -> Result<Gateway, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("start local gateway: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("read local gateway port: {error}"))?
        .port();
    let stop = Arc::new(AtomicBool::new(false));
    let pac = Arc::new(pac_script(port, fallback));
    let upstream = Arc::new(upstream);
    let stop_flag = Arc::clone(&stop);
    thread::spawn(move || {
        for stream in listener.incoming() {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(stream) = stream {
                let upstream = Arc::clone(&upstream);
                let pac = Arc::clone(&pac);
                thread::spawn(move || {
                    let _ = handle_client(stream, &upstream, &pac);
                });
            }
        }
    });
    Ok(Gateway { port, stop })
}

pub fn pac_script(port: u16, fallback: &str) -> String {
    let domains = CHATGPT_DOMAINS
        .iter()
        .map(|domain| format!("\"{domain}\""))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"// Rune: only ChatGPT sign-in and service traffic uses the Rune route.
function FindProxyForURL(url, host) {{
  host = host.toLowerCase();
  if (isPlainHostName(host) || host === "localhost" || /^127\./.test(host)) return "DIRECT";
  var routed = [{domains}];
  for (var i = 0; i < routed.length; i++) {{
    var d = routed[i];
    if (host === d || (host.length > d.length && host.substring(host.length - d.length - 1) === "." + d)) {{
      return "PROXY 127.0.0.1:{port}; DIRECT";
    }}
  }}
  return "{fallback}";
}}
"#
    )
}

/// Opens `host:port` through the upstream proxy and returns the connected stream.
pub fn open(upstream: &Upstream, host: &str, port: u16) -> Result<TcpStream, OpenError> {
    let stream = match upstream {
        Upstream::Direct => connect_any(&format_host_port(host, port))?,
        Upstream::Http {
            address,
            credentials,
        } => {
            let mut stream = connect_any(address)?;
            http_connect(&mut stream, host, port, credentials.as_ref())?;
            stream
        }
        Upstream::Socks5 {
            address,
            credentials,
        } => {
            let mut stream = connect_any(address)?;
            socks5_connect(&mut stream, host, port, credentials.as_ref())?;
            stream
        }
    };
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(None);
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn connect_any(address: &str) -> Result<TcpStream, OpenError> {
    let addresses = address.to_socket_addrs().map_err(|error| {
        fail(
            OpenErrorKind::Unreachable,
            format!("resolve {address}: {error}"),
        )
    })?;
    let mut last = format!("no address for {address}");
    for candidate in addresses {
        match TcpStream::connect_timeout(&candidate, CONNECT_TIMEOUT) {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
                let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
                return Ok(stream);
            }
            Err(error) => last = format!("connect {candidate}: {error}"),
        }
    }
    Err(fail(OpenErrorKind::Unreachable, last))
}

fn http_connect(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    credentials: Option<&(String, String)>,
) -> Result<(), OpenError> {
    let target = format_host_port(host, port);
    let authorization = credentials
        .map(|(user, password)| {
            format!(
                "Proxy-Authorization: Basic {}\r\n",
                crate::base64_encode(format!("{user}:{password}").as_bytes())
            )
        })
        .unwrap_or_default();
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{authorization}\r\n");
    stream.write_all(request.as_bytes()).map_err(|error| {
        fail(
            OpenErrorKind::Unreachable,
            format!("send CONNECT to the proxy: {error}"),
        )
    })?;
    // Read the reply one byte at a time so no tunnelled byte is swallowed.
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            Ok(_) => {
                return Err(fail(
                    OpenErrorKind::Unreachable,
                    "the proxy closed the connection before answering",
                ))
            }
            Err(error) => {
                return Err(fail(
                    OpenErrorKind::Unreachable,
                    format!("read the proxy's answer: {error}"),
                ))
            }
        }
        if head.len() > MAX_HEADER {
            return Err(fail(OpenErrorKind::Refused, "the proxy's answer is too long"));
        }
    }
    let status_line = String::from_utf8_lossy(&head);
    let status_line = status_line.lines().next().unwrap_or_default().to_string();
    let code = status_line.split_whitespace().nth(1).unwrap_or_default();
    match code {
        "200" => Ok(()),
        "407" => Err(fail(
            OpenErrorKind::AuthRejected,
            "the proxy rejected the user name or password",
        )),
        _ => Err(fail(
            OpenErrorKind::Refused,
            format!("the proxy refused {target}: {status_line}"),
        )),
    }
}

fn socks5_connect(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    credentials: Option<&(String, String)>,
) -> Result<(), OpenError> {
    let io = |what: &str, error: io::Error| {
        fail(
            OpenErrorKind::Unreachable,
            format!("SOCKS5 {what}: {error}"),
        )
    };
    let greeting: &[u8] = if credentials.is_some() {
        &[5, 1, 2]
    } else {
        &[5, 1, 0]
    };
    stream.write_all(greeting).map_err(|e| io("greeting", e))?;
    let mut reply = [0_u8; 2];
    stream.read_exact(&mut reply).map_err(|e| io("greeting", e))?;
    match (reply, credentials) {
        ([5, 0], None) => {}
        ([5, 2], Some((user, password))) => {
            if user.len() > 255 || password.len() > 255 {
                return Err(fail(
                    OpenErrorKind::AuthRejected,
                    "SOCKS5 user name or password is too long",
                ));
            }
            let mut auth = vec![1, user.len() as u8];
            auth.extend(user.as_bytes());
            auth.push(password.len() as u8);
            auth.extend(password.as_bytes());
            stream.write_all(&auth).map_err(|e| io("sign-in", e))?;
            stream.read_exact(&mut reply).map_err(|e| io("sign-in", e))?;
            if reply[1] != 0 {
                return Err(fail(
                    OpenErrorKind::AuthRejected,
                    "the proxy rejected the user name or password",
                ));
            }
        }
        ([5, 0xff], _) | ([5, 2], None) | ([5, 0], Some(_)) => {
            return Err(fail(
                OpenErrorKind::AuthRejected,
                "the proxy does not accept this kind of sign-in",
            ))
        }
        _ => {
            return Err(fail(
                OpenErrorKind::Unreachable,
                "the endpoint is not a SOCKS5 proxy",
            ))
        }
    }
    let mut request = vec![5, 1, 0];
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend(ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend(ip.octets());
        }
        Err(_) => {
            if host.len() > 255 {
                return Err(fail(OpenErrorKind::Refused, "host name is too long"));
            }
            request.push(3);
            request.push(host.len() as u8);
            request.extend(host.as_bytes());
        }
    }
    request.extend(port.to_be_bytes());
    stream.write_all(&request).map_err(|e| io("connect", e))?;
    let mut head = [0_u8; 4];
    stream.read_exact(&mut head).map_err(|e| io("connect", e))?;
    if head[1] != 0 {
        return Err(fail(
            OpenErrorKind::Refused,
            format!(
                "the proxy refused {} (SOCKS5 reply {})",
                format_host_port(host, port),
                head[1]
            ),
        ));
    }
    let rest = match head[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut length = [0_u8; 1];
            stream.read_exact(&mut length).map_err(|e| io("connect", e))?;
            length[0] as usize + 2
        }
        _ => return Err(fail(OpenErrorKind::Refused, "unknown SOCKS5 address type")),
    };
    let mut skip = vec![0_u8; rest];
    stream.read_exact(&mut skip).map_err(|e| io("connect", e))?;
    Ok(())
}

fn handle_client(mut client: TcpStream, upstream: &Upstream, pac: &str) -> io::Result<()> {
    client.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let _ = client.set_nodelay(true);
    let mut first = [0_u8; 1];
    client.read_exact(&mut first)?;
    if first[0] == 5 {
        return socks5_inbound(client, upstream);
    }

    let mut head = vec![first[0]];
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(position) = find(&head, b"\r\n\r\n") {
            break position + 4;
        }
        if head.len() > MAX_HEADER {
            return respond(&mut client, "431 Request Header Fields Too Large", "text/plain", b"");
        }
        let read = client.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..read]);
    };
    let rest = head.split_off(header_end);
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = match split_authority(&target, 443) {
            Some(value) => value,
            None => return respond(&mut client, "400 Bad Request", "text/plain", b"bad target"),
        };
        let mut remote = match open(upstream, &host, port) {
            Ok(remote) => remote,
            Err(error) => {
                return respond(
                    &mut client,
                    "502 Bad Gateway",
                    "text/plain; charset=utf-8",
                    error.message.as_bytes(),
                )
            }
        };
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        if !rest.is_empty() {
            remote.write_all(&rest)?;
        }
        return relay(client, remote);
    }

    if target.starts_with('/') {
        if method == "GET" && target.split('?').next() == Some("/rune.pac") {
            return respond(
                &mut client,
                "200 OK",
                "application/x-ns-proxy-autoconfig",
                pac.as_bytes(),
            );
        }
        return respond(&mut client, "404 Not Found", "text/plain", b"not found");
    }

    let without_scheme = match target.strip_prefix("http://") {
        Some(value) => value,
        None => {
            return respond(
                &mut client,
                "400 Bad Request",
                "text/plain",
                b"only http:// targets and CONNECT are supported",
            )
        }
    };
    let (authority, path) = match without_scheme.find('/') {
        Some(index) => (&without_scheme[..index], &without_scheme[index..]),
        None => (without_scheme, "/"),
    };
    let (host, port) = match split_authority(authority, 80) {
        Some(value) => value,
        None => return respond(&mut client, "400 Bad Request", "text/plain", b"bad host"),
    };
    let mut forwarded = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|line| !line.is_empty()) {
        let name = line.split(':').next().unwrap_or_default().trim().to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive"
        ) {
            forwarded.push_str(line);
            forwarded.push_str("\r\n");
        }
    }
    // One origin per connection keeps a reused browser connection from reaching the wrong site.
    forwarded.push_str("Connection: close\r\n\r\n");
    let mut remote = match open(upstream, &host, port) {
        Ok(remote) => remote,
        Err(error) => {
            return respond(
                &mut client,
                "502 Bad Gateway",
                "text/plain; charset=utf-8",
                error.message.as_bytes(),
            )
        }
    };
    remote.write_all(forwarded.as_bytes())?;
    if !rest.is_empty() {
        remote.write_all(&rest)?;
    }
    relay(client, remote)
}

fn socks5_inbound(mut client: TcpStream, upstream: &Upstream) -> io::Result<()> {
    let mut count = [0_u8; 1];
    client.read_exact(&mut count)?;
    let mut methods = vec![0_u8; count[0] as usize];
    client.read_exact(&mut methods)?;
    if !methods.contains(&0) {
        return client.write_all(&[5, 0xff]);
    }
    client.write_all(&[5, 0])?;
    let mut head = [0_u8; 4];
    client.read_exact(&mut head)?;
    let host = match head[3] {
        1 => {
            let mut ip = [0_u8; 4];
            client.read_exact(&mut ip)?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        4 => {
            let mut ip = [0_u8; 16];
            client.read_exact(&mut ip)?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        3 => {
            let mut length = [0_u8; 1];
            client.read_exact(&mut length)?;
            let mut name = vec![0_u8; length[0] as usize];
            client.read_exact(&mut name)?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => return client.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]),
    };
    let mut port = [0_u8; 2];
    client.read_exact(&mut port)?;
    if head[1] != 1 {
        // Only CONNECT is offered; ChatGPT does not need UDP or BIND.
        return client.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]);
    }
    match open(upstream, &host, u16::from_be_bytes(port)) {
        Ok(remote) => {
            client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
            relay(client, remote)
        }
        Err(error) => {
            let code = if error.kind == OpenErrorKind::Refused { 2 } else { 5 };
            client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0])
        }
    }
}

fn split_authority(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(stripped) = authority.strip_prefix('[') {
        let end = stripped.find(']')?;
        let host = &stripped[..end];
        let port = match stripped[end + 1..].strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None => default_port,
        };
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Some((host.to_string(), port.parse().ok()?)),
        Some(_) => None,
        None if !authority.is_empty() => Some((authority.to_string(), default_port)),
        None => None,
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn respond(client: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    client.write_all(head.as_bytes())?;
    client.write_all(body)
}

fn relay(client: TcpStream, remote: TcpStream) -> io::Result<()> {
    // Long-lived streams (event streams, web sockets) may stay quiet for minutes.
    client.set_read_timeout(None)?;
    client.set_write_timeout(None)?;
    let mut client_reader = client.try_clone()?;
    let mut remote_writer = remote.try_clone()?;
    let upload = thread::spawn(move || {
        let _ = io::copy(&mut client_reader, &mut remote_writer);
        let _ = remote_writer.shutdown(Shutdown::Write);
    });
    let mut remote_reader = remote;
    let mut client_writer = client;
    let _ = io::copy(&mut remote_reader, &mut client_writer);
    let _ = client_writer.shutdown(Shutdown::Write);
    let _ = upload.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pac_routes_only_chatgpt_sites() {
        let pac = pac_script(4321, "DIRECT");
        assert!(pac.contains("\"chatgpt.com\""));
        assert!(pac.contains("PROXY 127.0.0.1:4321; DIRECT"));
        assert!(pac.contains("return \"DIRECT\";"));
    }

    #[test]
    fn authority_parsing() {
        assert_eq!(split_authority("chatgpt.com:443", 80), Some(("chatgpt.com".into(), 443)));
        assert_eq!(split_authority("example.com", 80), Some(("example.com".into(), 80)));
        assert_eq!(split_authority("[::1]:8080", 80), Some(("::1".into(), 8080)));
        assert_eq!(split_authority(":443", 80), None);
    }
}
