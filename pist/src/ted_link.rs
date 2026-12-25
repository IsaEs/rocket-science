//! Optional link to a local ted daemon: when a service dies, pist tells ted so a workflow
//! listening to `pist.service_crashed` can react (e.g. prepare an error analysis).
//!
//! Off unless `[ted] url_file` is set. ted writes `daemon.url` (`http://127.0.0.1:PORT/#token=...`)
//! into its state folder. Only loopback addresses are used, nothing waits for ted, and a
//! failure is only a message on stderr.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

/// `(host:port, token)` from the text of ted's `daemon.url`; loopback only.
pub fn parse_daemon_url(text: &str) -> Option<(String, String)> {
    let line = text.lines().find(|l| l.contains("://"))?.trim();
    let rest = line.strip_prefix("http://")?;
    let (authority, tail) = rest.split_once('/')?;
    let token = tail.split("token=").nth(1)?.split(['&', '#', ' ']).next()?;
    let (host, port) = authority.rsplit_once(':')?;
    port.parse::<u16>().ok()?;
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") || token.is_empty() {
        return None;
    }
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some((authority.to_string(), token.to_string()))
}

fn json_string(text: &str) -> String {
    serde_json::Value::String(text.to_string()).to_string()
}

/// The HTTP request that triggers `pist.service_crashed`.
pub fn request(
    authority: &str,
    token: &str,
    profile: &str,
    service: &str,
    detail: &str,
    at: u64,
) -> String {
    let body = format!(
        r#"{{"trigger":"pist.service_crashed","inputs":{{"profile":{},"service":{},"detail":{},"at":"{at}"}}}}"#,
        json_string(profile),
        json_string(service),
        json_string(detail),
    );
    format!(
        "POST /api/workflow/trigger HTTP/1.1\r\nHost: {authority}\r\nOrigin: http://{authority}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Tells ted that `service` stopped. Returns at once; the request runs on its own thread.
pub fn notify_crash(url_file: &Path, profile: &str, service: &str, detail: &str) {
    let url_file = url_file.to_path_buf();
    let (profile, service, detail) = (profile.to_string(), service.to_string(), detail.to_string());
    std::thread::spawn(move || {
        let Ok(text) = std::fs::read_to_string(&url_file) else {
            return;
        };
        let Some((authority, token)) = parse_daemon_url(&text) else {
            eprintln!(
                "ted_link: {} has no usable loopback address",
                url_file.display()
            );
            return;
        };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let Some(addr) = authority.to_socket_addrs().ok().and_then(|mut a| a.next()) else {
            return;
        };
        if let Err(e) = send(
            addr,
            &request(&authority, &token, &profile, &service, &detail, at),
        ) {
            eprintln!("ted_link: ted did not accept the trigger: {e}");
        }
    });
}

fn send(addr: SocketAddr, request: &str) -> std::io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(request.as_bytes())?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    // 404 means no workflow listens, which is fine; only refusals are worth a message.
    let status = reply.split_whitespace().nth(1).unwrap_or("");
    if status.starts_with('2') || status == "404" {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("HTTP {status}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_loopback_urls_with_a_token() {
        let ok = parse_daemon_url("http://127.0.0.1:7878/#token=abc-123_X\n").unwrap();
        assert_eq!(ok, ("127.0.0.1:7878".to_string(), "abc-123_X".to_string()));
        assert!(parse_daemon_url("http://example.com:7878/#token=abc").is_none());
        assert!(parse_daemon_url("http://127.0.0.1:7878/").is_none());
        assert!(
            parse_daemon_url("http://127.0.0.1:7878/#token=a b\"c").map(|t| t.1)
                == Some("a".into())
        );
        assert!(parse_daemon_url("http://127.0.0.1:x/#token=abc").is_none());
    }

    #[test]
    fn request_escapes_values_and_names_the_trigger() {
        let r = request("127.0.0.1:1", "t", "PROJ-1", "svc", "exit \"1\"\nline", 5);
        assert!(r.starts_with("POST /api/workflow/trigger HTTP/1.1\r\n"));
        assert!(r.contains("X-Ted-Token: t\r\n"));
        // ted refuses a POST whose Origin is not its own loopback authority.
        assert!(r.contains("Host: 127.0.0.1:1\r\nOrigin: http://127.0.0.1:1\r\n"));
        let body = r.split("\r\n\r\n").nth(1).unwrap();
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["trigger"], "pist.service_crashed");
        assert_eq!(v["inputs"]["detail"], "exit \"1\"\nline");
        assert!(r.contains(&format!("Content-Length: {}", body.len())));
    }

    #[test]
    fn posts_to_a_local_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        send(
            addr,
            &request(&addr.to_string(), "tok", "p", "svc", "died", 1),
        )
        .unwrap();
        assert!(server.join().unwrap().contains("X-Ted-Token: tok"));
    }
}
