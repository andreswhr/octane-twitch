//! Blocking HTTPS (ureq + rustls, statically linked: nothing from the TV's old OpenSSL).

use std::time::Duration;

pub type Agent = ureq::Agent;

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
            std::io::Read::read_to_end(&mut r.into_reader(), &mut v)?;
            Ok(v)
        }
        Err(ureq::Error::Status(code, _)) => anyhow::bail!("HTTP {code}"),
        Err(e) => Err(e.into()),
    }
}

pub fn get_text(a: &Agent, url: &str) -> anyhow::Result<String> {
    match a.get(url).call() {
        Ok(r) => Ok(r.into_string()?),
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            anyhow::bail!("HTTP {code}: {}", body.chars().take(200).collect::<String>())
        }
        Err(e) => Err(e.into()),
    }
}
