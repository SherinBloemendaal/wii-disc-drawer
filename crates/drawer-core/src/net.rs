//! Downloads over HTTP, behind a small trait so the code that uses them is tested without a
//! network.
//!
//! Every request names this tool in its User-Agent, with the address of the project and no
//! personal data, and [`Client`] keeps a pause between requests so the services it talks to are
//! not flooded.

use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use ureq::tls::{TlsConfig, TlsProvider};

/// The User-Agent of every request: the tool, its version and where it lives.
pub const USER_AGENT: &str = concat!(
    "WiiDiscDrawer/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/SherinBloemendaal/wii-disc-drawer)"
);

/// Something that fetches a URL.
pub trait Http {
    /// Fetches `url` and returns the body. A body larger than `max_bytes` is an error.
    fn get(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, HttpError>;
}

/// What can go wrong with a download.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    /// The server says the file does not exist (HTTP 404).
    #[error("{0} was not found on the server")]
    NotFound(String),
    /// The server answered with another error status.
    #[error("{url} answered with HTTP {status}")]
    Status {
        /// The URL.
        url: String,
        /// The HTTP status.
        status: u16,
    },
    /// The body was larger than allowed.
    #[error("{url} is larger than {limit} bytes")]
    TooLarge {
        /// The URL.
        url: String,
        /// The limit.
        limit: u64,
    },
    /// No answer: no network, a DNS or TLS failure, or a timeout.
    #[error("cannot download {url}: {message}")]
    Transport {
        /// The URL.
        url: String,
        /// What went wrong.
        message: String,
    },
}

/// Fetches `url`, giving `Ok(None)` when the server has nothing there (404 or 410).
pub fn get_if_found(
    http: &dyn Http,
    url: &str,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, HttpError> {
    match http.get(url, max_bytes) {
        Ok(body) => Ok(Some(body)),
        Err(HttpError::NotFound(_) | HttpError::Status { status: 410, .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The real HTTP client: HTTPS with the system's TLS, a timeout, and a pause between requests.
pub struct Client {
    agent: ureq::Agent,
    min_interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl Client {
    /// A client that waits at least `min_interval` between the start of two requests.
    pub fn new(min_interval: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
            .build()
            .into();
        Client { agent, min_interval, last: Mutex::new(None) }
    }

    fn wait_turn(&self) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = *last {
            let since = at.elapsed();
            if since < self.min_interval {
                thread::sleep(self.min_interval - since);
            }
        }
        *last = Some(Instant::now());
    }
}

impl Http for Client {
    fn get(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, HttpError> {
        self.wait_turn();
        let transport =
            |e: ureq::Error| HttpError::Transport { url: url.to_string(), message: e.to_string() };
        let mut response = self.agent.get(url).call().map_err(transport)?;
        let status = response.status().as_u16();
        if status == 404 {
            return Err(HttpError::NotFound(url.to_string()));
        }
        if !(200..300).contains(&status) {
            return Err(HttpError::Status { url: url.to_string(), status });
        }
        // Read one byte past the limit, so a body of exactly the limit passes and a larger one
        // is told apart from a transport error.
        let body = response
            .body_mut()
            .with_config()
            .limit(max_bytes.saturating_add(1))
            .read_to_vec()
            .map_err(transport)?;
        if body.len() as u64 > max_bytes {
            return Err(HttpError::TooLarge { url: url.to_string(), limit: max_bytes });
        }
        Ok(body)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A fake [`Http`] for tests: answers from a table and records what was asked.

    use std::{cell::RefCell, collections::HashMap};

    use super::{Http, HttpError};

    #[derive(Default)]
    pub struct FakeHttp {
        pub files: HashMap<String, Vec<u8>>,
        pub asked: RefCell<Vec<String>>,
    }

    impl FakeHttp {
        pub fn with(mut self, url: &str, body: impl Into<Vec<u8>>) -> Self {
            self.files.insert(url.to_string(), body.into());
            self
        }
    }

    impl Http for FakeHttp {
        fn get(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, HttpError> {
            self.asked.borrow_mut().push(url.to_string());
            let body = self.files.get(url).ok_or_else(|| HttpError::NotFound(url.to_string()))?;
            if body.len() as u64 > max_bytes {
                return Err(HttpError::TooLarge { url: url.to_string(), limit: max_bytes });
            }
            Ok(body.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_names_the_tool_and_nothing_personal() {
        assert!(USER_AGENT.starts_with("WiiDiscDrawer/"));
        assert!(USER_AGENT.contains("github.com/SherinBloemendaal/wii-disc-drawer"));
        assert!(!USER_AGENT.contains('@'));
    }

    #[test]
    fn client_keeps_its_pause_between_requests() {
        let client = Client::new(Duration::from_millis(150));
        let start = Instant::now();
        client.wait_turn();
        client.wait_turn();
        client.wait_turn();
        assert!(start.elapsed() >= Duration::from_millis(300));
    }
}
