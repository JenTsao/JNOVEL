use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use reqwest::header::{
    ACCEPT_LANGUAGE, COOKIE, HeaderMap, HeaderName, HeaderValue, REFERER, USER_AGENT,
};
use reqwest::{Client, Method, Proxy, Response};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::encoding::decode_html_bytes;
use crate::error::SourceError;
use crate::security::validate_outbound_url;

const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36",
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0",
];

static UA_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct HttpClientConfig {
    pub timeout_ms: u64,
    pub max_retries: u32,
    pub retry_min_interval_ms: u64,
    pub retry_max_interval_ms: u64,
    pub proxy_url: Option<String>,
    pub ignore_ssl: bool,
    pub allow_private_network: bool,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            timeout_ms: 15_000,
            max_retries: 3,
            retry_min_interval_ms: 400,
            retry_max_interval_ms: 2_500,
            proxy_url: None,
            ignore_ssl: false,
            allow_private_network: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TextResponse {
    pub final_url: String,
    pub status: u16,
    pub body: String,
    pub detected_encoding: String,
}

#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    cfg: HttpClientConfig,
}

impl HttpClient {
    pub fn new(cfg: HttpClientConfig) -> Result<Self, SourceError> {
        let mut builder = Client::builder()
            .timeout(Duration::from_millis(cfg.timeout_ms.max(1_000)))
            .connect_timeout(Duration::from_millis(cfg.timeout_ms.clamp(1_000, 10_000)))
            .pool_max_idle_per_host(8)
            .tcp_keepalive(Duration::from_secs(30))
            .cookie_store(true)
            .gzip(true)
            .brotli(true)
            .deflate(true)
            .danger_accept_invalid_certs(cfg.ignore_ssl);

        if let Some(proxy_str) = cfg.proxy_url.as_deref().filter(|s| !s.trim().is_empty()) {
            let proxy = Proxy::all(proxy_str)
                .map_err(|e| SourceError::Config(format!("invalid proxy URL: {e}")))?;
            builder = builder.proxy(proxy);
        }

        let client = builder
            .build()
            .map_err(|e| SourceError::Network(format!("failed to build HTTP client: {e}")))?;
        Ok(Self { client, cfg })
    }

    pub fn allow_private_network(&self) -> bool {
        self.cfg.allow_private_network
    }

    pub fn next_user_agent() -> &'static str {
        let idx = UA_SEQ.fetch_add(1, Ordering::Relaxed) as usize;
        USER_AGENTS[idx % USER_AGENTS.len()]
    }

    /// Deterministically picks a User-Agent from a seed (e.g. `book_id`) so all requests
    /// for the same book present a consistent client fingerprint.
    pub fn user_agent_for_seed(seed: &str) -> &'static str {
        let mut hash: u64 = 14695981039346656037;
        for b in seed.bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(1099511628211);
        }
        USER_AGENTS[(hash as usize) % USER_AGENTS.len()]
    }

    /// Resolves short links step-by-step with strict SSRF IP validation and host allowlisting
    /// on every redirect hop (max 5 hops).
    pub async fn resolve_short_link(&self, initial_url: &str) -> Result<String, SourceError> {
        use crate::input::is_allowed_short_link_host;

        static NO_REDIRECT_CLIENTS: OnceLock<Mutex<HashMap<(u64, bool), Client>>> = OnceLock::new();
        let timeout_ms = self.cfg.timeout_ms.clamp(2_000, 10_000);
        let key = (timeout_ms, self.cfg.ignore_ssl);
        let no_redirect = {
            let map = NO_REDIRECT_CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
            let mut guard = map
                .lock()
                .map_err(|_| SourceError::Internal("redirect client lock poisoned".to_string()))?;
            if let Some(existing) = guard.get(&key) {
                existing.clone()
            } else {
                let built = Client::builder()
                    .timeout(Duration::from_millis(timeout_ms))
                    .redirect(reqwest::redirect::Policy::none())
                    .danger_accept_invalid_certs(self.cfg.ignore_ssl)
                    .build()
                    .map_err(|e| {
                        SourceError::Network(format!("failed to build redirect client: {e}"))
                    })?;
                guard.insert(key, built.clone());
                built
            }
        };

        let mut current = initial_url.trim().to_string();
        for _ in 0..5 {
            if !self.cfg.allow_private_network && !is_allowed_short_link_host(&current) {
                return Err(SourceError::SecurityViolation(format!(
                    "short-link host not in allowlist: {current}"
                )));
            }
            let validated = validate_outbound_url(&current, self.cfg.allow_private_network)?;
            let resp = no_redirect
                .get(validated.clone())
                .header(USER_AGENT, Self::user_agent_for_seed(&current))
                .send()
                .await
                .map_err(|e| SourceError::Network(e.to_string()))?;

            if !resp.status().is_redirection() {
                return Ok(current);
            }
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Ok(current);
            };
            let next = validated
                .join(loc)
                .map_err(|e| SourceError::InvalidInput(format!("invalid redirect target: {e}")))?
                .to_string();
            if next == current {
                return Ok(current);
            }
            current = next;
        }
        Ok(current)
    }

    pub fn jitter_delay_ms(min_ms: u64, max_ms: u64, seed: u64) -> u64 {
        if max_ms <= min_ms {
            return min_ms;
        }
        let span = max_ms - min_ms + 1;
        let mixed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        min_ms + (mixed % span)
    }

    fn build_headers(
        url: &str,
        extra_headers: &[(String, String)],
        cookie: Option<&str>,
    ) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Ok(v) = HeaderValue::from_str(Self::next_user_agent()) {
            headers.insert(USER_AGENT, v);
        }
        headers.insert(
            ACCEPT_LANGUAGE,
            HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
        );
        if let Ok(parsed) = url::Url::parse(url)
            && let Some(host) = parsed.host_str()
            && let Ok(v) = HeaderValue::from_str(&format!("{}://{}/", parsed.scheme(), host))
        {
            headers.insert(REFERER, v);
        }
        if let Some(c) = cookie.filter(|s| !s.trim().is_empty())
            && let Ok(v) = HeaderValue::from_str(c)
        {
            headers.insert(COOKIE, v);
        }
        for (k, v) in extra_headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                headers.insert(name, val);
            }
        }
        headers
    }

    async fn send_once(
        &self,
        method: Method,
        url: &str,
        form: Option<&[(String, String)]>,
        headers: HeaderMap,
    ) -> Result<Response, SourceError> {
        let validated = validate_outbound_url(url, self.cfg.allow_private_network)?;
        let mut req = self.client.request(method, validated).headers(headers);
        if let Some(fields) = form {
            req = req.form(fields);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| SourceError::Network(e.to_string()))?;

        // Re-validate final URL after redirects to defeat SSRF redirect bypasses.
        let _ = validate_outbound_url(resp.url().as_str(), self.cfg.allow_private_network)?;
        Ok(resp)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_text(
        &self,
        method: Method,
        url: &str,
        form: Option<&[(String, String)]>,
        extra_headers: &[(String, String)],
        cookie: Option<&str>,
        explicit_encoding: Option<&str>,
        rate_limit_markers: &[String],
        cancel: Option<&CancellationToken>,
    ) -> Result<TextResponse, SourceError> {
        let attempts = self.cfg.max_retries.saturating_add(1);
        let mut last_err = SourceError::Network("request failed".to_string());

        for attempt in 0..attempts {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(SourceError::Cancelled);
            }

            let headers = Self::build_headers(url, extra_headers, cookie);
            match self.send_once(method.clone(), url, form, headers).await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let final_url = resp.url().to_string();
                    let ct = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.to_string());
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|e| SourceError::Network(e.to_string()))?;
                    let (body, detected_encoding) =
                        decode_html_bytes(&bytes, explicit_encoding, ct.as_deref());

                    if status == 429 || status == 503 {
                        last_err =
                            SourceError::RateLimited(format!("HTTP {status} from {final_url}"));
                    } else if status >= 400 {
                        last_err = SourceError::Network(format!("HTTP {status} from {final_url}"));
                        if status < 500 && status != 403 && status != 408 {
                            return Err(last_err);
                        }
                    } else if rate_limit_markers
                        .iter()
                        .any(|marker| !marker.is_empty() && body.contains(marker))
                    {
                        last_err = SourceError::RateLimited(format!(
                            "soft rate-limit marker matched on {final_url}"
                        ));
                    } else {
                        return Ok(TextResponse {
                            final_url,
                            status,
                            body,
                            detected_encoding,
                        });
                    }
                }
                Err(SourceError::SecurityViolation(msg)) => {
                    return Err(SourceError::SecurityViolation(msg));
                }
                Err(SourceError::InvalidInput(msg)) => {
                    return Err(SourceError::InvalidInput(msg));
                }
                Err(err) => {
                    last_err = err;
                }
            }

            if attempt + 1 < attempts {
                let base = self
                    .cfg
                    .retry_min_interval_ms
                    .saturating_mul(1u64 << attempt.min(4));
                let capped = base.min(
                    self.cfg
                        .retry_max_interval_ms
                        .max(self.cfg.retry_min_interval_ms),
                );
                let wait_ms = Self::jitter_delay_ms(
                    self.cfg.retry_min_interval_ms,
                    capped,
                    UA_SEQ.load(Ordering::Relaxed).wrapping_add(attempt as u64),
                );
                tokio::select! {
                    _ = sleep(Duration::from_millis(wait_ms)) => {}
                    _ = async {
                        if let Some(tok) = cancel {
                            tok.cancelled().await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => return Err(SourceError::Cancelled),
                }
            }
        }

        Err(last_err)
    }

    pub async fn fetch_bytes(
        &self,
        url: &str,
        max_bytes: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<u8>, SourceError> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(SourceError::Cancelled);
        }
        let headers = Self::build_headers(url, &[], None);
        let resp = self.send_once(Method::GET, url, None, headers).await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(SourceError::Network(format!(
                "HTTP {status} fetching {url}"
            )));
        }
        if let Some(len) = resp.content_length()
            && len as usize > max_bytes
        {
            return Err(SourceError::Archive(format!(
                "response exceeds max size limit ({len} > {max_bytes})"
            )));
        }

        use futures_util::StreamExt;
        let mut out = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(SourceError::Cancelled);
            }
            let bytes = chunk.map_err(|e| SourceError::Network(e.to_string()))?;
            if out.len().saturating_add(bytes.len()) > max_bytes {
                return Err(SourceError::Archive(format!(
                    "download stream exceeded max size limit ({max_bytes} bytes)"
                )));
            }
            out.extend_from_slice(&bytes);
        }
        Ok(out)
    }

    pub async fn probe_latency_ms(&self, url: &str) -> Result<u64, SourceError> {
        let start = std::time::Instant::now();
        let headers = Self::build_headers(url, &[], None);
        let resp = self.send_once(Method::HEAD, url, None, headers).await;
        match resp {
            Ok(_) => Ok(start.elapsed().as_millis() as u64),
            Err(SourceError::SecurityViolation(m)) => Err(SourceError::SecurityViolation(m)),
            Err(_) => {
                // Fallback to GET for servers rejecting HEAD.
                let headers = Self::build_headers(url, &[], None);
                let _ = self.send_once(Method::GET, url, None, headers).await?;
                Ok(start.elapsed().as_millis() as u64)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClientCacheKey {
    timeout_ms: u64,
    proxy_url: Option<String>,
    ignore_ssl: bool,
    allow_private_network: bool,
}

/// Thread-safe per-source `HttpClient` pool preserving TCP/TLS keep-alive connections,
/// HTTP/2 multiplexing, and session cookies across chapters (avoiding per-request client rebuilds).
#[derive(Default)]
pub struct HttpClientPool {
    clients: Mutex<HashMap<ClientCacheKey, HttpClient>>,
}

impl HttpClientPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_or_create(&self, cfg: HttpClientConfig) -> Result<HttpClient, SourceError> {
        let key = ClientCacheKey {
            timeout_ms: cfg.timeout_ms.max(1_000),
            proxy_url: cfg.proxy_url.clone().filter(|s| !s.trim().is_empty()),
            ignore_ssl: cfg.ignore_ssl,
            allow_private_network: cfg.allow_private_network,
        };
        let mut guard = self
            .clients
            .lock()
            .map_err(|_| SourceError::Internal("http client pool lock poisoned".to_string()))?;
        if let Some(existing) = guard.get(&key) {
            return Ok(existing.clone());
        }
        let client = HttpClient::new(cfg)?;
        guard.insert(key, client.clone());
        Ok(client)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.clients.lock().map(|g| g.len()).unwrap_or(0)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_client_pool_reuses_matching_configs() {
        let pool = HttpClientPool::new();
        let _c1 = pool.get_or_create(HttpClientConfig::default()).unwrap();
        let _c2 = pool.get_or_create(HttpClientConfig::default()).unwrap();
        assert_eq!(pool.len(), 1);

        let _c3 = pool
            .get_or_create(HttpClientConfig {
                timeout_ms: 5_000,
                ..HttpClientConfig::default()
            })
            .unwrap();
        assert_eq!(pool.len(), 2);
    }
}
