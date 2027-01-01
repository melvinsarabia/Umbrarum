//! Browser ownership. Only resources created by this connection are disposed.

mod builder;
mod cdp;
mod chrome;
pub(crate) mod filter;
pub(crate) mod network;
mod page;
mod process;

pub use builder::{BrowserBuilder, Capability, Engine, Selection};
pub use chrome::WindowSize;
pub use page::{Locator, Navigation, Page};

use crate::{CancellationToken, Error, Result, Url, deadline::Deadline};
use cdp::{Connection, lock};
use futures_util::{StreamExt, stream};
use process::Owned;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::{RwLock, watch};

/// Starts teardown once, independently of the lifetime of any close waiter.
#[derive(Default)]
struct Close(OnceLock<watch::Receiver<Option<Result<()>>>>);

impl Close {
    async fn run(&self, task: impl Future<Output = Result<()>> + Send + 'static) -> Result<()> {
        let mut state = self
            .0
            .get_or_init(|| {
                let (tx, rx) = watch::channel(None);
                tokio::spawn(async move {
                    tx.send_replace(Some(task.await));
                });
                rx
            })
            .clone();
        loop {
            if let Some(done) = state.borrow().clone() {
                return done;
            }
            state
                .changed()
                .await
                .map_err(|_| Error::Unexpected("close worker"))?;
        }
    }
    fn started(&self) -> bool {
        self.0.get().is_some()
    }
}

fn on_drop(task: impl Future<Output = Result<()>> + Send + 'static) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            if let Err(error) = task.await {
                tracing::warn!(%error, "best-effort browser cleanup failed");
            }
        });
    }
}

fn id(response: &Value, field: &'static str) -> Result<String> {
    response[field]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 512)
        .map(str::to_owned)
        .ok_or(Error::Unexpected(field))
}

struct BrowserState {
    selection: Selection,
    origin: Url,
    product: String,
    conn: Connection,
    owned: Mutex<Option<Owned>>,
    timeout: Duration,
    cancel: CancellationToken,
    contexts: Mutex<HashMap<String, CancellationToken>>,
    creation: RwLock<()>,
    close: Close,
}

impl Drop for BrowserState {
    fn drop(&mut self) {
        self.cancel.cancel();
        let child = lock(&self.owned).take();
        if child.is_some() || !self.close.started() {
            let ids = std::mem::take(&mut *lock(&self.contexts));
            on_drop(shutdown(
                self.conn.clone(),
                child,
                ids,
                self.selection.engine,
            ));
        }
    }
}

async fn shutdown(
    conn: Connection,
    child: Option<Owned>,
    ids: HashMap<String, CancellationToken>,
    engine: Engine,
) -> Result<()> {
    let mut result = Ok(());
    {
        let deadline = Deadline::after(Duration::from_secs(3))?;
        let cancel = CancellationToken::new();
        let mut contexts = stream::iter(ids)
            .map(|(id, closed)| {
                let dispose = conn.call(
                    None,
                    "Target.disposeBrowserContext",
                    json!({"browserContextId":id}),
                    deadline,
                    &cancel,
                );
                async move {
                    dispose.await?;
                    closed.cancel();
                    Ok::<_, Error>(())
                }
            })
            .buffer_unordered(16);
        while let Some(disposed) = contexts.next().await {
            if let Err(e) = disposed {
                result = Err(e);
            }
        }
    }
    let graceful = if child.is_some() && engine == Engine::Chrome {
        conn.cleanup("Browser.close", json!({})).await.is_ok()
    } else {
        false
    };
    let socket = conn.shutdown().await;
    let process = match child {
        Some(child) => child.stop(graceful).await,
        None => Ok(()),
    };
    tracing::debug!(
        ?engine,
        ok = result.is_ok() && socket.is_ok() && process.is_ok(),
        "browser closed"
    );
    process.and(socket).and(result)
}

/// A single CDP connection and, for a launched browser, its process.
///
/// Clones share ownership. Await [`Self::close`] for deterministic shutdown.
#[derive(Clone)]
pub struct Browser(Arc<BrowserState>);

impl Browser {
    fn new(
        selection: Selection,
        origin: Url,
        product: String,
        conn: Connection,
        owned: Option<Owned>,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Self {
        Self(Arc::new(BrowserState {
            selection,
            origin,
            product,
            conn,
            owned: Mutex::new(owned),
            timeout,
            cancel,
            contexts: Mutex::default(),
            creation: RwLock::default(),
            close: Close::default(),
        }))
    }

    /// Configure launch, attachment, capability requirements and deadlines.
    ///
    /// # Examples
    /// ```no_run
    /// use umbrarum::{Browser, Engine, Result};
    ///
    /// async fn read_title(executable: &std::path::Path, url: &str) -> Result<String> {
    ///     let browser = Browser::builder()
    ///         .executable(Engine::Obscura, executable)
    ///         .connect().await?;
    ///     let title = async {
    ///         let context = browser.new_context().await?;
    ///         let page = context.new_page().await?;
    ///         page.navigate(url).await?;
    ///         page.evaluate::<String>("document.title").await
    ///     }.await;
    ///     browser.close().await?;
    ///     title
    /// }
    /// ```
    pub fn builder() -> BrowserBuilder {
        BrowserBuilder::default()
    }

    /// Selected engine and decision reason.
    pub fn selection(&self) -> Selection {
        self.0.selection
    }

    /// The product string reported by the endpoint. It can differ from the actual engine.
    pub fn reported_product(&self) -> &str {
        &self.0.product
    }

    /// Local discovery origin without credentials. Treat control endpoints as private.
    pub fn endpoint(&self) -> &Url {
        &self.0.origin
    }

    /// An owned process ID, if this handle still supervises a process.
    pub fn process_id(&self) -> Option<u32> {
        lock(&self.0.owned).as_ref().and_then(Owned::pid)
    }

    /// Wait until the DevTools connection stops, including local shutdown.
    ///
    /// Returns immediately for a connection that already stopped. Neither
    /// closing one tab nor cancelling a page ends a live connection. Dropping
    /// this wait has no effect. Still await [`Self::close`] to reap an owned
    /// process and remove its temporary profile after a disconnect.
    pub async fn wait_disconnected(&self) {
        self.0.conn.wait_disconnected().await;
    }

    /// Create an isolated context without navigating.
    ///
    /// # Errors
    /// Returns cancellation, timeout or protocol errors if the context cannot be created.
    pub async fn new_context(&self) -> Result<Context> {
        let browser = self.clone();
        tokio::spawn(async move {
            let state = &browser.0;
            let _creating = state.creation.read().await;
            if state.close.started() || state.cancel.is_cancelled() {
                return Err(Error::Closed("browser"));
            }
            let result = state
                .conn
                .call(
                    None,
                    "Target.createBrowserContext",
                    json!({"disposeOnDetach":true}),
                    Deadline::after(state.timeout)?,
                    &state.cancel,
                )
                .await?;
            let key = id(&result, "browserContextId")?;
            let closed = CancellationToken::new();
            match lock(&state.contexts).entry(key.clone()) {
                Entry::Vacant(entry) => {
                    entry.insert(closed.clone());
                }
                Entry::Occupied(_) => return Err(Error::Unexpected("duplicate browser context")),
            }
            Ok(Context(Arc::new(ContextState {
                browser: browser.clone(),
                id: key,
                cancel: state.cancel.child_token(),
                closed,
                creation: RwLock::default(),
                close: Close::default(),
            })))
        })
        .await
        .map_err(|_| Error::Unexpected("context creation worker"))?
    }

    /// Dispose owned contexts, disconnect and reap the owned browser, if any.
    /// Concurrent or repeated callers observe the same result.
    ///
    /// # Errors
    /// Reports a cleanup error after attempting all remaining shutdown phases.
    pub async fn close(&self) -> Result<()> {
        let state = self.0.clone();
        self.0
            .close
            .run(async move {
                state.cancel.cancel();
                let _exclusive = state.creation.write().await;
                let child = lock(&state.owned).take();
                let ids = std::mem::take(&mut *lock(&state.contexts));
                shutdown(state.conn.clone(), child, ids, state.selection.engine).await
            })
            .await
    }
}

struct ContextState {
    browser: Browser,
    id: String,
    cancel: CancellationToken,
    closed: CancellationToken,
    creation: RwLock<()>,
    close: Close,
}

impl Drop for ContextState {
    fn drop(&mut self) {
        self.cancel.cancel();
        if !self.close.started() && !self.browser.0.close.started() {
            on_drop(dispose(self.browser.clone(), self.id.clone()));
        }
    }
}

async fn dispose(browser: Browser, id: String) -> Result<()> {
    let state = &browser.0;
    let _active = state.creation.read().await;
    // Claim disposal before sending. A lost acknowledgement must never cause
    // shutdown to repeat the same command. Created contexts use disposeOnDetach.
    let Some(closed) = lock(&state.contexts).remove(&id) else {
        return Ok(());
    };
    state
        .conn
        .cleanup(
            "Target.disposeBrowserContext",
            json!({"browserContextId":id}),
        )
        .await?;
    closed.cancel();
    Ok(())
}

/// A browser context with independent cookies, storage, pages and cancellation.
#[derive(Clone)]
pub struct Context(Arc<ContextState>);

impl Context {
    /// Create an owned tab in this context at about:blank.
    ///
    /// # Errors
    /// Reports closed contexts, cancellation, timeouts and target attachment failures.
    pub async fn new_page(&self) -> Result<Page> {
        let context = self.clone();
        tokio::spawn(async move {
            let _active = context.0.creation.read().await;
            let _browser = context.0.browser.0.creation.read().await;
            if context.0.close.started() || context.0.cancel.is_cancelled() {
                return Err(Error::Closed("context"));
            }
            Page::open(context.clone()).await
        })
        .await
        .map_err(|_| Error::Unexpected("tab creation worker"))?
    }

    /// Signal cancellation to this context without terminating its siblings.
    pub fn cancellation(&self) -> CancellationToken {
        self.0.cancel.clone()
    }

    /// Cancel pending work and dispose all of this context's pages.
    ///
    /// # Errors
    /// Reports failure to confirm disposal. Repeated callers see the same result.
    pub async fn close(&self) -> Result<()> {
        let state = self.0.clone();
        self.0
            .close
            .run(async move {
                state.cancel.cancel();
                let _exclusive = state.creation.write().await;
                dispose(state.browser.clone(), state.id.clone()).await
            })
            .await
    }
}
