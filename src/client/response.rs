use super::transport;
use crate::{
    Bytes, CancellationToken, CookieIssue, Error, HeaderMap, Result, StatusCode, Url,
    deadline::Deadline,
};
use bytes::BytesMut;
use serde::de::DeserializeOwned;
use std::time::{Duration, SystemTime};

/// A followed redirect. The final destination is available on [`Response::url`].
#[derive(Clone)]
#[non_exhaustive]
pub struct Redirect {
    /// URL that returned a redirect.
    pub url: Url,
    /// HTTP status at this hop.
    pub status: StatusCode,
}

/// Response metadata and a bounded, single-pass stream of decoded bytes.
///
/// Dropping this value releases the body, even if some data is still unread.
/// An incomplete HTTP/1 response may require a fresh connection next time.
#[must_use = "inspect the response or explicitly drop it to stop reading"]
pub struct Response {
    pub(super) inner: Option<reqwest::Response>,
    pub(super) headers: HeaderMap,
    pub(super) history: Vec<Redirect>,
    pub(super) issues: Vec<CookieIssue>,
    pub(super) url: Url,
    pub(super) status: StatusCode,
    pub(super) elapsed: Duration,
    pub(super) deadline: Deadline,
    pub(super) session: CancellationToken,
    pub(super) cancel: CancellationToken,
    pub(super) limit: usize,
    pub(super) read: usize,
    pub(super) failure: Option<Error>,
}

impl Response {
    /// Final HTTP status, including unsuccessful codes.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Final URL after all followed redirects.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// Response headers, preserving repeated values. Decoding can remove wire encoding and length.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Followed redirects, in order.
    pub fn history(&self) -> &[Redirect] {
        &self.history
    }

    /// Rejected cookies across all hops, in order of receipt.
    pub fn cookie_issues(&self) -> &[CookieIssue] {
        &self.issues
    }

    /// Delay from a valid Retry-After delta or HTTP date. No request is scheduled.
    pub fn retry_after(&self) -> Option<Duration> {
        let raw = self
            .headers
            .get(http::header::RETRY_AFTER)?
            .to_str()
            .ok()?
            .trim();
        if let Ok(n) = raw.parse::<u64>() {
            return Some(Duration::from_secs(n));
        }
        let date = httpdate::parse_http_date(raw).ok()?;
        Some(date.duration_since(SystemTime::now()).unwrap_or_default())
    }

    /// Elapsed time from send to receipt of the final headers.
    pub fn time_to_headers(&self) -> Duration {
        self.elapsed
    }

    /// Decoded bytes successfully delivered so far.
    pub fn bytes_read(&self) -> usize {
        self.read
    }

    /// Wait for the next decoded chunk. Returns `None` at end of stream.
    ///
    /// # Errors
    /// Cancellation, timeout, transfer failure or exceeding the decoded limit
    /// ends the stream. Further reads return the same error. Chunks exceeding
    /// the budget are never returned.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let Some(inner) = self.inner.as_mut() else {
            return Ok(None);
        };
        let result = self
            .deadline
            .run(&self.session, "HTTP body", async {
                tokio::select! {
                    biased;
                    _ = self.cancel.cancelled() => Err(Error::Cancelled("HTTP body")),
                    chunk = inner.chunk() => chunk.map_err(|e| transport("HTTP body", false, e)),
                }
            })
            .await;
        match result {
            Ok(Some(bytes)) if bytes.len() <= self.limit - self.read => {
                self.read += bytes.len();
                Ok(Some(bytes))
            }
            other => {
                self.inner.take();
                let end = match other {
                    Ok(Some(_)) => Err(Error::Limit {
                        resource: "decoded body bytes",
                        limit: self.limit,
                    }),
                    done => done,
                };
                if let Err(error) = &end {
                    tracing::debug!(bytes=self.read,complete=false,%error,"body ended");
                } else {
                    tracing::debug!(bytes = self.read, complete = true, "body ended");
                }
                self.failure = end.as_ref().err().cloned();
                end
            }
        }
    }

    /// Collect the remaining decoded body without exceeding the configured limit.
    ///
    /// # Errors
    /// Propagates [`Self::chunk`] errors.
    pub async fn bytes(mut self) -> Result<Bytes> {
        let Some(first) = self.chunk().await? else {
            return Ok(Bytes::new());
        };
        let Some(second) = self.chunk().await? else {
            return Ok(first);
        };
        let mut output = BytesMut::with_capacity(first.len() + second.len());
        output.extend_from_slice(&first);
        output.extend_from_slice(&second);
        while let Some(bytes) = self.chunk().await? {
            output.extend_from_slice(&bytes);
        }
        Ok(output.freeze())
    }

    /// Decode the remaining body as strict UTF-8.
    ///
    /// # Errors
    /// Propagates [`Self::bytes`] errors and rejects malformed UTF-8.
    pub async fn text(self) -> Result<String> {
        String::from_utf8(self.bytes().await?.into()).map_err(|_| Error::Decode("UTF-8"))
    }

    /// Deserialize the remaining JSON body.
    ///
    /// # Errors
    /// Propagates [`Self::bytes`] errors and rejects invalid or mismatched JSON.
    pub async fn json<T: DeserializeOwned>(self) -> Result<T> {
        serde_json::from_slice(&self.bytes().await?).map_err(|_| Error::Decode("JSON"))
    }
}
