//! Observe three actions from a fresh browser context, without an HTTP session.
mod common;
#[path = "../tests/support/mod.rs"]
mod support;

use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use umbrarum::{Browser, Capture, Error, Method, Result, Terminal};

async fn exercise(browser: &Browser, site: &support::Site) -> Result<()> {
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    let nav = page.navigate(site.url("/jump")).await?;
    assert_eq!(nav.status, Some(200));
    assert_eq!(nav.url.path(), "/catalog");
    page.locator("#term").fill("rust").await?;
    page.locator("#apply").click().await?;
    assert_eq!(page.locator("#result").text().await?, "rust");

    let config = Capture::default()
        .method(Method::POST)
        .url_contains("/batch?")
        .body_limit(4096)
        .retained_bytes(65536)
        .expected(3);
    let mut captured = page.subscribe(config)?;
    for n in 1..=3 {
        page.wheel(100, 100, 500).await?;
        let exchange = captured.next().await?;
        assert_eq!(exchange.terminal, Terminal::Finished);
        assert_eq!(exchange.response.as_ref().map(|r| r.status), Some(200));
        let bytes = exchange
            .body
            .value()
            .ok_or(Error::Unexpected("missing response body"))?;
        let body: Value =
            serde_json::from_slice(bytes).map_err(|_| Error::Decode("fixture JSON"))?;
        assert_eq!(body, json!({"n": n, "rows": [2*n+1, 2*n+2], "ok": true}));
        page.wait_for(&format!("window.completed === {n}")).await?;
    }
    let report = captured.stop().await?;
    assert!(report.is_complete(), "{report:?}");
    assert_eq!(site.counts.batches.load(Ordering::SeqCst), 3);
    let rows = page.locator("li").texts().await?;
    assert_eq!(rows, ["1", "2", "3", "4", "5", "6", "7", "8"]);
    println!(
        "Verified {} rows and {} captured responses",
        rows.len(),
        report.stats.recorded
    );
    context.close().await
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let site = support::Site::start().await;
    let browser = common::launch().await?;
    let result = exercise(&browser, &site).await;
    browser.close().await?;
    result
}
