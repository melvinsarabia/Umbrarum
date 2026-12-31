//! Explicit three-way reconciliation. No transfer navigates or submits a request.

use crate::{
    Browser, Client, Context, Engine, Error, HttpSession, Method, Page, Result, SiteContext, Url,
    client::destination,
    cookies::{Access, Attributes, Entries, Key, now},
    deadline::Deadline,
};
use cookie::SameSite;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tokio::sync::Mutex;

#[cfg(test)]
mod tests;

/// The source of a scoped cookie transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Direction {
    /// Copy HTTP changes to this session's browser context.
    ToBrowser,
    /// Import browser changes into this session's HTTP store.
    ToHttp,
}

/// Confirmed effects. The report contains no cookie names or values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use = "check transferred, deleted and preserved entries"]
#[non_exhaustive]
pub struct TransferReport {
    /// Inserted or updated cookies.
    pub copied: usize,
    /// Deletions propagated from the previously synchronized state.
    pub deleted: usize,
    /// Eligible entries already identical in both stores.
    pub unchanged: usize,
    /// Changes confined to the destination. A reverse sync can import them.
    pub preserved: usize,
    /// Matching identities excluded by transport security, time or site context.
    pub excluded: usize,
}

/// An independent HTTP session, browser context and default tab.
///
/// Handoffs are explicit. Pause application writes to these stores while
/// synchronizing. CDP has no atomic compare-and-swap operation.
pub struct HybridSession {
    http: HttpSession,
    context: Context,
    page: Page,
    baseline: Mutex<Entries>,
}

impl HybridSession {
    /// Create isolated HTTP and browser state on the supplied shared clients.
    ///
    /// # Errors
    /// Reports failures creating the context or blank tab.
    pub async fn new(client: &Client, browser: &Browser) -> Result<Self> {
        Self::from_http(client.session(), browser).await
    }

    /// Add a new browser context to an existing HTTP session without navigating.
    /// Clones of the input HTTP session still refer to the same jar.
    ///
    /// # Errors
    /// Reports a closed session, context creation or tab startup failure.
    pub async fn from_http(http: HttpSession, browser: &Browser) -> Result<Self> {
        if http.cancellation().is_cancelled() {
            return Err(Error::Closed("HTTP session"));
        }
        let context = browser.new_context().await?;
        let page = match context.new_page().await {
            Ok(page) => page,
            Err(e) => {
                context.close().await?;
                return Err(e);
            }
        };
        Ok(Self {
            http,
            context,
            page,
            baseline: Mutex::default(),
        })
    }

    /// The pooled HTTP side of this session.
    pub fn http(&self) -> &HttpSession {
        &self.http
    }
    /// The isolated browser context. Additional tabs share its browser cookies.
    pub fn context(&self) -> &Context {
        &self.context
    }
    /// Blank at creation. Cookie transfers do not change its location.
    pub fn page(&self) -> &Page {
        &self.page
    }

    /// Transfer cookies eligible for a direct navigation to this URL.
    ///
    /// # Errors
    /// Returns [`Error::CookieConflict`] for divergent writes, or a scope,
    /// protocol, cancellation or verification error.
    pub async fn to_browser(&self, url: impl AsRef<str>) -> Result<TransferReport> {
        self.transfer(Direction::ToBrowser, url, SiteContext::Direct, Method::GET)
            .await
    }

    /// Import browser changes eligible for a direct request to this URL.
    ///
    /// # Errors
    /// Reports conflicts, unsupported attributes, capacity or protocol failure.
    pub async fn to_http(&self, url: impl AsRef<str>) -> Result<TransferReport> {
        self.transfer(Direction::ToHttp, url, SiteContext::Direct, Method::GET)
            .await
    }

    fn snapshot(&self, url: &Url, engine: Engine) -> Result<Entries> {
        let mut jar = self.http.jar()?;
        jar.purge(now());
        let mut entries = jar.snapshot(url);
        drop(jar);
        normalize(&mut entries, engine);
        Ok(entries)
    }

    /// Synchronize one destination and context. Cookies unrelated to the URL,
    /// ineligible for the site context or changed only on the destination stay put.
    ///
    /// A deletion is propagated only for a previously synchronized key. Conflicts
    /// are rejected before writes. Browser writes are read back. A partial browser
    /// write can be uncertain and is never retried automatically.
    ///
    /// # Errors
    /// Reports invalid destinations, cancellation, scope or capacity violations,
    /// competing writes, timeouts, protocol and readback errors.
    ///
    /// # Examples
    /// ```no_run
    /// use umbrarum::{Direction, HybridSession, Method, Result, SiteContext, TransferReport, Url};
    ///
    /// async fn import_for_asset(
    ///     session: &HybridSession, page: Url, asset: Url,
    /// ) -> Result<TransferReport> {
    ///     session.transfer(Direction::ToHttp, asset,
    ///         SiteContext::Subresource(page), Method::GET).await
    /// }
    /// ```
    pub async fn transfer(
        &self,
        direction: Direction,
        target: impl AsRef<str>,
        context: SiteContext,
        method: Method,
    ) -> Result<TransferReport> {
        let url = destination(target.as_ref())?;
        let access = Access::new(&url, &context, &method);
        let deadline = self.page.deadline()?;
        let cancel = self.http.cancellation();
        // Serialize handoffs only. Ordinary requests never wait for this mutex.
        let mut baseline = deadline
            .run(&cancel, "cookie handoff", async {
                Ok(self.baseline.lock().await)
            })
            .await?;
        let time = now();
        baseline.retain(|_, attrs| attrs.expires.is_none_or(|t| t > time));
        let engine = self.page.engine();
        let local = self.snapshot(&url, engine)?;
        let remote = self.browser_entries(&url, deadline).await?;
        let (src, dst) = match direction {
            Direction::ToBrowser => (&local, &remote.entries),
            Direction::ToHttp => (&remote.entries, &local),
        };
        let plan = Plan::between(src, dst, &baseline, &url, &access)?;
        plan.check_history(&baseline, src, self.http.jar()?.capacity)?;
        if engine == Engine::Obscura && !self.page.selection().obscura_extension {
            plan.check_obscura(direction, src, &url)?;
        }
        if engine == Engine::Obscura && direction == Direction::ToBrowser {
            plan.check_browser_slots(src, &remote.keys)?;
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled("cookie handoff"));
        }
        match direction {
            Direction::ToHttp => {
                let mut jar = self.http.jar()?;
                let mut current = jar.snapshot(&url);
                normalize(&mut current, engine);
                plan.check(&local, &current)?;
                if jar.entries.len() + plan.inserts
                    > jar.capacity.saturating_add(plan.report.deleted)
                {
                    return Err(Error::Limit {
                        resource: "session cookies",
                        limit: jar.capacity,
                    });
                }
                for key in &plan.changed {
                    jar.put(key.clone(), src.get(key).cloned());
                }
            }
            Direction::ToBrowser => {
                plan.check(&local, &self.snapshot(&url, engine)?)?;
                if !plan.changed.is_empty() {
                    self.apply(&url, &plan, src, deadline)
                        .await
                        .map_err(|e| e.uncertain("browser cookie update"))?;
                    let actual = self
                        .browser_entries(&url, deadline)
                        .await
                        .map_err(|e| e.uncertain("browser cookie verification"))?;
                    if !plan.verified(&remote, &actual, src) {
                        return Err(Error::Unexpected("browser cookie verification")
                            .uncertain("browser cookie update"));
                    }
                    plan.check(&local, &self.snapshot(&url, engine)?)
                        .map_err(|e| e.uncertain("browser cookie update"))?;
                }
            }
        }
        for key in plan.shared.into_iter().chain(plan.changed) {
            if let Some(value) = src.get(&key) {
                baseline.insert(key, value.clone());
            } else {
                baseline.remove(&key);
            }
        }
        tracing::debug!(
            ?direction,
            copied = plan.report.copied,
            deleted = plan.report.deleted,
            preserved = plan.report.preserved,
            "cookie handoff verified"
        );
        Ok(plan.report)
    }

    async fn browser_entries(&self, url: &Url, deadline: Deadline) -> Result<BrowserSnapshot> {
        let result = self
            .page
            .call("Network.getAllCookies", json!({}), deadline)
            .await?;
        let extended = self.page.selection().obscura_extension;
        if extended && result["umbrarumRejectedPartition"] != false {
            return Err(Error::CookieScope(
                "partitioned or unverified Obscura cookies",
            ));
        }
        let list = result["cookies"]
            .as_array()
            .ok_or(Error::Unexpected("browser cookies"))?;
        let mut entries = Entries::new();
        let mut keys = BTreeSet::new();
        for value in list {
            let (key, attrs) = parse_browser(value, url)?;
            if extended
                && (value["hostOnly"].as_bool() != Some(key.host_only)
                    || value["partitioned"] != false)
            {
                return Err(Error::CookieScope("inconsistent Obscura scope metadata"));
            }
            if self.page.engine() == Engine::Obscura && !extended && key.possible_parent(url) {
                return Err(Error::CookieScope("Obscura omitted parent-domain scope"));
            }
            if let Some(attrs) = attrs
                && entries.insert(key.clone(), attrs).is_some()
            {
                return Err(Error::CookieScope("ambiguous cookie identities"));
            }
            keys.insert(key);
        }
        normalize(&mut entries, self.page.engine());
        Ok(BrowserSnapshot { entries, keys })
    }

    async fn apply(
        &self,
        url: &Url,
        plan: &Plan,
        source: &Entries,
        deadline: Deadline,
    ) -> Result<()> {
        let mut updates = Vec::with_capacity(plan.report.copied);
        for key in &plan.changed {
            let Some(attrs) = source.get(key) else {
                let domain = if key.host_only {
                    key.domain.to_string()
                } else {
                    format!(".{}", key.domain)
                };
                self.page
                    .call(
                        "Network.deleteCookies",
                        json!({"name":key.name,"domain":domain,"path":key.path}),
                        deadline,
                    )
                    .await?;
                continue;
            };
            let mut entry = json!({"name":key.name,"value":attrs.value,"path":key.path,
                "secure":attrs.secure,"httpOnly":attrs.http_only});
            if key.host_only {
                entry["url"] = url.origin().ascii_serialization().into();
            } else {
                entry["domain"] = format!(".{}", key.domain).into();
            }
            if let Some(site) = attrs.same_site {
                entry["sameSite"] = site.to_string().into();
            }
            if let Some(expiry) = attrs.expires {
                entry["expires"] = expiry.into();
            }
            updates.push(entry);
        }
        if !updates.is_empty() {
            let mut params = json!({});
            params["cookies"] = Value::Array(updates);
            self.page
                .call("Network.setCookies", params, deadline)
                .await?;
        }
        Ok(())
    }

    /// Cancel HTTP work and dispose this browser context. Other sessions remain active.
    ///
    /// # Errors
    /// Reports failure to confirm context disposal.
    pub async fn close(&self) -> Result<()> {
        self.http.close();
        self.context.close().await
    }
}

fn normalize(entries: &mut Entries, engine: Engine) {
    if engine == Engine::Obscura {
        // This endpoint returns Lax for an unspecified SameSite attribute.
        for attrs in entries.values_mut() {
            attrs.same_site.get_or_insert(SameSite::Lax);
        }
    }
}

struct Plan {
    changed: Vec<Key>,
    shared: Vec<Key>,
    inserts: usize,
    report: TransferReport,
}

struct BrowserSnapshot {
    entries: Entries,
    // Include out-of-scope identities to detect eviction or a colliding
    // storage slot, without importing unrelated cookie values.
    keys: BTreeSet<Key>,
}

impl Plan {
    fn between(
        src: &Entries,
        dst: &Entries,
        base: &Entries,
        url: &Url,
        access: &Access,
    ) -> Result<Self> {
        let mut plan = Self {
            changed: Vec::new(),
            shared: Vec::new(),
            inserts: 0,
            report: TransferReport::default(),
        };
        let mut conflicts = 0;
        let time = now();
        let keys = src
            .keys()
            .chain(dst.keys())
            .chain(base.keys())
            .filter(|key| key.matches(url))
            .collect::<BTreeSet<_>>();
        for key in keys {
            let (from, to, old) = (src.get(key), dst.get(key), base.get(key));
            if [from, to, old]
                .into_iter()
                .flatten()
                .any(|v| !v.eligible(url, access, time))
            {
                plan.report.excluded += 1;
                continue;
            }
            if from == to {
                if from.is_some() {
                    plan.report.unchanged += 1;
                }
                plan.shared.push(key.clone());
            } else if from == old {
                plan.report.preserved += 1;
            } else if to != old {
                conflicts += 1;
            } else {
                if from.is_some() {
                    plan.report.copied += 1;
                    plan.inserts += usize::from(to.is_none());
                } else {
                    plan.report.deleted += 1;
                }
                plan.changed.push(key.clone());
            }
        }
        if conflicts > 0 {
            return Err(Error::CookieConflict { count: conflicts });
        }
        Ok(plan)
    }

    fn check(&self, before: &Entries, after: &Entries) -> Result<()> {
        let count = self
            .changed
            .iter()
            .chain(&self.shared)
            .filter(|k| before.get(*k) != after.get(*k))
            .count();
        if count > 0 {
            return Err(Error::CookieConflict { count });
        }
        Ok(())
    }

    fn check_history(&self, base: &Entries, source: &Entries, limit: usize) -> Result<()> {
        // Never evict a tombstone just to make room. Eviction could turn a
        // later deletion into a new import from the other side.
        let mut size = base.len();
        for key in self.shared.iter().chain(&self.changed) {
            size -= usize::from(base.contains_key(key));
            size += usize::from(source.contains_key(key));
        }
        if size > limit {
            return Err(Error::Limit {
                resource: "synchronized cookie identities",
                limit,
            });
        }
        Ok(())
    }

    fn check_obscura(&self, direction: Direction, source: &Entries, url: &Url) -> Result<()> {
        for key in &self.changed {
            if !key.host_only {
                return Err(Error::CookieScope("Obscura cannot verify a domain cookie"));
            }
            if direction == Direction::ToHttp
                && let Some(attrs) = source.get(key)
            {
                if attrs.secure {
                    return Err(Error::CookieScope(
                        "Obscura cannot prove the partition scope",
                    ));
                }
                if url.domain().is_some() {
                    return Err(Error::CookieScope("Obscura cannot prove host-only scope"));
                }
            }
        }
        Ok(())
    }

    fn check_browser_slots(&self, source: &Entries, stored: &BTreeSet<Key>) -> Result<()> {
        // Obscura 0.3.0 keys its jar by (domain, name, path). The extension
        // exposes host_only but cannot make two colliding identities coexist.
        let changes: BTreeSet<_> = self.changed.iter().collect();
        for key in &self.changed {
            if !source.contains_key(key) {
                continue;
            }
            if key.path.len() > 1024 {
                return Err(Error::CookieScope("Obscura cookie path exceeds 1024 bytes"));
            }
            let alias = Key {
                host_only: !key.host_only,
                ..key.clone()
            };
            if stored.contains(&alias) || (changes.contains(&alias) && source.contains_key(&alias))
            {
                return Err(Error::CookieScope(
                    "Obscura cannot store both host and domain variants",
                ));
            }
        }
        Ok(())
    }

    fn verified(
        &self,
        before: &BrowserSnapshot,
        after: &BrowserSnapshot,
        source: &Entries,
    ) -> bool {
        for key in &self.changed {
            if after.entries.get(key) != source.get(key)
                || after.keys.contains(key) != source.contains_key(key)
            {
                return false;
            }
        }
        // Check additions and removals even for identities outside the target.
        // Comparing the sets directly avoids cloning the whole browser store.
        let changed: BTreeSet<_> = self.changed.iter().collect();
        before
            .keys
            .symmetric_difference(&after.keys)
            .all(|key| changed.contains(key))
            && before
                .entries
                .iter()
                .all(|(key, value)| changed.contains(key) || after.entries.get(key) == Some(value))
    }
}

fn parse_browser(value: &Value, url: &Url) -> Result<(Key, Option<Attributes>)> {
    let text = |name: &str| {
        value[name]
            .as_str()
            .ok_or(Error::CookieScope("missing string attribute"))
    };
    let boolean = |name: &str| {
        value[name]
            .as_bool()
            .ok_or(Error::CookieScope("missing flag"))
    };
    let domain = text("domain")?;
    let key = Key {
        name: text("name")?.into(),
        path: text("path")?.into(),
        domain: domain
            .strip_prefix('.')
            .unwrap_or(domain)
            .to_ascii_lowercase()
            .into_boxed_str(),
        host_only: !domain.starts_with('.'),
    };
    if !key.matches(url) {
        return Ok((key, None));
    }
    if !value["partitionKey"].is_null()
        || ["partitionKeyOpaque", "partitioned"]
            .iter()
            .any(|field| value.get(*field).is_some_and(|flag| flag != false))
    {
        return Err(Error::CookieScope("partitioned cookies"));
    }
    let same_site = match value.get("sameSite") {
        None => None,
        Some(v) if v == "Lax" => Some(SameSite::Lax),
        Some(v) if v == "Strict" => Some(SameSite::Strict),
        Some(v) if v == "None" => Some(SameSite::None),
        _ => return Err(Error::CookieScope("SameSite")),
    };
    let expires = if boolean("session")? {
        None
    } else {
        let expiry = value["expires"]
            .as_f64()
            .filter(|v| *v >= 0.0 && *v < 253_402_300_800.0)
            .ok_or(Error::CookieScope("expiry"))?;
        Some(expiry.floor() as i64)
    };
    if expires.is_some_and(|t| t <= now()) {
        return Ok((key, None));
    }
    let attrs = Attributes {
        value: text("value")?.into(),
        secure: boolean("secure")?,
        http_only: boolean("httpOnly")?,
        same_site,
        expires,
    };
    key.validate(&attrs)
        .map_err(|_| Error::CookieScope("browser cookie attributes"))?;
    Ok((key, Some(attrs)))
}
