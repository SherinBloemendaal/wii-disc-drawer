//! Fetching from GameTDB over HTTP, behind a small trait so everything else is tested without
//! the network.

use std::time::{Duration, Instant};

use ureq::tls::{TlsConfig, TlsProvider};

use crate::{Error, Result};

/// Something that fetches a URL. The real one is [`HttpFetcher`]; tests use a fake.
pub trait Fetch {
    /// Fetches `url`. Gives `Ok(None)` when the server has nothing there (404), and refuses a
    /// body larger than `limit` bytes.
    fn get(&mut self, url: &str, limit: u64) -> Result<Option<Vec<u8>>>;
}

/// The User-Agent of every request: the tool's name, version and home page, nothing about the
/// user.
pub fn user_agent() -> String {
    format!(
        "WiiDiscDrawer/{} (+https://github.com/SherinBloemendaal/wii-disc-drawer)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Fetches over HTTPS with the system's TLS.
pub struct HttpFetcher {
    agent: ureq::Agent,
}

impl HttpFetcher {
    /// A fetcher with the tool's User-Agent and a time limit of two minutes per request.
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .user_agent(user_agent())
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
            .build();
        HttpFetcher { agent: ureq::Agent::new_with_config(config) }
    }
}

impl Default for HttpFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Fetch for HttpFetcher {
    fn get(&mut self, url: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut response =
            self.agent.get(url).call().map_err(|e| Error::Network(format!("{url}: {e}")))?;
        match response.status().as_u16() {
            200 => {}
            404 | 410 => return Ok(None),
            code => return Err(Error::Network(format!("{url}: the server answered {code}"))),
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|e| Error::Network(format!("{url}: {e}")))?;
        Ok(Some(body))
    }
}

/// Keeps requests at least `interval` apart, so a run over a big collection stays polite to
/// GameTDB.
#[derive(Debug)]
pub struct RateLimiter {
    interval: Duration,
    last: Option<Instant>,
}

impl RateLimiter {
    /// Time between requests that GameTDB's cover server is asked for.
    pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(500);

    /// A limiter with this time between requests.
    pub fn new(interval: Duration) -> Self {
        RateLimiter { interval, last: None }
    }

    /// Waits until the next request may go out, and counts it as sent.
    pub fn wait(&mut self) {
        if let Some(last) = self.last {
            let since = last.elapsed();
            if since < self.interval {
                std::thread::sleep(self.interval - since);
            }
        }
        self.last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_names_the_tool_only() {
        let ua = user_agent();
        assert!(ua.starts_with("WiiDiscDrawer/"));
        assert!(ua.contains("github.com/SherinBloemendaal/wii-disc-drawer"));
    }

    #[test]
    fn rate_limiter_spaces_requests() {
        let mut limiter = RateLimiter::new(Duration::from_millis(30));
        let start = Instant::now();
        limiter.wait();
        limiter.wait();
        limiter.wait();
        assert!(start.elapsed() >= Duration::from_millis(60));
    }
}
