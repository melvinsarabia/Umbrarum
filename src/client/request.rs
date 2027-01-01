use super::{
    HttpSession, Redirect, Response, destination, run_http, transport, validate_destination,
};
use crate::{
    Bytes, CancellationToken, Error, HeaderMap, HeaderName, HeaderValue, Method, Result,
    SiteContext, StatusCode, Url, cookies::Access, deadline::Deadline,
};
use http::header::{self, CONTENT_TYPE, COOKIE};
use serde::Serialize;
use std::time::Duration;
use tokio::time::Instant;

/// An unsent HTTP request. Invalid options are reported by [`Request::send`].
#[must_use = "a request has no effect until send is awaited"]
pub struct Request {
    session: HttpSession,
    method: Method,
    url: Result<Url>,
    headers: HeaderMap,
    body: Option<Bytes>,
    context: SiteContext,
    timeout: Duration,
    limit: usize,
    redirects: usize,
    cancel: Option<CancellationToken>,
}

impl Request {
    pub(super) fn new(session: HttpSession, method: Method, url: &str) -> Self {
        let cfg = &session.client.config;
        Self {
            timeout: cfg.timeout,
            limit: cfg.byte_limit,
            redirects: cfg.redirect_limit,
            cancel: None,
            session,
            method,
            url: destination(url),
            body: None,
            headers: HeaderMap::new(),
            context: SiteContext::Direct,
        }
    }

    /// Append a field without replacing earlier values.
    /// Host, cookie, proxy and framing fields are controlled by the transport.
    pub fn header(mut self, name: &str, value: impl AsRef<[u8]>) -> Self {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            self.url = Err(Error::Invalid("header name"));
            return self;
        };
        let Ok(mut value) = HeaderValue::from_bytes(value.as_ref()) else {
            self.url = Err(Error::Invalid("header value"));
            return self;
        };
        if matches!(
            name,
            header::HOST
                | COOKIE
                | header::PROXY_AUTHORIZATION
                | header::CONTENT_LENGTH
                | header::TRANSFER_ENCODING
        ) {
            self.url = Err(Error::Invalid("managed request header"));
            return self;
        }
        value.set_sensitive(true);
        if self.headers.try_append(name, value).is_err() {
            self.url = Err(Error::Invalid("header count"));
        }
        self
    }

    /// Append URL-encoded query parameters, preserving repeated keys.
    pub fn query<T: Serialize + ?Sized>(mut self, params: &T) -> Self {
        self.url = self.url.and_then(|mut url| {
            let extra = serde_urlencoded::to_string(params).map_err(|_| Error::Invalid("query"))?;
            if !extra.is_empty() {
                let query = match url.query() {
                    Some(q) if !q.is_empty() => format!("{q}&{extra}"),
                    _ => extra,
                };
                url.set_query(Some(&query));
            }
            Ok(url)
        });
        self
    }

    /// Set a byte payload. Does not synthesize a content type.
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Serialize a JSON payload and set its content type.
    pub fn json<T: Serialize + ?Sized>(mut self, data: &T) -> Self {
        match serde_json::to_vec(data) {
            Ok(bytes) => {
                self.body = Some(bytes.into());
                self.headers
                    .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            }
            Err(_) => self.url = Err(Error::Invalid("JSON payload")),
        }
        self
    }

    /// Serialize an application/x-www-form-urlencoded payload.
    pub fn form<T: Serialize + ?Sized>(mut self, data: &T) -> Self {
        match serde_urlencoded::to_string(data) {
            Ok(body) => {
                self.body = Some(body.into());
                self.headers.insert(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/x-www-form-urlencoded"),
                );
            }
            Err(_) => self.url = Err(Error::Invalid("form payload")),
        }
        self
    }

    /// Override the decoded body limit for this request.
    pub fn byte_limit(mut self, bytes: usize) -> Self {
        self.limit = bytes;
        self
    }

    /// Override the total deadline, including the response stream.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Set the maximum redirects to follow. Zero disables following.
    pub fn redirect_limit(mut self, redirects: usize) -> Self {
        self.redirects = redirects;
        self
    }

    /// Specify the initiating site and navigation context for cookie selection.
    ///
    /// # Examples
    /// ```no_run
    /// use umbrarum::{HttpSession, Response, Result, SiteContext, Url};
    ///
    /// async fn load_asset(session: &HttpSession, page: Url, asset: Url) -> Result<Response> {
    ///     session.get(asset)
    ///         .site_context(SiteContext::Subresource(page))
    ///         .byte_limit(512 * 1024)
    ///         .send()
    ///         .await
    /// }
    /// ```
    pub fn site_context(mut self, context: SiteContext) -> Self {
        self.context = context;
        self
    }

    /// Link a per-request cancellation token. Session cancellation still applies.
    pub fn cancellation(mut self, token: CancellationToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// Send once, returning even non-success HTTP statuses.
    ///
    /// Bodyless GET and HEAD follow standard redirects. Other requests only follow 303
    /// with a fresh GET. A change of origin discards all caller headers.
    /// HTTPS downgrades are returned to the caller without following them.
    ///
    /// # Errors
    /// Reports invalid input, transport failures, redirect limits, timeout and
    /// cancellation. A sent, unconfirmed write returns [`Error::Uncertain`].
    #[tracing::instrument(name = "umbrarum.http", skip_all, err(level = "DEBUG"))]
    pub async fn send(self) -> Result<Response> {
        let start = Instant::now();
        let deadline = Deadline::after(self.timeout)?;
        let mut method = self.method;
        let mut url = self.url?;
        let mut access = Access::new(&url, &self.context, &method);
        let mut headers = self.headers;
        let mut body = self.body;
        let mut history = Vec::new();
        let mut issues = Vec::new();
        let config = &self.session.client.config;
        loop {
            if self.session.cancel.is_cancelled()
                || self
                    .cancel
                    .as_ref()
                    .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(Error::Cancelled("HTTP request"));
            }
            if Instant::now() >= deadline.0 {
                return Err(Error::Timeout("HTTP request"));
            }
            let mut req = reqwest::Request::new(method.clone(), url.clone());
            *req.headers_mut() = if self.redirects == 0 {
                std::mem::take(&mut headers)
            } else {
                headers.clone()
            };
            if let Some(cookie) = self.session.jar()?.header(&url, &access)? {
                req.headers_mut()
                    .try_insert(COOKIE, cookie)
                    .map_err(|_| Error::Invalid("header count"))?;
            }
            // Only 303 may follow a request with a body, and discards it.
            let has_body = body.is_some();
            *req.body_mut() = body.take().map(Into::into);
            let send = async {
                self.session
                    .client
                    .inner
                    .execute(req)
                    .await
                    .map_err(|e| transport("HTTP request", config.proxy, e))
            };
            let result = run_http(
                deadline,
                &self.session.cancel,
                self.cancel.as_ref(),
                "HTTP request",
                std::pin::pin!(send),
            )
            .await;
            let mut response = result.map_err(|e| {
                if method.is_safe()
                    || matches!(
                        e,
                        Error::Transport {
                            kind: crate::Failure::Connect | crate::Failure::Proxy,
                            ..
                        }
                    )
                {
                    e
                } else {
                    e.uncertain("HTTP write")
                }
            })?;
            if response.headers().contains_key(header::SET_COOKIE) {
                self.session
                    .jar()?
                    .absorb(&url, response.headers(), &access, &mut issues);
                for (name, value) in response.headers_mut() {
                    if name == header::SET_COOKIE {
                        value.set_sensitive(true);
                    }
                }
            }
            let status = response.status();
            let follow = self.redirects != 0
                && (status == StatusCode::SEE_OTHER
                    || (!has_body
                        && matches!(method, Method::GET | Method::HEAD)
                        && matches!(status.as_u16(), 301 | 302 | 307 | 308)));
            let next = response
                .headers()
                .get(header::LOCATION)
                .filter(|_| follow)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| url.join(v).ok())
                .and_then(|v| validate_destination(v).ok())
                .filter(|v| url.scheme() != "https" || v.scheme() == "https");
            let Some(next) = next else {
                let elapsed = start.elapsed();
                tracing::debug!(
                    status = status.as_u16(),
                    redirects = history.len(),
                    elapsed_ms = elapsed.as_millis() as u64,
                    cookie_issues = issues.len(),
                    "response headers"
                );
                return Ok(Response {
                    version: response.version(),
                    headers: std::mem::take(response.headers_mut()),
                    inner: Some(response),
                    history,
                    issues,
                    url,
                    status,
                    elapsed,
                    deadline,
                    session: self.session.cancel,
                    cancel: self.cancel,
                    limit: self.limit,
                    read: 0,
                    failure: None,
                });
            };
            if history.len() >= self.redirects {
                return Err(Error::Limit {
                    resource: "redirects",
                    limit: self.redirects,
                });
            }
            if next.origin() != url.origin() {
                headers.clear();
            }
            if status == StatusCode::SEE_OTHER {
                if method != Method::HEAD {
                    method = Method::GET;
                }
                for name in [
                    CONTENT_TYPE,
                    header::CONTENT_ENCODING,
                    header::CONTENT_LOCATION,
                    header::CONTENT_LANGUAGE,
                ] {
                    headers.remove(name);
                }
            }
            access.redirected(&url, &next, &method);
            history.push(Redirect { url, status });
            url = next;
        }
    }
}
