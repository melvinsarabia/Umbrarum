use super::{Browser, cdp::Connection, process::Owned};
use crate::{CancellationToken, Error, Result, Url, deadline::Deadline};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Browser engine supplied by the caller. A CDP product string alone is ambiguous.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum Engine {
    /// External Obscura in standard rendering mode.
    Obscura,
    /// External Google Chrome or Chrome for Testing.
    Chrome,
}

/// A requirement checked before launch or attachment.
///
/// These describe the qualified fixture paths. Each captured result still
/// carries its own completeness information.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum Capability {
    /// Distinguish host-only and domain cookies and reject unknown partitions.
    ExactCookieScope,
    /// Passive visibility of custom request headers.
    RequestHeaders,
    /// Passive visibility of ordinary JSON POST payloads.
    PostData,
    /// HTML tag paths using child and descendant steps in [`crate::Page::xpath_texts`].
    /// Obscura handles this subset through CSS. Native XPath in page scripts can differ.
    NestedXPath,
    /// Applying and verifying an IANA time zone.
    TimeZone,
    /// Synchronous XMLHttpRequest in page JavaScript.
    SynchronousXhr,
    /// Passive request events while the server is still withholding a response.
    EarlyRequestEvents,
    /// Passive observation of intermediate document redirects.
    RedirectEvents,
    /// A response-body budget up to this many decoded bytes.
    ResponseBytes(usize),
}

impl Capability {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::ExactCookieScope => "exact cookie scope",
            Self::RequestHeaders => "passive request headers",
            Self::PostData => "passive POST data",
            Self::NestedXPath => "nested XPath",
            Self::TimeZone => "time zone override",
            Self::SynchronousXhr => "synchronous XHR",
            Self::EarlyRequestEvents => "request events before response",
            Self::RedirectEvents => "intermediate redirect events",
            Self::ResponseBytes(_) => "response size",
        }
    }
}

impl Engine {
    /// Engine build used to validate this platform's capability table.
    /// This is a reference value, independent of the supplied executable.
    pub fn qualified_version(self) -> &'static str {
        match self {
            Self::Obscura => "0.3.0",
            Self::Chrome if cfg!(windows) => "159.0.8154.113",
            Self::Chrome => "159.0.8154.112",
        }
    }

    /// Largest single text body in the standard qualification profile.
    /// The engine can still evict a body before a read.
    pub fn response_limit(self) -> usize {
        match self {
            Self::Obscura => 2 << 20,
            Self::Chrome => 10 << 20,
        }
    }

    /// Whether this profile supports a requirement on the tested versions.
    pub fn supports(self, capability: Capability) -> bool {
        match capability {
            Capability::NestedXPath => true,
            Capability::ResponseBytes(bytes) => bytes <= self.response_limit(),
            _ => self == Self::Chrome,
        }
    }
}

/// Selection made before any navigation or browser launch.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub struct Selection {
    /// Engine that will be used for the lifetime of this connection.
    pub engine: Engine,
    /// Reason for selecting that engine.
    pub reason: &'static str,
    /// Whether the caller requested the optional Obscura protocol extension.
    /// A connected browser has verified its revision in the opening handshake.
    pub obscura_extension: bool,
    /// Qualified size of one retained text response, in bytes. Eviction is still possible.
    pub response_limit: usize,
}

impl Selection {
    /// Check the capabilities of this particular launch or attachment profile.
    pub fn supports(self, capability: Capability) -> bool {
        match capability {
            Capability::ResponseBytes(size) => size <= self.response_limit,
            Capability::ExactCookieScope
            | Capability::RequestHeaders
            | Capability::PostData
            | Capability::EarlyRequestEvents
            | Capability::RedirectEvents
                if self.obscura_extension =>
            {
                true
            }
            _ => self.engine.supports(capability),
        }
    }

    pub(super) fn require(self, cap: Capability) -> Result<()> {
        if self.supports(cap) {
            Ok(())
        } else {
            Err(Error::Unsupported(cap.label()))
        }
    }
}

/// Configure available engines, a pin or an attached endpoint, and requirements.
#[must_use = "call connect to open a browser"]
pub struct BrowserBuilder {
    obscura: Option<PathBuf>,
    chrome: Option<PathBuf>,
    pin: Option<Engine>,
    requirements: Vec<Capability>,
    endpoint: Option<(Engine, String)>,
    token: Option<String>,
    private: bool,
    extension: bool,
    body_limit: Option<usize>,
    timeout: Duration,
    startup_timeout: Duration,
    cancel: CancellationToken,
}

impl Default for BrowserBuilder {
    fn default() -> Self {
        Self {
            obscura: None,
            chrome: None,
            pin: None,
            requirements: vec![],
            endpoint: None,
            token: None,
            private: false,
            extension: false,
            body_limit: None,
            timeout: Duration::from_secs(15),
            startup_timeout: Duration::from_secs(20),
            cancel: CancellationToken::new(),
        }
    }
}

impl BrowserBuilder {
    /// Supply an executable. Setting both permits selection before startup.
    ///
    /// On Linux, prefer an absolute Chrome path. Chrome then runs from its
    /// private profile with a short relative socket name. Relative paths and
    /// bare commands preserve the caller's working directory for lookup and
    /// need a short temporary directory for Chrome's Unix socket.
    pub fn executable(mut self, engine: Engine, path: impl AsRef<Path>) -> Self {
        let slot = match engine {
            Engine::Obscura => &mut self.obscura,
            Engine::Chrome => &mut self.chrome,
        };
        *slot = Some(path.as_ref().to_owned());
        self
    }

    /// Attach to an existing loopback HTTP discovery origin.
    /// Umbrarum creates its own contexts and never quits a borrowed process.
    pub fn endpoint(mut self, engine: Engine, origin: impl Into<String>) -> Self {
        self.endpoint = Some((engine, origin.into()));
        self
    }

    /// Set a bearer credential for discovery and upgrade. Owned Obscura uses a
    /// random credential when omitted. Owned Chrome has no built-in bearer auth.
    pub fn bearer(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Pin one engine, returning an error if it cannot meet the requirements.
    pub fn pin(mut self, engine: Engine) -> Self {
        self.pin = Some(engine);
        self
    }

    /// Require a capability before connecting.
    pub fn require(mut self, capability: Capability) -> Self {
        self.requirements.push(capability);
        self
    }

    /// Opt an owned Obscura process into its private-network mode for trusted
    /// local fixtures. This also permits other private addresses in that process.
    /// It does not change Chrome or an attached browser.
    pub fn allow_private_network(mut self, enabled: bool) -> Self {
        self.private = enabled;
        self
    }

    /// Opt into revision 1 of the separate Obscura extension for exact cookie
    /// scope and bounded fetch request metadata. Requires a compatible binary.
    /// An attached Obscura must already have the extension enabled. A mismatch
    /// fails the handshake before a context is created. Chrome is unaffected.
    pub fn obscura_extension(mut self) -> Self {
        self.extension = true;
        self
    }

    /// Configure one owned Obscura response cache entry, from 1 byte to 10 MiB.
    /// The default is 2 MiB. The entry count is reduced when growing the budget
    /// to keep the theoretical payload limit at or below 256 MiB per cache.
    /// Set a matching capture limit when requesting larger bodies.
    pub fn obscura_body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = Some(bytes);
        self
    }

    fn profile(&self, engine: Engine, reason: &'static str) -> Selection {
        let obscura = engine == Engine::Obscura;
        Selection {
            engine,
            reason,
            obscura_extension: obscura && self.extension,
            response_limit: if obscura {
                self.body_limit.unwrap_or(engine.response_limit())
            } else {
                engine.response_limit()
            },
        }
    }

    /// Set the default deadline for each user operation.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Bound process readiness, discovery, upgrade and protocol verification together.
    pub fn startup_timeout(mut self, timeout: Duration) -> Self {
        self.startup_timeout = timeout;
        self
    }

    /// Cancel startup and all operations on this connection through a parent token.
    pub fn cancellation(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel.child_token();
        self
    }

    /// Resolve the requested profile without performing any I/O.
    ///
    /// # Errors
    /// Returns [`Error::Unsupported`] for unavailable requirements or
    /// [`Error::Invalid`] for contradictory or missing configuration.
    pub fn select(&self) -> Result<Selection> {
        if self
            .body_limit
            .is_some_and(|bytes| !(1..=10 << 20).contains(&bytes))
        {
            return Err(Error::Invalid("Obscura response cache limit"));
        }
        if self.body_limit.is_some() && self.endpoint.is_some() {
            return Err(Error::Invalid("attached response cache settings"));
        }
        let (engine, reason) = if let Some((engine, _)) = self.endpoint.as_ref() {
            if self.pin.is_some_and(|pin| pin != *engine)
                || self.chrome.is_some()
                || self.obscura.is_some()
            {
                return Err(Error::Invalid("mixed attach and launch settings"));
            }
            (*engine, "attached endpoint")
        } else if let Some(pin) = self.pin {
            (pin, "pinned by caller")
        } else if self.obscura.is_some()
            && self
                .requirements
                .iter()
                .all(|&c| self.profile(Engine::Obscura, "").supports(c))
        {
            (Engine::Obscura, "preferred qualified engine")
        } else if self.chrome.is_some() {
            (
                Engine::Chrome,
                if self.obscura.is_some() {
                    "requirements need Chrome"
                } else {
                    "only configured engine"
                },
            )
        } else if self.obscura.is_some() {
            (Engine::Obscura, "only configured engine")
        } else {
            return Err(Error::Invalid("missing browser executable or endpoint"));
        };
        let selection = self.profile(engine, reason);
        for &cap in &self.requirements {
            selection.require(cap)?;
        }
        if self.endpoint.is_none() && self.path(engine).is_none() {
            return Err(Error::Invalid("missing pinned executable"));
        }
        if self.endpoint.is_none() && engine == Engine::Chrome && self.token.is_some() {
            return Err(Error::Unsupported("owned Chrome bearer authentication"));
        }
        Ok(selection)
    }

    fn path(&self, engine: Engine) -> Option<&Path> {
        match engine {
            Engine::Chrome => self.chrome.as_deref(),
            Engine::Obscura => self.obscura.as_deref(),
        }
    }

    /// Launch or attach exactly once. Browser work never triggers fallback.
    ///
    /// # Errors
    /// Reports preflight, process, timeout, authentication and protocol failures.
    /// On startup failure the owned child is terminated and reaped.
    #[tracing::instrument(name = "umbrarum.connect", skip_all, err(level = "DEBUG"))]
    pub async fn connect(mut self) -> Result<Browser> {
        let start = tokio::time::Instant::now();
        let selection = self.select()?;
        let engine = selection.engine;
        let deadline = Deadline::after(self.startup_timeout)?;
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled("browser startup"));
        }
        if self.startup_timeout.is_zero() {
            return Err(Error::Timeout("browser startup"));
        }
        Deadline::after(self.timeout)?;
        if self.timeout.is_zero() {
            return Err(Error::Invalid("browser operation timeout"));
        }
        let mut owned = None;
        if self.endpoint.is_none() {
            if engine == Engine::Obscura && self.token.is_none() {
                use base64::Engine as _;
                let mut secret = [0; 32];
                getrandom::fill(&mut secret)
                    .map_err(|_| Error::Unexpected("CDP credential generation"))?;
                self.token = Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret));
            }
            if let Some(token) = &self.token
                && (token.trim().is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()))
            {
                return Err(Error::Invalid("CDP token"));
            }
            let path = self
                .path(engine)
                .ok_or(Error::Invalid("browser executable"))?;
            owned = Some(Owned::start(
                selection,
                path,
                self.token.as_deref(),
                self.private,
            )?);
        }
        let started = deadline
            .run(&self.cancel, "browser startup", async {
                let origin = match (&self.endpoint, &mut owned) {
                    (Some((_, raw)), None) => {
                        Url::parse(raw).map_err(|_| Error::Invalid("CDP endpoint"))?
                    }
                    (None, Some(child)) => child.ready(engine).await?,
                    _ => return Err(Error::Invalid("browser ownership")),
                };
                let (conn, product) = Connection::connect(&origin, self.token.as_deref()).await?;
                let version = conn
                    .call(
                        None,
                        "Browser.getVersion",
                        serde_json::json!({}),
                        deadline,
                        &self.cancel,
                    )
                    .await?;
                if version["product"].as_str().is_none_or(str::is_empty) {
                    return Err(Error::Unexpected("browser product"));
                }
                if selection.obscura_extension && version["umbrarumProtocol"].as_u64() != Some(1) {
                    return Err(Error::Unsupported("Obscura extension revision 1"));
                }
                Ok((origin, conn, product))
            })
            .await;
        let (origin, conn, product) = match started {
            Ok(values) => values,
            Err(err) => {
                if let Some(child) = owned {
                    child.stop(false).await?;
                }
                return Err(err);
            }
        };
        let reported = product.split_once('/').and_then(|(name, v)| {
            (matches!(name, "Chrome" | "HeadlessChrome" | "Obscura")
                && v.len() <= 32
                && (3..=4).contains(&v.split('.').count())
                && v.split('.').all(|part| part.parse::<u32>().is_ok()))
            .then_some(v)
        });
        tracing::info!(
            ?engine,
            reason = selection.reason,
            owned = owned.is_some(),
            qualified = engine.qualified_version(),
            extension = selection.obscura_extension,
            response_limit = selection.response_limit,
            cdp_product_version = reported,
            elapsed_ms = start.elapsed().as_millis() as u64,
            "browser connected"
        );
        Ok(Browser::new(
            selection,
            origin,
            product,
            conn,
            owned,
            self.timeout,
            self.cancel,
        ))
    }
}
