//! Blocking HTTPS (ureq + rustls, statically linked: nothing from the TV's old OpenSSL).

use std::io::Read;
use std::time::Duration;

pub type Agent = ureq::Agent;

const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub fn strip_query(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

pub fn sanitize_error(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            anyhow::anyhow!("HTTP {code}: {}", body.chars().take(200).collect::<String>())
        }
        ureq::Error::Transport(t) => {
            let mut msg = String::new();
            if let Some(url) = t.url() {
                msg.push_str(strip_query(&url.to_string()));
                msg.push_str(": ");
            }
            msg.push_str(&t.kind().to_string());
            if let Some(m) = t.message() {
                msg.push_str(": ");
                msg.push_str(m);
            }
            if let Some(src) = std::error::Error::source(&t) {
                msg.push_str(": ");
                msg.push_str(&src.to_string());
            }
            anyhow::anyhow!("{msg}")
        }
    }
}

pub fn agent(user_agent: &str) -> Agent {
    ureq::AgentBuilder::new()
        .user_agent(user_agent)
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(10))
        .timeout_write(Duration::from_secs(10))
        .max_idle_connections_per_host(4)
        .build()
}

pub fn get_bytes(a: &Agent, url: &str) -> anyhow::Result<Vec<u8>> {
    match a.get(url).call() {
        Ok(r) => {
            let mut v = Vec::new();
            r.into_reader().take(MAX_BYTES + 1).read_to_end(&mut v)?;
            anyhow::ensure!(v.len() as u64 <= MAX_BYTES, "response exceeds {MAX_BYTES} bytes");
            Ok(v)
        }
        Err(ureq::Error::Status(code, _)) => anyhow::bail!("HTTP {code}"),
        Err(e) => Err(sanitize_error(e)),
    }
}

pub fn get_text(a: &Agent, url: &str) -> anyhow::Result<String> {
    match a.get(url).call() {
        Ok(r) => Ok(r.into_string()?),
        Err(e) => Err(sanitize_error(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_query_removes_signed_params() {
        assert_eq!(strip_query("https://usher.ttvnw.net/vod/1.m3u8?nauth=SECRET&nauthsig=SIG"), "https://usher.ttvnw.net/vod/1.m3u8");
        assert_eq!(strip_query("https://usher.ttvnw.net/api/channel/hls/x.m3u8?token=SECRET&sig=SIG"), "https://usher.ttvnw.net/api/channel/hls/x.m3u8");
        assert_eq!(strip_query("https://example.com/a.m3u8"), "https://example.com/a.m3u8");
    }

    #[test]
    fn sanitize_error_hides_query_in_transport_errors() {
        let a = agent("test");
        let err = get_text(&a, "bad://usher.ttvnw.net/vod/1.m3u8?nauth=SECRET_TOK&nauthsig=SECRET_SIG").unwrap_err();
        let msg = format!("{err:#}");
        assert!(!msg.contains("SECRET_TOK"), "leaked token in: {msg}");
        assert!(!msg.contains("SECRET_SIG"), "leaked sig in: {msg}");
        assert!(!msg.contains("nauth="), "leaked query key in: {msg}");
        assert!(msg.contains("usher.ttvnw.net/vod/1.m3u8") || msg.contains("Unknown Scheme"), "unexpected msg: {msg}");
    }
}
