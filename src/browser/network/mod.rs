//! Passive observation of browser exchanges, with bounded memory and explicit loss.

mod events;
mod worker;
pub use events::{EventStream, NetworkEvent, PausedRequest};

use super::{Capability, Page, cdp::Events};
use crate::{Bytes, CancellationToken, Error, HeaderMap, Method, Result, Url};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};

// A filtered-out request can still be an ancestor of a matching redirect.
// Only chains that have redirected need an entry.
#[derive(Default)]
struct Redirects(HashMap<String, u32>);

impl Redirects {
    fn advance(&mut self, id: &str, redirect: bool, limit: usize) -> Result<u32> {
        if !redirect {
            self.0.remove(id);
            return Ok(0);
        }
        if self.0.len() >= limit && !self.0.contains_key(id) {
            return Err(Error::Limit {
                resource: "active redirect IDs",
                limit,
            });
        }
        let hop = self.0.entry(id.to_owned()).or_default();
        *hop = hop.saturating_add(1);
        Ok(*hop)
    }
}

/// Why a field or response body could not be provided.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[non_exhaustive]
pub enum Missing {
    /// This engine cannot expose the field.
    Unsupported,
    /// The event omitted the field or it could not be validated.
    NotReported,
    /// The protocol rejected a read with this numeric error code.
    Protocol(i64),
    /// Decoded data exceeds the per-item limit.
    TooLarge,
    /// The aggregate retained byte budget was insufficient.
    Budget,
    /// All in-flight read slots were occupied.
    Busy,
    /// The request ended without a completed response.
    Failed,
    /// The body could not be decoded without corruption.
    Invalid,
    /// The deadline or observation ended before the operation completed.
    Unfinished,
    /// The control connection was lost.
    Disconnected,
}

/// An observed value. A complete, empty byte string is distinct from both other states.
#[derive(Clone, PartialEq, Eq)]
#[must_use]
#[non_exhaustive]
pub enum Captured<T> {
    /// Confirmed data. This can be empty.
    Complete(T),
    /// The caller omitted the field, or it does not apply to this exchange.
    Skipped,
    /// The data could not be provided.
    Unavailable(Missing),
}

impl<T> Captured<T> {
    /// Return the data only if it was observed in full.
    pub fn value(&self) -> Option<&T> {
        if let Self::Complete(data) = self {
            Some(data)
        } else {
            None
        }
    }

    /// Return the reported failure category, if any.
    pub fn missing(&self) -> Option<Missing> {
        if let Self::Unavailable(why) = self {
            Some(*why)
        } else {
            None
        }
    }
}

/// Metadata from the browser's request event. Headers and URLs can contain secrets.
#[derive(Clone)]
#[non_exhaustive]
pub struct NetworkRequest {
    // Target and session IDs may repeat on unrelated browser connections.
    // Keep only a small identity token, never the live tab or connection.
    owner: Arc<()>,
    /// CDP network identifier, independent of command IDs.
    pub id: String,
    /// Tab target ID.
    pub target: String,
    /// CDP session ID for this target.
    pub session: String,
    /// Zero-based redirect step for a reused request ID.
    pub redirect_step: u32,
    /// Engine clock value, if provided. Its origin is engine specific.
    pub timestamp: Option<Duration>,
    /// Reported URL, including query.
    pub url: Url,
    /// HTTP method.
    pub method: Method,
    /// CDP resource type, such as Fetch, XHR or Document.
    pub resource_type: String,
    /// Request-event headers, which need not contain all on-wire headers.
    pub headers: Captured<HeaderMap>,
    /// Passive request data, where available.
    pub post_data: Captured<Bytes>,
}

/// Browser-reported response metadata.
#[derive(Clone)]
#[non_exhaustive]
pub struct NetworkResponse {
    /// Reported response URL.
    pub url: Url,
    /// Numeric HTTP status.
    pub status: u16,
    /// Headers exposed in the response event.
    pub headers: Captured<HeaderMap>,
}

/// How a request stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Terminal {
    /// A load-finished event arrived. Check the body separately.
    Finished,
    /// The browser reported failure or abort.
    Failed,
    /// A subsequent request identified this response as a redirect.
    Redirect,
    /// Observation ended while this request was still in flight.
    Unfinished,
}

/// A correlated request, optional response, terminal outcome and body.
#[derive(Debug)]
#[must_use]
#[non_exhaustive]
pub struct Exchange {
    /// Initial request metadata.
    pub request: NetworkRequest,
    /// Missing for failures before headers or incomplete observation.
    pub response: Option<NetworkResponse>,
    /// Browser load result.
    pub terminal: Terminal,
    /// Difference between engine request and terminal timestamps, if available.
    pub elapsed: Option<Duration>,
    /// Decoded CDP response data. Text bodies are UTF-8 as exposed by CDP.
    pub body: Captured<Bytes>,
}

/// Filter and retention settings for one independent, passive listener.
///
/// # Examples
/// ```no_run
/// use umbrarum::{Capture, CaptureReport, Method, Page, Result};
///
/// async fn observe_save(page: &Page) -> Result<CaptureReport> {
///     let capture = Capture::default()
///         .url_contains("/save")
///         .method(Method::POST)
///         .metadata_only()
///         .expected(1);
///     let listener = page.subscribe(capture)?;
///     page.locator("button[type=submit]").click().await?;
///     page.locator("[data-saved]").wait().await?;
///     // The caller must inspect both the report and its remaining exchanges.
///     listener.stop().await
/// }
/// ```
#[derive(Clone)]
#[must_use = "pass the configuration to Page::subscribe"]
pub struct Capture {
    pattern: Option<String>,
    method: Option<Method>,
    resource: Option<String>,
    bodies: bool,
    require_post: bool,
    require_headers: bool,
    body_limit: usize,
    retained: usize,
    capacity: usize,
    in_flight: usize,
    queue_bytes: usize,
    reads: usize,
    expected: Option<u64>,
    drain: Duration,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            pattern: None,
            method: None,
            resource: None,
            bodies: true,
            require_post: false,
            require_headers: false,
            body_limit: 2 << 20,
            retained: 16 << 20,
            capacity: 64,
            in_flight: 64,
            queue_bytes: 4 << 20,
            reads: 4,
            expected: None,
            drain: Duration::from_secs(3),
        }
    }
}

impl Capture {
    /// Match a substring of the requested URL.
    pub fn url_contains(mut self, text: impl Into<String>) -> Self {
        self.pattern = Some(text.into());
        self
    }
    /// Match an HTTP method.
    pub fn method(mut self, method: Method) -> Self {
        self.method = Some(method);
        self
    }
    /// Match a CDP resource type, case-insensitively.
    pub fn resource_type(mut self, name: impl Into<String>) -> Self {
        self.resource = Some(name.into());
        self
    }
    /// Require passive data on matched POST requests. Other methods are unaffected.
    /// Unqualified engines fail before observation begins.
    pub fn require_post_data(mut self) -> Self {
        self.require_post = true;
        self
    }
    /// Require nonempty passive request headers.
    pub fn require_request_headers(mut self) -> Self {
        self.require_headers = true;
        self
    }
    /// Skip response body reads while keeping request and response metadata.
    pub fn metadata_only(mut self) -> Self {
        self.bodies = false;
        self
    }
    /// Set a per-response decoded byte ceiling. Exact boundaries are inclusive.
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = bytes;
        self
    }
    /// Bound the payload retained for pending requests, reserved reads and queued records.
    pub fn retained_bytes(mut self, bytes: usize) -> Self {
        self.retained = bytes;
        self
    }
    /// Set the number of completed records that may wait for the consumer.
    pub fn capacity(mut self, count: usize) -> Self {
        self.capacity = count;
        self
    }
    /// Set the maximum pending requests and simultaneous response-body reads.
    pub fn in_flight(mut self, requests: usize, reads: usize) -> Self {
        self.in_flight = requests;
        self.reads = reads;
        self
    }
    /// Bound encoded CDP event bytes awaiting correlation, separately from retained records.
    pub fn event_bytes(mut self, bytes: usize) -> Self {
        self.queue_bytes = bytes;
        self
    }
    /// Check an exact expected number of matched exchanges at shutdown.
    pub fn expected(mut self, count: u64) -> Self {
        self.expected = Some(count);
        self
    }
    /// Set the maximum time to drain pending body reads on stop.
    pub fn drain_timeout(mut self, timeout: Duration) -> Self {
        self.drain = timeout;
        self
    }

    fn matches(&self, url: &Url, method: &Method, resource: &str) -> bool {
        self.method.as_ref().is_none_or(|m| m == method)
            && self
                .resource
                .as_ref()
                .is_none_or(|s| s.eq_ignore_ascii_case(resource))
            && self
                .pattern
                .as_ref()
                .is_none_or(|s| url.as_str().contains(s))
    }

    fn validate(&self, page: &Page) -> Result<()> {
        if self.require_post {
            page.selection().require(Capability::PostData)?;
        }
        if self.require_headers {
            page.selection().require(Capability::RequestHeaders)?;
        }
        if self.capacity == 0
            || self.in_flight == 0
            || self.reads == 0
            || self.queue_bytes == 0
            || self.retained == 0
            || self.capacity > 65536
            || self.in_flight > 65536
            || self.reads > 64
            || self.queue_bytes > tokio::sync::Semaphore::MAX_PERMITS
            || tokio::time::Instant::now()
                .checked_add(self.drain)
                .is_none()
        {
            return Err(Error::Invalid("capture bounds"));
        }
        Ok(())
    }
}

/// Accounting for this subscription, independent of the consumer queue.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct CaptureStats {
    /// Matched requests accepted for correlation.
    pub matched: u64,
    /// Records delivered or queued.
    pub recorded: u64,
    /// Raw events lost before correlation.
    pub lost_events: u64,
    /// Records dropped at a capacity bound or due to invalid or ambiguous events.
    pub lost_records: u64,
    /// Records with missing required metadata or response data.
    pub incomplete: u64,
    /// Failed or aborted requests.
    pub failed: u64,
    /// Requests or reads unfinished at stop.
    pub unfinished: u64,
    /// Peak reserved payload bytes, excluding the separately bounded event queue.
    pub peak_retained_bytes: usize,
    /// Body reads in flight at this instant.
    pub pending_reads: usize,
}

/// Final state, including any records not yet consumed with [`Subscription::next`].
#[derive(Debug)]
#[must_use = "inspect completeness and the remaining records"]
#[non_exhaustive]
pub struct CaptureReport {
    /// Previously unread records.
    pub remaining: Vec<Exchange>,
    /// Totals including records already consumed.
    pub stats: CaptureStats,
    /// Exact number requested by the caller, if set.
    pub expected: Option<u64>,
    /// True when the page or protocol closed before an explicit stop.
    pub interrupted: bool,
}

impl CaptureReport {
    /// Check all configured requirements. Without an expected count this can only
    /// establish completeness of observed events, never absence of unseen traffic.
    pub fn is_complete(&self) -> bool {
        let s = self.stats;
        !self.interrupted
            && s.lost_events == 0
            && s.lost_records == 0
            && s.incomplete == 0
            && s.unfinished == 0
            && s.failed == 0
            && s.matched == s.recorded
            && self.expected.is_none_or(|n| n == s.recorded)
    }
}

#[derive(Default)]
struct Metrics {
    loss: Arc<tokio::sync::Notify>,
    matched: AtomicU64,
    recorded: AtomicU64,
    lost: AtomicU64,
    incomplete: AtomicU64,
    failed: AtomicU64,
    unfinished: AtomicU64,
    used: AtomicUsize,
    peak: AtomicUsize,
    pending: AtomicUsize,
}

struct Lease {
    stats: Arc<Metrics>,
    bytes: usize,
}

impl Lease {
    fn grow(&mut self, bytes: usize, max: usize) -> bool {
        let mut prev = self.stats.used.load(Ordering::Relaxed);
        loop {
            let Some(next) = prev.checked_add(bytes).filter(|total| *total <= max) else {
                return false;
            };
            match self.stats.used.compare_exchange_weak(
                prev,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
        self.stats.peak.fetch_max(prev + bytes, Ordering::Relaxed);
        self.bytes += bytes;
        true
    }
    fn release(&mut self, bytes: usize) {
        self.bytes -= bytes;
        self.stats.used.fetch_sub(bytes, Ordering::Relaxed);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.release(self.bytes);
    }
}

struct Item {
    // Keep empty channel slots and pending-map buckets small.
    exchange: Box<Exchange>,
    lease: Lease,
    response_seen: bool,
}

/// A listener installed before the triggering action. Drop cancels the worker.
/// Use [`Self::stop`] to drain body reads and receive the final accounting.
#[must_use]
pub struct Subscription {
    rx: mpsc::Receiver<Item>,
    stats: Arc<Metrics>,
    lost_events: Arc<AtomicU64>,
    notified: u64,
    stop: CancellationToken,
    worker: Option<JoinHandle<bool>>,
    timeout: Duration,
    expected: Option<u64>,
}

impl Page {
    /// Register a passive listener synchronously on this tab's enabled network domain.
    /// No request is paused or sent by this operation.
    ///
    /// # Errors
    /// Returns invalid configuration, unsupported requirement or connection errors.
    /// Call within a Tokio runtime so the observer can run.
    pub fn subscribe(&self, config: Capture) -> Result<Subscription> {
        config.validate(self)?;
        if self.cancellation().is_cancelled() {
            return Err(Error::Closed("page"));
        }
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::Invalid("missing Tokio runtime"))?;
        let tap = self.conn().listen(
            self.session(),
            Events::Network,
            config.in_flight.saturating_mul(4).max(16),
            config.queue_bytes,
        )?;
        let stats = Arc::new(Metrics {
            loss: tap.loss.clone(),
            ..Metrics::default()
        });
        let lost_events = tap.lost.clone();
        let stop = CancellationToken::new();
        let (tx, rx) = mpsc::channel(config.capacity);
        let expected = config.expected;
        let worker = runtime.spawn(worker::run(
            self.clone(),
            config,
            tap,
            tx,
            stats.clone(),
            stop.clone(),
        ));
        Ok(Subscription {
            rx,
            stats,
            lost_events,
            notified: 0,
            stop,
            worker: Some(worker),
            timeout: self.timeout(),
            expected,
        })
    }
}

impl Subscription {
    /// Snapshot counters, including loss even if no more records can enter the queue.
    pub fn stats(&self) -> CaptureStats {
        let m = &self.stats;
        CaptureStats {
            matched: m.matched.load(Ordering::Relaxed),
            recorded: m.recorded.load(Ordering::Relaxed),
            lost_events: self.lost_events.load(Ordering::Relaxed),
            lost_records: m.lost.load(Ordering::Relaxed),
            incomplete: m.incomplete.load(Ordering::Relaxed),
            failed: m.failed.load(Ordering::Relaxed),
            unfinished: m.unfinished.load(Ordering::Relaxed),
            peak_retained_bytes: m.peak.load(Ordering::Relaxed),
            pending_reads: m.pending.load(Ordering::Relaxed),
        }
    }

    /// Wait for the next matching terminal record. A listener can be installed,
    /// then triggered, then awaited without racing the triggering operation.
    ///
    /// # Errors
    /// Reports discovered lag before the next record, timeout or closure.
    pub async fn next(&mut self) -> Result<Exchange> {
        let deadline = crate::deadline::Deadline::after(self.timeout)?;
        loop {
            let loss = self
                .lost_events
                .load(Ordering::Relaxed)
                .saturating_add(self.stats.lost.load(Ordering::Relaxed));
            if loss > self.notified {
                let lost = loss - self.notified;
                self.notified = loss;
                return Err(Error::Lagged { lost });
            }
            tokio::select! {
                biased;
                _=self.stats.loss.notified()=>continue,
                item=self.rx.recv()=>return item.map(|i|*i.exchange).ok_or(Error::Closed("subscription")),
                _=tokio::time::sleep_until(deadline.0)=>return Err(Error::Timeout("matching response")),
            }
        }
    }

    /// Unregister, process queued events, drain outstanding reads and return all unconsumed outcomes.
    ///
    /// # Errors
    /// Reports an unexpected observer task failure. Ordinary capture loss is in the report.
    pub async fn stop(mut self) -> Result<CaptureReport> {
        self.stop.cancel();
        let interrupted = self
            .worker
            .take()
            .ok_or(Error::Closed("subscription"))?
            .await
            .map_err(|_| Error::Unexpected("observer worker"))?;
        let mut remaining = Vec::with_capacity(self.rx.len());
        while let Ok(item) = self.rx.try_recv() {
            remaining.push(*item.exchange);
        }
        let stats = self.stats();
        tracing::debug!(
            matched = stats.matched,
            recorded = stats.recorded,
            lost_events = stats.lost_events,
            lost_records = stats.lost_records,
            failed = stats.failed,
            incomplete = stats.incomplete,
            unfinished = stats.unfinished,
            peak_retained_bytes = stats.peak_retained_bytes,
            pending_reads = stats.pending_reads,
            interrupted,
            "network observer stopped"
        );
        Ok(CaptureReport {
            remaining,
            stats,
            expected: self.expected,
            interrupted,
        })
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.worker.take() {
            task.abort();
        }
    }
}
