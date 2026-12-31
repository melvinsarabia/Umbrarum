use super::{
    Capture, Captured, Exchange, Item, Lease, Metrics, Missing, NetworkRequest, NetworkResponse,
    Page, Terminal,
};
use crate::{
    Bytes, CancellationToken, Capability, Engine, Error, Failure, HeaderMap, HeaderName,
    HeaderValue, Method, Selection, Url,
    browser::cdp::{Packet, Tap},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
};
use tokio::{sync::mpsc, task::JoinSet};

fn timestamp(params: &Value) -> Option<std::time::Duration> {
    std::time::Duration::try_from_secs_f64(params["timestamp"].as_f64()?).ok()
}

fn elapsed(item: &Item, p: &Value) -> Option<std::time::Duration> {
    timestamp(p)?.checked_sub(item.exchange.request.timestamp?)
}

pub(super) fn headers(value: &Value) -> Captured<HeaderMap> {
    let Some(fields) = value.as_object() else {
        return Captured::Unavailable(Missing::NotReported);
    };
    let mut map = HeaderMap::new();
    for (name, values) in fields {
        let (Ok(name), Some(values)) = (HeaderName::from_bytes(name.as_bytes()), values.as_str())
        else {
            return Captured::Unavailable(Missing::Invalid);
        };
        for v in values.split('\n') {
            let Ok(mut field) = HeaderValue::from_str(v.trim_end_matches('\r')) else {
                return Captured::Unavailable(Missing::Invalid);
            };
            field.set_sensitive(true);
            if map.try_append(name.clone(), field).is_err() {
                return Captured::Unavailable(Missing::Invalid);
            }
        }
    }
    Captured::Complete(map)
}

pub(super) fn payload(req: &Value, method: &Method, selection: Selection) -> Captured<Bytes> {
    if let Some(parts) = req["postDataEntries"].as_array().filter(|a| !a.is_empty()) {
        let mut bytes = Vec::new();
        for part in parts {
            let Some(encoded) = part["bytes"].as_str() else {
                return Captured::Unavailable(Missing::NotReported);
            };
            if STANDARD.decode_vec(encoded, &mut bytes).is_err() {
                return Captured::Unavailable(Missing::Invalid);
            }
        }
        return Captured::Complete(bytes.into());
    }
    if let Some(text) = req["postData"].as_str() {
        return Captured::Complete(Bytes::copy_from_slice(text.as_bytes()));
    }
    if req["hasPostData"] == true || matches!(*method, Method::POST | Method::PATCH | Method::PUT) {
        Captured::Unavailable(if selection.supports(Capability::PostData) {
            Missing::NotReported
        } else {
            Missing::Unsupported
        })
    } else {
        Captured::Skipped
    }
}

// Parse the same canonical identity for live events and filtered captures.
// Headers and uploads are only decoded after a capture reserves its budget.
pub(super) struct RequestHead<'a> {
    params: &'a Value,
    method: Method,
    url: Url,
    resource: &'a str,
}

impl<'a> RequestHead<'a> {
    pub(super) fn parse(params: &'a Value) -> Option<Self> {
        let req = &params["request"];
        Some(Self {
            params,
            method: Method::from_bytes(req["method"].as_str()?.as_bytes()).ok()?,
            url: Url::parse(req["url"].as_str()?).ok()?,
            resource: params["type"].as_str().unwrap_or("Other"),
        })
    }

    pub(super) fn capture(self, page: &Page, key: &str, hop: u32) -> NetworkRequest {
        let req = &self.params["request"];
        let mut fields = headers(&req["headers"]);
        if fields.value().is_some_and(HeaderMap::is_empty) && page.engine() == Engine::Obscura {
            fields = Captured::Unavailable(if page.selection().obscura_extension {
                Missing::NotReported
            } else {
                Missing::Unsupported
            });
        }
        NetworkRequest {
            owner: page.identity().clone(),
            id: key.into(),
            target: page.target().into(),
            session: page.session().into(),
            redirect_step: hop,
            timestamp: timestamp(self.params),
            url: self.url,
            resource_type: self.resource.to_owned(),
            headers: fields,
            post_data: payload(req, &self.method, page.selection()),
            method: self.method,
        }
    }
}

pub(super) fn response(info: &Value) -> Option<NetworkResponse> {
    let status = info["status"].as_f64()?;
    if status.fract() != 0.0 || !(100.0..=599.0).contains(&status) {
        return None;
    }
    Some(NetworkResponse {
        url: Url::parse(info["url"].as_str()?).ok()?,
        status: status as u16,
        headers: headers(&info["headers"]),
    })
}

fn expected_length(exchange: &Exchange) -> Option<usize> {
    let fields = exchange.response.as_ref()?.headers.value()?;
    if fields.contains_key(http::header::CONTENT_ENCODING)
        || fields.contains_key(http::header::TRANSFER_ENCODING)
    {
        return None;
    }
    fields
        .get(http::header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

fn decode(mut result: Value, limit: usize, expected: Option<usize>) -> Captured<Bytes> {
    let Some(Value::String(raw)) = result.get_mut("body").map(Value::take) else {
        return Captured::Unavailable(Missing::NotReported);
    };
    let bytes: Bytes = if result["base64Encoded"] == true {
        if raw.len() > limit.div_ceil(3).saturating_mul(4) {
            return Captured::Unavailable(Missing::TooLarge);
        }
        let Ok(decoded) = STANDARD.decode(raw) else {
            return Captured::Unavailable(Missing::Invalid);
        };
        decoded.into()
    } else if result["base64Encoded"] == false {
        raw.into()
    } else {
        return Captured::Unavailable(Missing::Invalid);
    };
    if bytes.len() > limit {
        Captured::Unavailable(Missing::TooLarge)
    } else if expected.is_some_and(|size| size != bytes.len()) {
        Captured::Unavailable(Missing::Invalid)
    } else {
        Captured::Complete(bytes)
    }
}

async fn body(page: Page, mut item: Item, limit: usize) -> Item {
    let result = match page.deadline() {
        Ok(deadline) => {
            page.call(
                "Network.getResponseBody",
                json!({"requestId":item.exchange.request.id}),
                deadline,
            )
            .await
        }
        Err(e) => Err(e),
    };
    let field = match result {
        Ok(out) => decode(out, limit, expected_length(&item.exchange)),
        Err(Error::Protocol { code, .. }) => Captured::Unavailable(Missing::Protocol(code)),
        Err(Error::Transport {
            kind: Failure::Protocol,
            ..
        }) => Captured::Unavailable(Missing::Invalid),
        Err(Error::Timeout(_) | Error::Cancelled(_)) => Captured::Unavailable(Missing::Unfinished),
        Err(Error::Limit {
            resource: "queued CDP reply bytes",
            ..
        }) => Captured::Unavailable(Missing::Budget),
        Err(Error::Limit { .. }) => Captured::Unavailable(Missing::TooLarge),
        Err(_) => Captured::Unavailable(Missing::Disconnected),
    };
    let actual = field.value().map_or(0, Bytes::len);
    item.lease.release(limit - actual);
    item.exchange.body = field;
    item
}

struct Observer {
    page: Page,
    config: Capture,
    stats: Arc<Metrics>,
    out: mpsc::Sender<Item>,
    pending: HashMap<String, Item>,
    redirects: super::Redirects,
    reads: JoinSet<Item>,
}

impl Observer {
    fn lost(&self) {
        let lost = self.stats.lost.fetch_add(1, Ordering::Relaxed) + 1;
        if lost.is_power_of_two() {
            tracing::debug!(
                lost_records = lost,
                pending_reads = self.reads.len(),
                "capture pressure"
            );
        }
        self.stats.loss.notify_one();
    }

    fn emit(&self, item: Item) {
        let e = &item.exchange;
        if e.terminal == Terminal::Failed {
            self.stats.failed.fetch_add(1, Ordering::Relaxed);
        }
        if e.terminal == Terminal::Unfinished || e.body.missing() == Some(Missing::Unfinished) {
            self.stats.unfinished.fetch_add(1, Ordering::Relaxed);
        }
        let bad_headers = self.config.require_headers
            && e.request.headers.value().is_none_or(HeaderMap::is_empty);
        let bad_post = self.config.require_post
            && e.request.method == Method::POST
            && e.request.post_data.value().is_none();
        let missing_response = e
            .response
            .as_ref()
            .is_none_or(|r| r.headers.missing().is_some());
        if e.body.missing().is_some() || bad_headers || bad_post || missing_response {
            self.stats.incomplete.fetch_add(1, Ordering::Relaxed);
        }
        if self.out.try_send(item).is_ok() {
            self.stats.recorded.fetch_add(1, Ordering::Relaxed);
        } else {
            self.lost();
        }
    }

    fn dispatch(&mut self, packet: Packet) {
        let method = packet.message["method"].as_str();
        let p = &packet.message["params"];
        let Some(key) = p["requestId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
        else {
            self.lost();
            return;
        };
        match method {
            Some("Network.requestWillBeSent") => {
                let redirect = p.get("redirectResponse").is_some();
                if let Some(mut previous) = self.pending.remove(key) {
                    if redirect && previous.lease.grow(packet.bytes, self.config.retained) {
                        previous.exchange.response = response(&p["redirectResponse"]);
                        previous.exchange.elapsed = elapsed(&previous, p);
                        previous.exchange.terminal = Terminal::Redirect;
                        previous.exchange.body = Captured::Skipped;
                    }
                    self.emit(previous);
                }
                let Ok(hop) = self.redirects.advance(key, redirect, self.config.in_flight) else {
                    self.lost();
                    return;
                };
                let Some(head) = RequestHead::parse(p) else {
                    self.lost();
                    return;
                };
                if !self.config.matches(&head.url, &head.method, head.resource) {
                    return;
                }
                self.stats.matched.fetch_add(1, Ordering::Relaxed);
                let mut lease = Lease {
                    stats: self.stats.clone(),
                    bytes: 0,
                };
                if self.pending.len() >= self.config.in_flight
                    || !lease.grow(packet.bytes, self.config.retained)
                {
                    self.lost();
                    return;
                }
                let exchange = Box::new(Exchange {
                    request: head.capture(&self.page, key, hop),
                    response: None,
                    terminal: Terminal::Unfinished,
                    elapsed: None,
                    body: Captured::Unavailable(Missing::Unfinished),
                });
                self.pending.insert(
                    key.into(),
                    Item {
                        exchange,
                        lease,
                        response_seen: false,
                    },
                );
            }
            Some("Network.responseReceived") => {
                let Some(item) = self.pending.get_mut(key) else {
                    return;
                };
                // A new redirect hop must have a new request event. Two
                // responses on this hop make even a later body read ambiguous.
                if item.response_seen || !item.lease.grow(packet.bytes, self.config.retained) {
                    self.pending.remove(key);
                    self.lost();
                    return;
                }
                item.response_seen = true;
                if let Some(resource) = p["type"].as_str()
                    && resource != item.exchange.request.resource_type
                {
                    resource.clone_into(&mut item.exchange.request.resource_type);
                }
                item.exchange.response = response(&p["response"]);
            }
            Some("Network.loadingFailed") => {
                self.redirects.0.remove(key);
                if let Some(mut item) = self.pending.remove(key) {
                    item.exchange.terminal = Terminal::Failed;
                    item.exchange.elapsed = elapsed(&item, p);
                    item.exchange.body = Captured::Unavailable(Missing::Failed);
                    self.emit(item);
                }
            }
            Some("Network.loadingFinished") => {
                self.redirects.0.remove(key);
                if let Some(mut item) = self.pending.remove(key) {
                    item.exchange.terminal = Terminal::Finished;
                    item.exchange.elapsed = elapsed(&item, p);
                    self.finish(item);
                }
            }
            _ => {}
        }
    }

    fn finish(&mut self, mut item: Item) {
        let e = &mut item.exchange;
        let limit = self.config.body_limit;
        e.body = if !self.config.bodies {
            Captured::Skipped
        } else if e.request.method == Method::HEAD
            || e.response
                .as_ref()
                .is_some_and(|r| matches!(r.status, 204 | 205 | 304))
        {
            Captured::Complete(Bytes::new())
        } else if expected_length(e).is_some_and(|n| n > limit) {
            Captured::Unavailable(Missing::TooLarge)
        } else if self.reads.len() >= self.config.reads {
            Captured::Unavailable(Missing::Busy)
        } else if !item.lease.grow(limit, self.config.retained) {
            Captured::Unavailable(Missing::Budget)
        } else {
            self.stats.pending.fetch_add(1, Ordering::Relaxed);
            self.reads.spawn(body(self.page.clone(), item, limit));
            return;
        };
        self.emit(item);
    }

    fn complete(&self, finished: std::result::Result<Item, tokio::task::JoinError>) {
        self.stats.pending.fetch_sub(1, Ordering::Relaxed);
        match finished {
            Ok(item) => self.emit(item),
            Err(_) => self.lost(),
        }
    }
}

pub(super) async fn run(
    page: Page,
    config: Capture,
    mut tap: Tap,
    out: mpsc::Sender<Item>,
    stats: Arc<Metrics>,
    stop: CancellationToken,
) -> bool {
    let cancel = page.cancellation();
    let mut obs = Observer {
        page,
        config,
        stats,
        out,
        pending: HashMap::new(),
        redirects: super::Redirects::default(),
        reads: JoinSet::new(),
    };
    let interrupted = loop {
        tokio::select! {
            biased;
            _=cancel.cancelled()=>break true,
            _=stop.cancelled()=>break tap.rx.is_closed(),
            Some(finished)=obs.reads.join_next(),if !obs.reads.is_empty()=>obs.complete(finished),
            packet=tap.rx.recv()=>match packet {
                Some(event)=>obs.dispatch(event),
                None=>break true,
            }
        }
    };
    tap.unregister();
    while let Ok(packet) = tap.rx.try_recv() {
        obs.dispatch(packet);
    }
    for (_, item) in std::mem::take(&mut obs.pending) {
        obs.emit(item);
    }
    let deadline = tokio::time::Instant::now() + obs.config.drain;
    while !obs.reads.is_empty() {
        match tokio::time::timeout_at(deadline, obs.reads.join_next()).await {
            Ok(Some(item)) => obs.complete(item),
            Ok(None) => break,
            Err(_) => {
                let count = obs.reads.len() as u64;
                obs.stats.unfinished.fetch_add(count, Ordering::Relaxed);
                obs.stats.lost.fetch_add(count, Ordering::Relaxed);
                obs.reads.shutdown().await;
                obs.stats.pending.store(0, Ordering::Relaxed);
                break;
            }
        }
    }
    interrupted
}
