use super::{Captured, NetworkRequest, NetworkResponse, Page, Redirects, worker};
use crate::{
    Bytes, Capability, Error, HeaderMap, Method, Result, Url,
    browser::cdp::{Events, Tap},
};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

/// An observation from an active interception. The filter owns the decision.
/// Consuming or dropping this metadata cannot delay or resolve the request.
#[non_exhaustive]
pub struct PausedRequest {
    /// Interception ID, independent of the network ID.
    pub id: String,
    /// Associated network event, if provided by the engine.
    pub network_id: Option<String>,
    /// Requested URL.
    pub url: Url,
    /// HTTP method.
    pub method: Method,
    /// Resource type at the time of interception.
    pub resource_type: String,
    /// Headers visible to the interceptor.
    pub headers: Captured<HeaderMap>,
    /// Inline payload as reported to the interceptor.
    pub post_data: Captured<Bytes>,
}

/// A live network milestone. Use [`Page::subscribe`] for final body retrieval.
#[must_use]
#[non_exhaustive]
pub enum NetworkEvent {
    /// A request reached an active filter. Only emitted on [`Page::interception_events`].
    Paused(Box<PausedRequest>),
    /// The engine observed an outgoing request.
    Request {
        /// Metadata and any inline payload.
        request: Box<NetworkRequest>,
        /// Preceding redirect response if the engine reused the request ID.
        redirect: Option<Box<NetworkResponse>>,
    },
    /// Headers arrived. The response body may still be streaming.
    Response {
        /// Correlation ID on this tab.
        id: String,
        /// Status, URL and available headers.
        response: Box<NetworkResponse>,
    },
    /// The browser reported a successful load.
    Finished {
        /// Correlation ID on this tab.
        id: String,
    },
    /// The browser reported an unsuccessful load.
    Failed {
        /// Correlation ID on this tab.
        id: String,
        /// Cancellation indicator if the engine included it.
        cancelled: Option<bool>,
    },
}

/// One tab's bounded, ordered stream of network milestones.
///
/// The stream starts at registration, so it can see a response whose request
/// predates the registration. Dropping the stream unregisters immediately.
#[must_use]
pub struct EventStream {
    page: Page,
    tap: Tap,
    notified: u64,
    hops: Redirects,
    capacity: usize,
}

impl Page {
    /// Arm a passive stream with explicit event and encoded-byte limits.
    /// Event times and visibility depend on the engine. Require
    /// [`Capability::EarlyRequestEvents`] for observation before the response
    /// and [`Capability::RedirectEvents`] for intermediate document redirects.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for invalid bounds or an error for a closed tab.
    pub fn network_events(&self, capacity: usize, bytes: usize) -> Result<EventStream> {
        self.observe(Events::Network, capacity, bytes)
    }

    /// Observe [`Page::filter_resources`] decisions at the request stage.
    /// This does not enable interception itself. Arm the stream and the filter
    /// before taking action. Delivery is independent of the decision worker.
    ///
    /// # Errors
    /// Reports a closed connection or invalid event and byte bounds.
    pub fn interception_events(&self, capacity: usize, bytes: usize) -> Result<EventStream> {
        self.observe(Events::Fetch, capacity, bytes)
    }

    fn observe(&self, kind: Events, capacity: usize, bytes: usize) -> Result<EventStream> {
        if !(1..=65536).contains(&capacity)
            || !(1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&bytes)
        {
            return Err(Error::Invalid("event limits"));
        }
        if self.cancellation().is_cancelled() {
            return Err(Error::Closed("page"));
        }
        let tap = self.conn().listen(self.session(), kind, capacity, bytes)?;
        Ok(EventStream {
            page: self.clone(),
            tap,
            notified: 0,
            hops: Redirects::default(),
            capacity,
        })
    }

    /// Ask a qualified engine for text POST data for a request on this tab.
    /// CDP uses the current request ID, so prefer inline data on redirect chains.
    /// Reading metadata never replays the request.
    ///
    /// # Errors
    /// Reports a mismatched tab, unavailable capability, expired CDP data or timeout.
    pub async fn request_post_data(&self, request: &NetworkRequest) -> Result<String> {
        self.selection().require(Capability::PostData)?;
        if !std::sync::Arc::ptr_eq(&request.owner, self.identity())
            || request.session != self.session()
            || request.target != self.target()
        {
            return Err(Error::Invalid("request belongs to another tab"));
        }
        let mut result = self
            .call(
                "Network.getRequestPostData",
                json!({"requestId":request.id}),
                self.deadline()?,
            )
            .await?;
        let Some(Value::String(text)) = result.get_mut("postData").map(Value::take) else {
            return Err(Error::Unexpected("POST data"));
        };
        Ok(text)
    }
}

impl EventStream {
    /// Total dropped events. This remains visible independently of the data queue.
    pub fn lost(&self) -> u64 {
        self.tap.lost.load(Ordering::Relaxed)
    }

    /// Receive one event in wire order.
    ///
    /// # Errors
    /// Reports lag, malformed event data, cancellation, timeout or closure.
    pub async fn next(&mut self) -> Result<NetworkEvent> {
        let deadline = self.page.deadline()?;
        let cancel = self.page.cancellation();
        let packet = loop {
            let lost = self.lost();
            if lost > self.notified {
                let delta = lost - self.notified;
                self.notified = lost;
                self.hops.0.clear();
                return Err(Error::Lagged { lost: delta });
            }
            tokio::select! {
                biased;
                _=cancel.cancelled()=>return Err(Error::Cancelled("network events")),
                _=self.tap.loss.notified()=>continue,
                packet=self.tap.rx.recv()=>break packet.ok_or(Error::Closed("network events"))?,
                _=tokio::time::sleep_until(deadline.0)=>return Err(Error::Timeout("network event")),
            }
        };
        let p = &packet.message["params"];
        let id = p["requestId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .ok_or(Error::Unexpected("network event ID"))?;
        match packet.message["method"].as_str() {
            Some("Fetch.requestPaused") => {
                let req = &p["request"];
                let invalid = || Error::Unexpected("intercepted request");
                let method =
                    Method::from_bytes(req["method"].as_str().ok_or_else(invalid)?.as_bytes())
                        .map_err(|_| invalid())?;
                let url =
                    Url::parse(req["url"].as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
                Ok(NetworkEvent::Paused(Box::new(PausedRequest {
                    id: id.to_owned(),
                    network_id: p["networkId"].as_str().map(str::to_owned),
                    url,
                    resource_type: p["resourceType"].as_str().unwrap_or("Other").to_owned(),
                    headers: worker::headers(&req["headers"]),
                    post_data: worker::payload(req, &method, self.page.selection()),
                    method,
                })))
            }
            Some("Network.requestWillBeSent") => {
                let redirect = p
                    .get("redirectResponse")
                    .map(|info| worker::response(info).ok_or(Error::Unexpected("redirect event")))
                    .transpose()?
                    .map(Box::new);
                let hop = self.hops.advance(id, redirect.is_some(), self.capacity)?;
                let request = worker::RequestHead::parse(p)
                    .ok_or(Error::Unexpected("request event"))?
                    .capture(&self.page, id, hop);
                Ok(NetworkEvent::Request {
                    request: Box::new(request),
                    redirect,
                })
            }
            Some("Network.responseReceived") => {
                let response =
                    worker::response(&p["response"]).ok_or(Error::Unexpected("response event"))?;
                Ok(NetworkEvent::Response {
                    id: id.to_owned(),
                    response: Box::new(response),
                })
            }
            Some("Network.loadingFinished") => {
                self.hops.0.remove(id);
                Ok(NetworkEvent::Finished { id: id.to_owned() })
            }
            Some("Network.loadingFailed") => {
                self.hops.0.remove(id);
                Ok(NetworkEvent::Failed {
                    id: id.to_owned(),
                    cancelled: p["canceled"].as_bool(),
                })
            }
            _ => Err(Error::Unexpected("network event")),
        }
    }
}
