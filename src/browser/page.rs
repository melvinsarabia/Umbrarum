use super::{
    Capability, Close, Context, Engine, Selection,
    cdp::{Connection, Events, Session},
    id, on_drop,
};
use crate::{CancellationToken, Error, Failure, Result, Url, deadline::Deadline};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    sync::Mutex,
    time::{Instant, sleep},
};

mod visual;

/// A document navigation, including redirects applied by the engine.
#[derive(Clone)]
#[non_exhaustive]
pub struct Navigation {
    /// Browser-reported final document URL.
    pub url: Url,
    /// Observed document status, absent for same-document navigation.
    pub status: Option<u16>,
    /// Time to the readiness event.
    pub elapsed: Duration,
}

struct PageState {
    context: Context,
    target: String,
    session: Session,
    identity: Arc<()>,
    cancel: CancellationToken,
    navigation: Mutex<Option<String>>,
    filtering: Arc<Mutex<()>>,
    close: Close,
}

impl Drop for PageState {
    fn drop(&mut self) {
        self.cancel.cancel();
        if !self.close.started()
            && !self.context.0.close.started()
            && !self.context.0.browser.0.close.started()
        {
            on_drop(close_target(
                self.context.clone(),
                self.target.clone(),
                self.session.closed.clone(),
            ));
        }
    }
}

async fn close_target(context: Context, target: String, closed: CancellationToken) -> Result<()> {
    let _active = context.0.creation.read().await;
    let browser = &context.0.browser.0;
    let _guard = browser.creation.read().await;
    if context.0.close.started() || browser.close.started() {
        return Ok(());
    }
    let response = browser
        .conn
        .cleanup("Target.closeTarget", json!({"targetId":target}))
        .await?;
    if response["success"].as_bool() == Some(false) {
        return Err(Error::Unexpected("target close"));
    }
    closed.cancel();
    Ok(())
}

/// An owned tab with session-routed commands. Clones refer to the same tab.
#[derive(Clone)]
pub struct Page(Arc<PageState>);

impl Page {
    pub(super) async fn open(context: Context) -> Result<Self> {
        let browser = &context.0.browser.0;
        let conn = &browser.conn;
        let deadline = Deadline::after(browser.timeout)?;
        let cancel = context.0.cancel.child_token();
        let target = id(
            &conn
                .call(
                    None,
                    "Target.createTarget",
                    json!({"browserContextId":context.0.id,"url":"about:blank"}),
                    deadline,
                    &cancel,
                )
                .await?,
            "targetId",
        )?;
        let attached = conn
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId":target,"flatten":true}),
                deadline,
                &cancel,
            )
            .await
            .and_then(|v| id(&v, "sessionId"))
            .and_then(|key| conn.session(key, &cancel, context.0.closed.child_token()));
        let session = match attached {
            Ok(key) => key,
            Err(e) => {
                conn.cleanup("Target.closeTarget", json!({"targetId":target}))
                    .await?;
                return Err(e);
            }
        };
        // These domains are independent on the new blank target. Queue them
        // in order and wait for all three acknowledgements before exposing it.
        let enable =
            |method, params| conn.call(Some(&session.id), method, params, deadline, &cancel);
        if let Err(e) = tokio::try_join!(
            biased;
            enable("Page.enable", json!({})),
            enable("Runtime.enable", json!({})),
            enable(
                "Network.enable",
                json!({"maxTotalBufferSize":100<<20,
                "maxResourceBufferSize":10<<20,"maxPostDataSize":1<<20}),
            ),
        ) {
            // The caller holds both creation guards. Re-entering either
            // RwLock via Page::close can deadlock behind a queued close.
            conn.cleanup("Target.closeTarget", json!({"targetId":target}))
                .await?;
            return Err(e);
        }
        Ok(Self(Arc::new(PageState {
            context,
            target,
            session,
            identity: Arc::new(()),
            cancel,
            navigation: Mutex::new(None),
            filtering: Arc::new(Mutex::new(())),
            close: Close::default(),
        })))
    }

    pub(super) fn conn(&self) -> &Connection {
        &self.0.context.0.browser.0.conn
    }
    pub(super) fn session(&self) -> &str {
        &self.0.session.id
    }
    pub(super) fn target(&self) -> &str {
        &self.0.target
    }
    pub(super) fn identity(&self) -> &Arc<()> {
        &self.0.identity
    }
    pub(super) fn filtering(&self) -> Arc<Mutex<()>> {
        self.0.filtering.clone()
    }
    pub(super) fn timeout(&self) -> Duration {
        self.0.context.0.browser.0.timeout
    }
    pub(crate) fn deadline(&self) -> Result<Deadline> {
        Deadline::after(self.timeout())
    }
    pub(crate) async fn call(
        &self,
        method: &'static str,
        params: Value,
        deadline: Deadline,
    ) -> Result<Value> {
        if self.0.close.started() {
            return Err(Error::Closed("page"));
        }
        self.conn()
            .call(
                Some(self.session()),
                method,
                params,
                deadline,
                &self.0.cancel,
            )
            .await
    }

    /// Engine selected before this page was opened.
    pub fn engine(&self) -> Engine {
        self.selection().engine
    }

    /// The connection's verified profile, including any explicitly enabled extension.
    pub fn selection(&self) -> Selection {
        self.0.context.0.browser.selection()
    }

    /// Signal cancellation to this page and its listeners.
    pub fn cancellation(&self) -> CancellationToken {
        self.0.cancel.clone()
    }

    /// Wait for this page handle to close, independently of operation cancellation.
    ///
    /// An acknowledged page or context close, or a DevTools session detach,
    /// ends this wait. A detach alone does not prove the underlying tab was
    /// destroyed. A previous close is remembered. Dropping the wait does not
    /// close a tab or send a command. Use [`super::Browser::wait_disconnected`]
    /// to observe the entire connection separately.
    ///
    /// # Errors
    /// Returns [`Error::Transport`] with [`Failure::Disconnected`] if the
    /// connection stops before a page closure is observed.
    pub async fn wait_closed(&self) -> Result<()> {
        tokio::select! {
            biased;
            _ = self.0.session.closed.cancelled() => Ok(()),
            _ = self.conn().wait_disconnected() => Err(super::cdp::disconnected()),
        }
    }

    /// Navigate once and wait for document readiness and the final document status.
    ///
    /// # Errors
    /// Reports invalid URLs, failed loads, timeouts, missing events and uncertain actions.
    pub async fn navigate(&self, url: impl AsRef<str>) -> Result<Navigation> {
        let url = Url::parse(url.as_ref()).map_err(|_| Error::Invalid("navigation URL"))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || url.password().is_some()
            || !url.username().is_empty()
        {
            return Err(Error::Invalid("navigation URL"));
        }
        self.load("Page.navigate", json!({"url":url.as_str()}))
            .await
    }

    /// Reload once, with the same readiness contract as [`Self::navigate`].
    ///
    /// # Errors
    /// Reports a failed or incomplete document load or an uncertain command outcome.
    pub async fn reload(&self) -> Result<Navigation> {
        self.load("Page.reload", json!({})).await
    }

    async fn load(&self, method: &'static str, params: Value) -> Result<Navigation> {
        let deadline = self.deadline()?;
        let start = Instant::now();
        let mut previous_frame = deadline
            .run(&self.0.cancel, "navigation slot", async {
                Ok(self.0.navigation.lock().await)
            })
            .await?;
        let mut tap = self
            .conn()
            .listen(self.session(), Events::Navigation, 128, 2 << 20)?;
        let reply = self.call(method, params, deadline).await?;
        if reply
            .get("errorText")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        {
            return Err(Error::Transport {
                phase: "navigation",
                kind: Failure::Transfer,
            });
        }
        let frame = reply["frameId"].as_str();
        let loader = reply["loaderId"].as_str();
        let status = deadline.run(&self.0.cancel, "document load", async {
            let mut documents = Vec::new();
            let mut main = frame.map(str::to_owned).or_else(||previous_frame.clone());
            let mut requests=std::collections::HashMap::new();
            let mut loaded = false;
            loop {
                let packet=tokio::select! {
                    biased;
                    _=tap.loss.notified()=>return Err(Error::Lagged {lost:tap.lost.load(Ordering::Relaxed)}),
                    packet=tap.rx.recv()=>packet.ok_or(Error::Closed("navigation event stream"))?,
                };
                let p = &packet.message["params"];
                match packet.message["method"].as_str() {
                    Some("Network.requestWillBeSent")=>{
                        if let (Some(request),Some(owner))=(p["requestId"].as_str(),p["frameId"].as_str()) {
                            requests.insert(request.to_owned(),(owner.to_owned(),p["loaderId"].as_str().map(str::to_owned)));
                            if requests.len()>128 {return Err(Error::Limit {resource:"navigation requests",limit:128});}
                        }
                    }
                    Some("Network.responseReceived") => {
                        if let Some(code) = p["response"]["status"].as_f64()
                            .filter(|v|v.fract()==0.0 && (100.0..=599.0).contains(v)) {
                            documents.push((p["frameId"].as_str().map(str::to_owned),p["loaderId"].as_str().map(str::to_owned),code as u16));
                            if documents.len()>128 {return Err(Error::Limit {resource:"navigation documents",limit:128});}
                        }
                    }
                    Some("Page.frameNavigated") if p["frame"]["parentId"].is_null() => {
                        if let Some(id) = p["frame"]["id"].as_str() {main = Some(id.to_owned());}
                    }
                    Some("Page.navigatedWithinDocument") if loader.is_none() && p["frameId"].as_str()==frame => return Ok(None),
                    Some("Page.loadEventFired") => loaded=true,
                    Some("Network.loadingFailed") if p["type"]=="Document" => {
                        let Some(request)=p["requestId"].as_str() else {continue;};
                        let top=requests.get(request).is_some_and(|(owner,id)|
                            main.as_ref()==Some(owner) && (loader.is_none() || id.as_deref()==loader));
                        if top || Some(request)==loader {
                            return Err(Error::Transport {phase:"document load",kind:Failure::Transfer});
                        }
                    }
                    _ => {}
                }
                if loaded && let Some((_,_,code)) = documents.iter().rev().find(|(f,l,_)|
                    (f==&main || (f.is_none() && loader.is_some() && l.as_deref()==loader)) &&
                    (self.engine()==Engine::Obscura || loader.is_none() || l.as_deref()==loader)
                ) { *previous_frame=main;return Ok(Some(*code)); }
            }
        }).await.map_err(|e|match e {
            Error::Timeout(_) | Error::Cancelled(_) | Error::Closed(_) | Error::Lagged {..} => e.uncertain(method),
            _ => e,
        })?;
        let final_url: String = self.eval("location.href", deadline).await?;
        let url = Url::parse(&final_url).map_err(|_| Error::Unexpected("final document URL"))?;
        let elapsed = start.elapsed();
        tracing::debug!(engine=?self.engine(),?status,elapsed_ms=elapsed.as_millis() as u64,"document ready");
        Ok(Navigation {
            url,
            status,
            elapsed,
        })
    }

    async fn eval<T: DeserializeOwned>(&self, expression: &str, deadline: Deadline) -> Result<T> {
        let mut out = self
            .call(
                "Runtime.evaluate",
                json!({"expression":expression,"returnByValue":true,"awaitPromise":true}),
                deadline,
            )
            .await?;
        if !out["exceptionDetails"].is_null() || !out["result"]["unserializableValue"].is_null() {
            return Err(Error::Evaluation);
        }
        if out["result"].get("value").is_none() && out["result"]["type"] != "undefined" {
            return Err(Error::Evaluation);
        }
        let mut value = out["result"]["value"].take();
        if self.engine() == Engine::Obscura {
            normalize_numbers(&mut value);
        }
        serde_json::from_value(value).map_err(|_| Error::Decode("JavaScript result"))
    }

    /// Evaluate a trusted JavaScript expression and await its JSON-compatible result.
    /// Pass untrusted data through [`Self::evaluate_with`].
    ///
    /// # Errors
    /// Reports script, conversion, protocol and deadline errors.
    pub async fn evaluate<T: DeserializeOwned>(&self, expression: &str) -> Result<T> {
        self.eval(expression, self.deadline()?).await
    }

    /// Call a trusted JavaScript function expression with a serialized data argument.
    /// JSON is parsed as data, including keys named `__proto__`.
    ///
    /// # Errors
    /// Reports serialization and [`Self::evaluate`] errors.
    pub async fn evaluate_with<T: DeserializeOwned>(
        &self,
        function: &str,
        argument: &impl Serialize,
    ) -> Result<T> {
        self.eval(&invocation(function, argument)?, self.deadline()?)
            .await
    }

    /// Wait for a trusted, side-effect-free JavaScript predicate expression.
    /// Only a false result repeats the check. Exceptions propagate immediately.
    ///
    /// # Errors
    /// Reports evaluation, cancellation or timeout errors.
    pub async fn wait_for(&self, predicate: &str) -> Result<()> {
        self.wait_expression(&format!("Boolean(({predicate}))"), self.deadline()?)
            .await
    }

    async fn poll_delay(&self, deadline: Deadline) -> Result<()> {
        deadline
            .run(&self.0.cancel, "page condition", async {
                sleep(Duration::from_millis(25)).await;
                Ok(())
            })
            .await
    }

    async fn wait_expression(&self, expression: &str, deadline: Deadline) -> Result<()> {
        loop {
            if self.eval::<bool>(expression, deadline).await? {
                return Ok(());
            }
            self.poll_delay(deadline).await?;
        }
    }

    /// A CSS locator. Each operation resolves the element against the current document.
    pub fn locator(&self, selector: impl Into<String>) -> Locator {
        Locator {
            page: self.clone(),
            selector: selector.into(),
        }
    }

    /// Return the serialized root element of the current document.
    ///
    /// # Errors
    /// Reports evaluation, conversion or deadline errors.
    pub async fn html(&self) -> Result<String> {
        self.evaluate("document.documentElement.outerHTML").await
    }

    /// Dispatch one wheel input in CSS pixels at the given viewport coordinates.
    ///
    /// # Errors
    /// Reports failed input, cancellation or an uncertain outcome.
    pub async fn wheel(&self, x: i32, y: i32, delta_y: i32) -> Result<()> {
        self.call(
            "Input.dispatchMouseEvent",
            json!({"type":"mouseWheel","x":x,"y":y,
            "deltaX":0,"deltaY":delta_y}),
            self.deadline()?,
        )
        .await?;
        Ok(())
    }

    /// Read matching XPath text. On Obscura this translates HTML tag paths such
    /// as `//main/ul/li` and `//ul//li` to CSS. Only lowercase tag names, child
    /// and descendant steps are supported there. Chrome uses native XPath.
    ///
    /// # Errors
    /// Reports unqualified expressions on Obscura, evaluation and deadline errors.
    pub async fn xpath_texts(&self, xpath: &str) -> Result<Vec<String>> {
        if self.engine() == Engine::Obscura {
            let selector =
                html_path(xpath).ok_or(Error::Unsupported("XPath outside the HTML tag subset"))?;
            return self.locator(selector).texts().await;
        }
        self.evaluate_with("p=>{const x=document.evaluate(p,document,null,7,null);return Array.from({length:x.snapshotLength},(_,i)=>x.snapshotItem(i).textContent)}",&xpath).await
    }

    /// Ask Chrome to collect unreachable JavaScript objects for this target.
    ///
    /// This is an explicit maintenance operation for long-lived pages. It can
    /// pause work in the same renderer and change when weak references expire.
    /// Acknowledgement does not guarantee a smaller process or a specific
    /// number of freed bytes. Umbrarum never schedules collection on its own.
    ///
    /// # Errors
    /// Returns [`Error::Unsupported`] without [`Capability::GarbageCollection`].
    /// A timeout, cancellation or disconnect after sending the command can
    /// leave its outcome unknown. Dropping the future cannot stop a collection
    /// that Chrome has already begun.
    pub async fn collect_garbage(&self) -> Result<()> {
        self.selection().require(Capability::GarbageCollection)?;
        self.call("HeapProfiler.collectGarbage", json!({}), self.deadline()?)
            .await?;
        Ok(())
    }

    /// Set an IANA time zone and confirm the browser's reported identifier.
    ///
    /// # Errors
    /// Rejects unqualified engines, invalid identifiers and an unverified result.
    pub async fn set_timezone(&self, name: &str) -> Result<()> {
        self.selection().require(Capability::TimeZone)?;
        let deadline = self.deadline()?;
        self.call(
            "Emulation.setTimezoneOverride",
            json!({"timezoneId":name}),
            deadline,
        )
        .await?;
        let observed: String = self
            .eval("Intl.DateTimeFormat().resolvedOptions().timeZone", deadline)
            .await?;
        if observed != name {
            return Err(Error::Unexpected("time zone verification"));
        }
        Ok(())
    }

    /// Set URL blocking patterns using CDP wildcards. Pass an empty slice to clear them.
    ///
    /// # Errors
    /// Returns protocol, cancellation and deadline errors.
    pub async fn block_urls(&self, patterns: &[&str]) -> Result<()> {
        self.call(
            "Network.setBlockedURLs",
            json!({"urls":patterns}),
            self.deadline()?,
        )
        .await?;
        Ok(())
    }

    /// Cancel this tab's operations and close only its owned target.
    ///
    /// # Errors
    /// Reports failure to confirm target closure.
    pub async fn close(&self) -> Result<()> {
        let state = self.0.clone();
        self.0
            .close
            .run(async move {
                state.cancel.cancel();
                close_target(
                    state.context.clone(),
                    state.target.clone(),
                    state.session.closed.clone(),
                )
                .await
            })
            .await
    }
}

// Parse a small grammar before constructing CSS. Never pass a selector or
// predicate from an unrecognized XPath through as if it had XPath semantics.
fn html_path(xpath: &str) -> Option<String> {
    let mut rest = xpath.strip_prefix("//")?;
    let mut css = String::with_capacity(rest.len());
    loop {
        let end = rest.find('/').unwrap_or(rest.len());
        let tag = &rest[..end];
        if !tag.as_bytes().first()?.is_ascii_lowercase()
            || !tag
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
        css.push_str(tag);
        rest = &rest[end..];
        if rest.is_empty() {
            return Some(css);
        }
        if let Some(next) = rest.strip_prefix("//") {
            css.push(' ');
            rest = next;
        } else {
            css.push_str(" > ");
            rest = &rest[1..];
        }
    }
}

// Obscura writes integral JavaScript numbers as JSON floats, even for DOM counts.
// Convert only exactly representable safe integers. Leave fractional values alone.
fn normalize_numbers(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(normalize_numbers),
        Value::Object(fields) => fields.values_mut().for_each(normalize_numbers),
        Value::Number(num) if num.is_f64() => {
            if let Some(n) = num.as_f64()
                && n.fract() == 0.0
                && n.abs() <= 9_007_199_254_740_991.0
            {
                *num = (n as i64).into();
            }
        }
        _ => {}
    }
}

fn invocation(function: &str, data: &impl Serialize) -> Result<String> {
    let serialized =
        serde_json::to_string(data).map_err(|_| Error::Invalid("JavaScript argument"))?;
    let quoted =
        serde_json::to_string(&serialized).map_err(|_| Error::Invalid("JavaScript argument"))?;
    Ok(format!("({function})(JSON.parse({quoted}))"))
}

/// A reusable selector tied to a page, without cached node IDs.
#[derive(Clone)]
pub struct Locator {
    page: Page,
    selector: String,
}

impl Locator {
    /// Wait for at least one matching node.
    ///
    /// # Errors
    /// Returns evaluation errors on invalid CSS or a timeout if no node appears.
    pub async fn wait(&self) -> Result<()> {
        self.page
            .wait_expression(
                &invocation("s=>!!document.querySelector(s)", &self.selector)?,
                self.page.deadline()?,
            )
            .await
    }

    /// Count the currently matching nodes, including zero.
    ///
    /// # Errors
    /// Reports invalid selectors and evaluation errors.
    pub async fn count(&self) -> Result<usize> {
        self.page
            .evaluate_with("s=>document.querySelectorAll(s).length", &self.selector)
            .await
    }

    /// Text content for all matching nodes in document order.
    ///
    /// # Errors
    /// Reports invalid selectors and evaluation errors.
    pub async fn texts(&self) -> Result<Vec<String>> {
        self.page
            .evaluate_with(
                "s=>Array.from(document.querySelectorAll(s),n=>n.textContent)",
                &self.selector,
            )
            .await
    }

    async fn first<T: DeserializeOwned>(&self, op: &str, arg: &str) -> Result<T> {
        let deadline = self.page.deadline()?;
        // Re-resolve on each poll. Only an empty array proves the operation
        // never ran. A missing attribute or a completed action returns [null].
        let js = format!("a=>{{const e=document.querySelector(a[0]);if(!e)return [];{op}}}");
        let expression = invocation(&js, &[&self.selector, arg])?;
        loop {
            let mut values: Vec<T> = self.page.eval(&expression, deadline).await?;
            match values.len() {
                0 => self.page.poll_delay(deadline).await?,
                1 => return Ok(values.remove(0)),
                _ => return Err(Error::Evaluation),
            }
        }
    }

    /// Text content of the first matching element.
    ///
    /// # Errors
    /// Reports invalid, stale or missing elements and evaluation failures.
    pub async fn text(&self) -> Result<String> {
        self.first("return [e.textContent]", "").await
    }

    /// Outer HTML of the first matching element.
    ///
    /// # Errors
    /// Reports invalid, stale or missing elements and evaluation failures.
    pub async fn html(&self) -> Result<String> {
        self.first("return [e.outerHTML]", "").await
    }

    /// Attribute on the first match, or `None` if the attribute is absent.
    ///
    /// # Errors
    /// Reports invalid, stale or missing elements and evaluation failures.
    pub async fn attribute(&self, name: &str) -> Result<Option<String>> {
        self.first("return [e.getAttribute(a[1])]", name).await
    }

    /// Invoke the first enabled element's DOM click exactly once.
    ///
    /// # Errors
    /// Reports disabled or missing elements, evaluation failure and uncertain outcomes.
    pub async fn click(&self) -> Result<()> {
        self.first(
            "if(e.disabled||!e.click)throw new Error('disabled');e.click();return [null]",
            "",
        )
        .await
    }

    /// Set a form element's value and emit bubbling input and change events.
    ///
    /// # Errors
    /// Reports non-editable or missing elements and failed value verification.
    pub async fn fill(&self, value: &str) -> Result<()> {
        self.first("if(e.disabled||e.readOnly||!('value' in e))throw new Error('not editable');e.value=a[1];e.dispatchEvent(new Event('input',{bubbles:true}));e.dispatchEvent(new Event('change',{bubbles:true}));if(e.value!==a[1])throw new Error('value rejected');return [null]",value).await
    }
}
