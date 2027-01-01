//! The dispatcher never awaits a listener. Events carry a byte permit until consumed.

#[cfg(test)]
mod tests;

use crate::{CancellationToken, Error, Failure, Result, Url, deadline::Deadline};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{self, Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

const MAX_FRAME: usize = 24 * 1024 * 1024;
const MAX_COMMAND: usize = 2 * 1024 * 1024;
const COMMAND_BUDGET: usize = 8 * 1024 * 1024;
// The dispatcher must continue to route control replies even when capture
// workers are slow. Never wait for response memory in the reader task.
const REPLY_BUDGET: usize = 2 * MAX_FRAME;
const MAX_PENDING: usize = 64;

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn disconnected() -> Error {
    Error::Transport {
        phase: "CDP",
        kind: Failure::Disconnected,
    }
}

fn malformed() -> Error {
    Error::Transport {
        phase: "CDP",
        kind: Failure::Protocol,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Events {
    Network,
    Navigation,
    Fetch,
}

impl Events {
    fn accepts(self, method: &str, params: &Value) -> bool {
        match self {
            Self::Network => matches!(
                method,
                "Network.requestWillBeSent"
                    | "Network.responseReceived"
                    | "Network.loadingFinished"
                    | "Network.loadingFailed"
            ),
            Self::Navigation => match method {
                "Page.frameNavigated"
                | "Page.loadEventFired"
                | "Page.navigatedWithinDocument"
                | "Network.loadingFailed" => true,
                "Network.requestWillBeSent" | "Network.responseReceived" => {
                    params["type"] == "Document"
                }
                _ => false,
            },
            Self::Fetch => method == "Fetch.requestPaused",
        }
    }
}

pub(super) struct Packet {
    pub message: Arc<Value>,
    pub bytes: usize,
    _permit: OwnedSemaphorePermit,
}

struct Listener {
    filter: Events,
    tx: mpsc::Sender<Packet>,
    budget: Arc<Semaphore>,
    lost: Arc<AtomicU64>,
    loss: Arc<tokio::sync::Notify>,
}

struct Routes {
    cancel: CancellationToken,
    closed: CancellationToken,
    listeners: HashMap<u64, Listener>,
}

/// The registration is removed even if an awaiting action is abandoned.
pub(super) struct Tap {
    state: Weak<State>,
    session: String,
    id: u64,
    pub rx: mpsc::Receiver<Packet>,
    pub lost: Arc<AtomicU64>,
    pub loss: Arc<tokio::sync::Notify>,
}

impl Tap {
    pub fn unregister(&self) {
        if let Some(state) = self.state.upgrade()
            && let Some(routes) = lock(&state.sessions).get_mut(&self.session)
        {
            routes.listeners.remove(&self.id);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.unregister();
    }
}

struct Pending {
    session: Option<String>,
    method: &'static str,
    reply: oneshot::Sender<Result<(Value, OwnedSemaphorePermit)>>,
}

struct State {
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Pending>>,
    sessions: Mutex<HashMap<String, Routes>>,
    stopped: CancellationToken,
    slots: Semaphore,
    bytes: Arc<Semaphore>,
    replies: Arc<Semaphore>,
}

impl State {
    fn finish(&self, reason: Error) {
        self.stopped.cancel();
        self.slots.close();
        self.bytes.close();
        lock(&self.sessions).clear();
        for (_, call) in lock(&self.pending).drain() {
            let _ = call.reply.send(Err(reason.clone()));
        }
    }

    fn dispatch(&self, raw: &str) -> Result<()> {
        let mut msg: Value = serde_json::from_str(raw).map_err(|_| malformed())?;
        if let Some(id) = msg["id"].as_u64() {
            let Some(call) = lock(&self.pending).remove(&id) else {
                // The caller cancelled after the write, so the late reply has no recipient.
                return Ok(());
            };
            // Only a well-formed, unambiguous reply can acknowledge a command.
            // A malformed error must not make a queued write look safe to retry.
            let outcome = if msg["sessionId"].as_str() != call.session.as_deref()
                || msg.get("sessionId").is_some_and(|v| !v.is_string())
            {
                Err(malformed())
            } else if let Some(e) = msg.get("error") {
                match (e["code"].as_i64(), msg.get("result")) {
                    (Some(code), None) => Err(Error::Protocol {
                        method: call.method,
                        code,
                    }),
                    _ => Err(malformed()),
                }
            } else {
                msg.get_mut("result")
                    .filter(|value| value.is_object())
                    .map(Value::take)
                    .ok_or_else(malformed)
                    .and_then(|value| {
                        self.replies
                            .clone()
                            .try_acquire_many_owned(raw.len() as u32)
                            .map(|permit| (value, permit))
                            .map_err(|_| Error::Limit {
                                resource: "queued CDP reply bytes",
                                limit: REPLY_BUDGET,
                            })
                    })
            };
            let _ = call.reply.send(outcome);
            return Ok(());
        }
        let message = Arc::new(msg);
        let method = message["method"].as_str().ok_or_else(malformed)?;
        let params = &message["params"];
        if method == "Target.detachedFromTarget" {
            if let Some(session) = params["sessionId"].as_str() {
                let signals = lock(&self.sessions)
                    .get(session)
                    .map(|s| (s.cancel.clone(), s.closed.clone()));
                if let Some((cancel, closed)) = signals {
                    closed.cancel();
                    cancel.cancel();
                }
                if let Some(routes) = lock(&self.sessions).get_mut(session) {
                    routes.listeners.clear();
                }
                lock(&self.pending).retain(|_, p| p.session.as_deref() != Some(session));
            }
            return Ok(());
        }
        let Some(session) = message["sessionId"].as_str() else {
            return Ok(());
        };
        let bytes = u32::try_from(raw.len()).map_err(|_| malformed())?;
        let mut pressure = None;
        let sessions = lock(&self.sessions);
        let Some(routes) = sessions.get(session) else {
            return Ok(());
        };
        for tap in routes.listeners.values() {
            if !tap.filter.accepts(method, params) {
                continue;
            }
            let sent = tap
                .budget
                .clone()
                .try_acquire_many_owned(bytes)
                .ok()
                .is_some_and(|permit| {
                    tap.tx
                        .try_send(Packet {
                            message: message.clone(),
                            bytes: raw.len(),
                            _permit: permit,
                        })
                        .is_ok()
                });
            if !sent {
                let lost = tap.lost.fetch_add(1, Ordering::Relaxed) + 1;
                if lost.is_power_of_two() {
                    pressure = Some(lost);
                }
                tap.loss.notify_one();
            }
        }
        drop(sessions);
        if let Some(lost_events) = pressure {
            tracing::debug!(lost_events, "event queue pressure");
        }
        Ok(())
    }
}

struct Outgoing {
    id: u64,
    data: String,
    _permit: OwnedSemaphorePermit,
}

struct Channel {
    state: Arc<State>,
    tx: mpsc::Sender<Outgoing>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.state.stopped.cancel();
    }
}

#[derive(Clone)]
pub(super) struct Connection(Arc<Channel>);

/// Keep cancellation routing alive exactly as long as the attached page.
pub(super) struct Session {
    state: Weak<State>,
    pub id: String,
    pub closed: CancellationToken,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            lock(&state.sessions).remove(&self.id);
        }
    }
}

struct Registration<'a>(&'a State, u64);
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        lock(&self.0.pending).remove(&self.1);
    }
}

impl Connection {
    pub async fn connect(origin: &Url, token: Option<&str>) -> Result<(Self, String)> {
        if !matches!(origin.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback())
            && !matches!(origin.host(), Some(url::Host::Ipv6(ip)) if ip.is_loopback())
        {
            return Err(Error::Invalid("loopback CDP address"));
        }
        if origin.scheme() != "http"
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.path() != "/"
        {
            return Err(Error::Invalid("CDP discovery origin"));
        }
        let mut headers = http::HeaderMap::new();
        if let Some(token) = token {
            if token.trim().is_empty() {
                return Err(Error::Invalid("CDP token"));
            }
            let mut value = http::HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| Error::Invalid("CDP token"))?;
            value.set_sensitive(true);
            headers.insert(http::header::AUTHORIZATION, value);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| Error::Invalid("discovery configuration"))?;
        let mut url = origin.clone();
        url.set_path("/json/version");
        let mut response = client
            .get(url)
            .headers(headers.clone())
            .send()
            .await
            .map_err(|e| Error::Transport {
                phase: "CDP discovery",
                kind: if e.is_connect() {
                    Failure::Connect
                } else {
                    Failure::Disconnected
                },
            })?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(Error::Authentication("discovery")),
            _ => return Err(Error::Unexpected("discovery status")),
        }
        let mut raw = Vec::new();
        while let Some(bytes) = response.chunk().await.map_err(|_| malformed())? {
            if raw.len().saturating_add(bytes.len()) > 65536 {
                return Err(Error::Limit {
                    resource: "discovery bytes",
                    limit: 65536,
                });
            }
            raw.extend_from_slice(&bytes);
        }
        let info: Value = serde_json::from_slice(&raw).map_err(|_| malformed())?;
        let product = info["Browser"].as_str().ok_or_else(malformed)?.to_owned();
        let ws = Url::parse(
            info["webSocketDebuggerUrl"]
                .as_str()
                .ok_or_else(malformed)?,
        )
        .map_err(|_| malformed())?;
        if ws.scheme() != "ws"
            || ws.host() != origin.host()
            || ws.port_or_known_default() != origin.port_or_known_default()
            || !ws.username().is_empty()
            || ws.password().is_some()
            || ws.fragment().is_some()
        {
            return Err(Error::Unexpected("WebSocket origin"));
        }
        let mut request = ws.as_str().into_client_request().map_err(|_| malformed())?;
        request.headers_mut().extend(headers);
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME))
            .max_write_buffer_size(COMMAND_BUDGET);
        let (socket, _) = connect_async_with_config(request, Some(config), true)
            .await
            .map_err(|e| match e {
                tungstenite::Error::Http(res) if matches!(res.status().as_u16(), 401 | 403) => {
                    Error::Authentication("WebSocket upgrade")
                }
                _ => Error::Transport {
                    phase: "WebSocket upgrade",
                    kind: Failure::Connect,
                },
            })?;
        let (mut sink, mut stream) = socket.split();
        let state = Arc::new(State {
            next: AtomicU64::new(1),
            pending: Mutex::default(),
            sessions: Mutex::default(),
            stopped: CancellationToken::new(),
            slots: Semaphore::new(MAX_PENDING),
            bytes: Arc::new(Semaphore::new(COMMAND_BUDGET)),
            replies: Arc::new(Semaphore::new(REPLY_BUDGET)),
        });
        let (tx, mut rx) = mpsc::channel::<Outgoing>(MAX_PENDING);
        let writer = state.clone();
        let write = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = writer.stopped.cancelled() => break,
                    msg = rx.recv() => {
                        let Some(frame) = msg else { break; };
                        if !lock(&writer.pending).contains_key(&frame.id) { continue; }
                        let send = sink.send(Message::Text(frame.data.into()));
                        tokio::select! {
                            _ = writer.stopped.cancelled() => break,
                            result = send => if result.is_err() { break; }
                        }
                    }
                }
            }
            writer.finish(disconnected());
        });
        let reader = state.clone();
        let read = tokio::spawn(async move {
            let reason = loop {
                tokio::select! {
                    biased;
                    _ = reader.stopped.cancelled() => break disconnected(),
                    frame = stream.next() => match frame {
                        Some(Ok(Message::Text(raw))) => if let Err(e) = reader.dispatch(&raw) { break e; },
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        Some(Err(tungstenite::Error::Capacity(_))) => break Error::Limit { resource:"CDP frame bytes",limit:MAX_FRAME },
                        Some(Ok(Message::Binary(_))) => break malformed(),
                        _ => break disconnected(),
                    }
                }
            };
            reader.finish(reason);
        });
        Ok((
            Self(Arc::new(Channel {
                state,
                tx,
                tasks: Mutex::new(vec![read, write]),
            })),
            product,
        ))
    }

    pub async fn wait_disconnected(&self) {
        self.0.state.stopped.cancelled().await;
    }

    pub fn session(
        &self,
        id: String,
        cancel: &CancellationToken,
        closed: CancellationToken,
    ) -> Result<Session> {
        let state = &self.0.state;
        let mut sessions = lock(&state.sessions);
        if state.stopped.is_cancelled() {
            return Err(disconnected());
        }
        if sessions.contains_key(&id) {
            return Err(Error::Unexpected("duplicate CDP session"));
        }
        sessions.insert(
            id.clone(),
            Routes {
                cancel: cancel.clone(),
                closed: closed.clone(),
                listeners: HashMap::new(),
            },
        );
        Ok(Session {
            state: Arc::downgrade(state),
            id,
            closed,
        })
    }

    pub fn listen(&self, session: &str, filter: Events, count: usize, bytes: usize) -> Result<Tap> {
        let state = &self.0.state;
        let id = state.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(count);
        let lost = Arc::new(AtomicU64::new(0));
        let loss = Arc::new(tokio::sync::Notify::new());
        let mut sessions = lock(&state.sessions);
        if state.stopped.is_cancelled() {
            return Err(disconnected());
        }
        let routes = sessions
            .get_mut(session)
            .filter(|s| !s.cancel.is_cancelled())
            .ok_or(Error::Closed("CDP session"))?;
        routes.listeners.insert(
            id,
            Listener {
                filter,
                tx,
                budget: Arc::new(Semaphore::new(bytes)),
                lost: lost.clone(),
                loss: loss.clone(),
            },
        );
        Ok(Tap {
            state: Arc::downgrade(state),
            session: session.into(),
            id,
            rx,
            lost,
            loss,
        })
    }

    pub async fn call(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
        deadline: Deadline,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        let state = &self.0.state;
        let mut queued = false;
        let started = tokio::time::Instant::now();
        let result = deadline
            .run(cancel, method, async {
                let _slot = state.slots.acquire().await.map_err(|_| disconnected())?;
                let id = state.next.fetch_add(1, Ordering::Relaxed);
                let mut obj = json!({"id":id,"method":method});
                obj["params"] = params;
                if let Some(key) = session {
                    obj["sessionId"] = key.into();
                }
                let data = obj.to_string();
                drop(obj);
                if data.len() > MAX_COMMAND {
                    return Err(Error::Limit {
                        resource: "CDP command bytes",
                        limit: MAX_COMMAND,
                    });
                }
                let permit = state
                    .bytes
                    .clone()
                    .acquire_many_owned(data.len() as u32)
                    .await
                    .map_err(|_| disconnected())?;
                let (tx, rx) = oneshot::channel();
                let _guard = Registration(state, id);
                {
                    let mut pending = lock(&state.pending);
                    if state.stopped.is_cancelled() {
                        return Err(disconnected());
                    }
                    pending.insert(
                        id,
                        Pending {
                            session: session.map(String::from),
                            method,
                            reply: tx,
                        },
                    );
                }
                self.0
                    .tx
                    .send(Outgoing {
                        id,
                        data,
                        _permit: permit,
                    })
                    .await
                    .map_err(|_| disconnected())?;
                queued = true;
                let (value, _permit) = rx.await.map_err(|_| disconnected())??;
                Ok(value)
            })
            .await;
        let effect = matches!(
            method,
            "Runtime.evaluate"
                | "Runtime.callFunctionOn"
                | "HeapProfiler.collectGarbage"
                | "Page.navigate"
                | "Page.reload"
                | "Network.setCookies"
                | "Network.deleteCookies"
                | "Storage.setCookies"
                | "Input.dispatchMouseEvent"
                | "Input.insertText"
                | "Target.createTarget"
                | "Target.createBrowserContext"
                | "Target.closeTarget"
                | "Target.disposeBrowserContext"
                | "Fetch.continueRequest"
                | "Fetch.failRequest"
                | "Fetch.enable"
                | "Fetch.disable"
                | "Emulation.setTimezoneOverride"
                | "Browser.setWindowBounds"
                | "Network.setBlockedURLs"
        );
        result.map_err(|e| {
            let error=if queued && effect && !matches!(e, Error::Protocol { .. }) { e.uncertain(method) } else { e };
            tracing::debug!(phase=method,queued,elapsed_ms=started.elapsed().as_millis() as u64,%error,"CDP command failed");
            error
        })
    }

    pub async fn cleanup(&self, method: &'static str, params: Value) -> Result<Value> {
        self.call(
            None,
            method,
            params,
            Deadline::after(Duration::from_secs(3))?,
            &CancellationToken::new(),
        )
        .await
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.0.state.stopped.cancel();
        let tasks = std::mem::take(&mut *lock(&self.0.tasks));
        for task in tasks {
            task.await
                .map_err(|_| Error::Unexpected("CDP task shutdown"))?;
        }
        Ok(())
    }
}
