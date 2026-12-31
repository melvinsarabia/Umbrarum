//! Optional, scoped resource interception. Passive observation never enables Fetch.

use super::{
    Page,
    cdp::{Events, Tap},
};
use crate::{CancellationToken, Error, Result, deadline::Deadline};
use serde_json::json;
use std::{sync::atomic::Ordering, time::Duration};
use tokio::task::JoinHandle;

#[cfg(test)]
mod tests;

/// Resource categories recognized by the browser's interception domain.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[non_exhaustive]
pub enum Resource {
    /// An image request.
    Image,
    /// Audio or video.
    Media,
    /// A font.
    Font,
    /// A CSS style sheet.
    Stylesheet,
    /// A JavaScript file.
    Script,
    /// An XMLHttpRequest.
    Xhr,
    /// A Fetch API request.
    Fetch,
}

impl Resource {
    fn name(self) -> &'static str {
        match self {
            Self::Image => "Image",
            Self::Media => "Media",
            Self::Font => "Font",
            Self::Stylesheet => "Stylesheet",
            Self::Script => "Script",
            Self::Xhr => "XHR",
            Self::Fetch => "Fetch",
        }
    }
}

/// Confirmed decisions from one active filter.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FilterReport {
    /// Number of acknowledged block commands.
    pub blocked: u64,
    /// Number of acknowledged continue commands.
    pub continued: u64,
}

/// An active interception guard. Dropping it signals asynchronous removal.
/// Use [`Self::stop`] to wait for acknowledgement and inspect errors.
#[must_use]
pub struct ResourceFilter {
    stop: CancellationToken,
    task: Option<JoinHandle<Result<FilterReport>>>,
}

impl Page {
    /// Block selected resource categories and explicitly continue other paused requests.
    /// Only one filter may control a page at a time.
    ///
    /// # Errors
    /// Reports unsupported or invalid configuration, an existing filter, or setup failure.
    pub async fn filter_resources(&self, resources: &[Resource]) -> Result<ResourceFilter> {
        if resources.is_empty() {
            return Err(Error::Invalid("empty resource filter"));
        }
        let permit = self
            .filtering()
            .try_lock_owned()
            .map_err(|_| Error::Invalid("filter already active"))?;
        let page = self.clone();
        let rules = resources.to_vec();
        tokio::spawn(async move {
            let tap = page
                .conn()
                .listen(page.session(), Events::Fetch, 128, 8 << 20)?;
            let params = json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}]});
            if let Err(e) = page.call("Fetch.enable", params, page.deadline()?).await {
                disable(&page).await?;
                return Err(e);
            }
            let stop = CancellationToken::new();
            let signal = stop.clone();
            let task = tokio::spawn(async move {
                let _ownership = permit;
                let result = filter(&page, tap, &rules, signal).await;
                disable(&page).await?;
                result
            });
            Ok(ResourceFilter {
                stop,
                task: Some(task),
            })
        })
        .await
        .map_err(|_| Error::Unexpected("filter startup"))?
    }
}

async fn disable(page: &Page) -> Result<()> {
    // Cleanup has its own deadline. A cancelled session must not strand Fetch pauses.
    let result = page
        .conn()
        .call(
            Some(page.session()),
            "Fetch.disable",
            json!({}),
            Deadline::after(Duration::from_secs(3))?,
            &CancellationToken::new(),
        )
        .await;
    if let Err(e) = result {
        // A failed disable leaves future requests at risk of remaining paused.
        // This target belongs exclusively to this session.
        page.close().await?;
        return Err(e);
    }
    Ok(())
}

async fn filter(
    page: &Page,
    mut tap: Tap,
    rules: &[Resource],
    stop: CancellationToken,
) -> Result<FilterReport> {
    let mut stats = FilterReport::default();
    let cancel = page.cancellation();
    // Cancelling the page must not interrupt an already claimed pause.
    let decision = CancellationToken::new();
    loop {
        let lost = tap.lost.load(Ordering::Relaxed);
        if lost > 0 {
            return Err(Error::Lagged { lost });
        }
        let event = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Err(Error::Cancelled("resource filter")),
            _=tap.loss.notified()=>continue,
            _=stop.cancelled()=>return Ok(stats),
            packet=tap.rx.recv()=>packet.ok_or(Error::Closed("filter events"))?,
        };
        let p = &event.message["params"];
        let id = p["requestId"]
            .as_str()
            .ok_or(Error::Unexpected("paused request ID"))?;
        let kind = p["resourceType"].as_str().unwrap_or("Other");
        let block = rules
            .iter()
            .any(|rule| rule.name().eq_ignore_ascii_case(kind));
        let (method, params) = if block {
            (
                "Fetch.failRequest",
                json!({"requestId":id,"errorReason":"BlockedByClient"}),
            )
        } else {
            ("Fetch.continueRequest", json!({"requestId":id}))
        };
        let deadline = Deadline::after(page.timeout().min(Duration::from_secs(3)))?;
        page.conn()
            .call(Some(page.session()), method, params, deadline, &decision)
            .await?;
        if block {
            stats.blocked += 1;
        } else {
            stats.continued += 1;
        }
    }
}

impl ResourceFilter {
    /// Stop interception and await Fetch domain cleanup.
    ///
    /// # Errors
    /// Reports event loss, cancellation, unconfirmed decisions and cleanup failure.
    pub async fn stop(mut self) -> Result<FilterReport> {
        self.stop.cancel();
        self.task
            .take()
            .ok_or(Error::Closed("resource filter"))?
            .await
            .map_err(|_| Error::Unexpected("filter task"))?
    }
}

impl Drop for ResourceFilter {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
