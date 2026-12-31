//! Pooled transport and session ownership.

mod request;
mod response;

use crate::{CancellationToken, Error, Failure, Method, Result, Url, cookies::Jar};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

pub use request::Request;
pub use response::{Redirect, Response};

/// A reusable transport. Clones share a connection pool and never share a cookie jar by default.
#[derive(Clone)]
pub struct Client {
    inner: reqwest::Client,
    config: Arc<Config>,
}

struct Config {
    timeout: Duration,
    redirect_limit: usize,
    byte_limit: usize,
    cookie_capacity: usize,
    proxy: bool,
}

/// Configure a pool. Separate clients form separate proxy and trust boundaries.
#[must_use = "call build to construct the HTTP client"]
pub struct ClientBuilder {
    config: Config,
    connect_timeout: Duration,
    pool_timeout: Duration,
    idle_per_host: usize,
    roots: Vec<Vec<u8>>,
    proxy: Option<String>,
}

impl Default for ClientBuilder {
    fn default() -> Self {
        Self {
            config: Config {
                timeout: Duration::from_secs(30),
                redirect_limit: 10,
                byte_limit: 16 * 1024 * 1024,
                cookie_capacity: 1024,
                proxy: false,
            },
            connect_timeout: Duration::from_secs(10),
            pool_timeout: Duration::from_secs(90),
            idle_per_host: 8,
            roots: Vec::new(),
            proxy: None,
        }
    }
}

impl ClientBuilder {
    /// Set the total budget for redirects, headers and body reads.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = timeout;
        self
    }

    /// Set the time allowed for each connection attempt within the total budget.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Limit idle sockets per host and how long they may stay idle.
    pub fn idle_pool(mut self, per_host: usize, timeout: Duration) -> Self {
        self.idle_per_host = per_host;
        self.pool_timeout = timeout;
        self
    }

    /// Set a redirect limit. Zero returns the first response without following.
    pub fn redirect_limit(mut self, count: usize) -> Self {
        self.config.redirect_limit = count;
        self
    }

    /// Set the maximum decoded response size. Applies to streaming and buffered reads.
    pub fn byte_limit(mut self, bytes: usize) -> Self {
        self.config.byte_limit = bytes;
        self
    }

    /// Bound live cookies in each session. Additional cookies produce a reported issue.
    pub fn cookie_capacity(mut self, count: usize) -> Self {
        self.config.cookie_capacity = count;
        self
    }

    /// Route all requests through an explicit HTTP or HTTPS proxy.
    /// Without this setting the client connects directly and ignores environment proxies.
    pub fn proxy(mut self, url: impl Into<String>) -> Self {
        self.proxy = Some(url.into());
        self
    }

    /// Add one or more PEM-encoded certificates alongside the WebPKI roots.
    /// Each call must supply at least one certificate. Validation occurs at build time.
    pub fn add_root_pem(mut self, pem: impl Into<Vec<u8>>) -> Self {
        self.roots.push(pem.into());
        self
    }

    /// Build the pool without connecting to a server.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for invalid settings, proxy URLs or certificates.
    pub fn build(mut self) -> Result<Client> {
        for duration in [self.config.timeout, self.connect_timeout, self.pool_timeout] {
            crate::deadline::Deadline::after(duration)?;
        }
        // Cargo can unify reqwest features with a caller that enables native
        // TLS or system trust. Keep this client's declared trust boundary.
        let mut inner = reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .tls_built_in_webpki_certs(true)
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .connect_timeout(self.connect_timeout)
            .pool_max_idle_per_host(self.idle_per_host)
            .pool_idle_timeout(self.pool_timeout);
        if let Some(proxy) = self.proxy {
            let url = Url::parse(&proxy).map_err(|_| Error::Invalid("proxy"))?;
            if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
                return Err(Error::Invalid("proxy"));
            }
            inner = inner.proxy(reqwest::Proxy::all(url).map_err(|_| Error::Invalid("proxy"))?);
            self.config.proxy = true;
        }
        for pem in self.roots {
            let certificates = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|_| Error::Invalid("root certificate"))?;
            if certificates.is_empty() {
                return Err(Error::Invalid("root certificate"));
            }
            for cert in certificates {
                inner = inner.add_root_certificate(cert);
            }
        }
        Ok(Client {
            inner: inner
                .build()
                .map_err(|_| Error::Invalid("client configuration"))?,
            config: Arc::new(self.config),
        })
    }
}

impl Client {
    /// Construct a default pool. No network I/O occurs.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] if the TLS client cannot be built.
    pub fn new() -> Result<Self> {
        Self::builder().build()
    }

    /// Customize connection and session defaults.
    pub fn builder() -> ClientBuilder {
        ClientBuilder::default()
    }

    /// Start an independent session with an empty cookie store.
    ///
    /// Cloning an existing session shares its cookies and cancellation.
    ///
    /// # Examples
    /// ```
    /// use umbrarum::Client;
    ///
    /// fn main() -> umbrarum::Result<()> {
    ///     let client = Client::new()?;
    ///     let first = client.session();
    ///     let second = client.session();
    ///     first.clone().close();
    ///     assert!(first.cancellation().is_cancelled());
    ///     assert!(!second.cancellation().is_cancelled());
    ///     Ok(())
    /// }
    /// ```
    pub fn session(&self) -> HttpSession {
        HttpSession {
            client: self.clone(),
            cookies: Arc::new(Mutex::new(Jar::new(self.config.cookie_capacity))),
            cancel: CancellationToken::new(),
        }
    }
}

/// A cookie store and cancellation scope over a [`Client`] pool.
///
/// Cloning this handle intentionally shares the session. Call [`Client::session`]
/// again for a different identity.
#[derive(Clone)]
pub struct HttpSession {
    client: Client,
    cookies: Arc<Mutex<Jar>>,
    cancel: CancellationToken,
}

impl HttpSession {
    pub(crate) fn jar(&self) -> Result<MutexGuard<'_, Jar>> {
        self.cookies
            .lock()
            .map_err(|_| Error::Unexpected("cookie store"))
    }

    /// Build a request with an explicit HTTP method.
    pub fn request(&self, method: Method, url: impl AsRef<str>) -> Request {
        Request::new(self.clone(), method, url.as_ref())
    }

    /// Build a GET request.
    pub fn get(&self, url: impl AsRef<str>) -> Request {
        self.request(Method::GET, url)
    }

    /// Build a POST request.
    pub fn post(&self, url: impl AsRef<str>) -> Request {
        self.request(Method::POST, url)
    }

    /// A token that cancels all current and future requests on this session.
    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Signal all session requests, including active body reads, to stop.
    /// Other sessions continue using the underlying transport.
    pub fn close(&self) {
        self.cancel.cancel();
    }

    /// Discard this session's cookies without changing the underlying pool.
    ///
    /// # Errors
    /// Returns [`Error::Unexpected`] if the cookie store is unavailable.
    pub fn clear_cookies(&self) -> Result<()> {
        *self.jar()? = Jar::new(self.client.config.cookie_capacity);
        Ok(())
    }
}

// The session always provides cancellation. Poll a second token only
// when supplied. Pin the transport at the call site and this wrapper here
// to keep the suspended request and body futures small.
async fn run_http<T>(
    deadline: crate::deadline::Deadline,
    session: &CancellationToken,
    request: Option<&CancellationToken>,
    phase: &'static str,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    let cancellable = async {
        let Some(token) = request else {
            return work.await;
        };
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(Error::Cancelled(phase)),
            result = work => result,
        }
    };
    deadline
        .run(session, phase, std::pin::pin!(cancellable))
        .await
}

fn transport(phase: &'static str, proxy: bool, e: reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Timeout(phase);
    }
    let kind = if e.is_connect() && proxy {
        Failure::Proxy
    } else if e.is_connect() {
        Failure::Connect
    } else if e.is_decode() {
        Failure::Decode
    } else {
        Failure::Transfer
    };
    Error::Transport { phase, kind }
}

pub(crate) fn destination(text: &str) -> Result<Url> {
    validate_destination(Url::parse(text).map_err(|_| Error::Invalid("HTTP URL"))?)
}

fn validate_destination(mut url: Url) -> Result<Url> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
    {
        return Err(Error::Invalid("HTTP URL"));
    }
    url.set_fragment(None);
    Ok(url)
}
