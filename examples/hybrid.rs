//! Two independent HTTP → browser → HTTP handoffs share one pool and one engine.
mod common;
#[path = "../tests/support/mod.rs"]
mod support;

use std::sync::atomic::Ordering;
use umbrarum::{Browser, Capture, Client, HybridSession, Result};

async fn round_trip(
    client: &Client,
    browser: &Browser,
    site: &support::Site,
    id: &str,
) -> Result<()> {
    let session = HybridSession::new(client, browser).await?;
    let http = session.http();
    let page = session.page();
    let destination = site.url("/scoped/check");

    let initial = http.get(site.url(&format!("/seed/{id}"))).send().await?;
    assert_eq!(initial.history().len(), 1);
    assert!(initial.cookie_issues().is_empty());
    assert_eq!(initial.text().await?, format!("sid={id}; scope=root"));

    let sent = session.to_browser(&destination).await?;
    assert_eq!(sent.copied, 3);
    assert_eq!(
        page.evaluate::<String>("location.href").await?,
        "about:blank"
    );
    assert_eq!(page.navigate(site.url("/catalog")).await?.status, Some(200));
    let mut listener = page.subscribe(
        Capture::default()
            .url_contains("/set-view")
            .capacity(1)
            .body_limit(1024)
            .retained_bytes(32 * 1024)
            .expected(1),
    )?;
    let observed: String = page
        .evaluate("fetch('/set-view').then(r => r.text())")
        .await?;
    let record = listener.next().await?;
    let report = listener.stop().await?;
    assert!(report.is_complete(), "{report:?}");
    assert!(report.stats.peak_retained_bytes <= 32 * 1024);
    assert_eq!(record.response.as_ref().map(|r| r.status), Some(200));
    assert_eq!(
        record.body.value().map(|b| &b[..]),
        Some(observed.as_bytes())
    );
    let mut observed: Vec<_> = observed.split("; ").collect();
    observed.sort_unstable();
    assert_eq!(observed, ["scope=root", &format!("sid={id}")]);
    assert!(
        !page
            .evaluate::<String>("document.cookie")
            .await?
            .contains("sid=")
    );

    // The browser response set view=from-page with Path=/scoped. Only sid is HttpOnly.
    let received = session.to_http(&destination).await?;
    assert_eq!(received.copied, 1);
    let mut stream = http
        .get(site.url("/stream"))
        .byte_limit(4096)
        .send()
        .await?;
    assert_eq!(stream.chunk().await?.as_deref(), Some(&b"prefix"[..]));
    drop(stream);
    let final_line = http.get(&destination).send().await?.text().await?;
    let mut pairs: Vec<_> = final_line.split("; ").collect();
    pairs.sort_unstable();
    assert_eq!(
        pairs,
        [
            "scope=nested",
            "scope=root",
            &format!("sid={id}"),
            "view=from-page"
        ]
    );
    session.close().await
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let site = support::Site::start().await;
    let client = Client::new()?;
    let browser = common::launch().await?;
    let (left, right) = tokio::join!(
        round_trip(&client, &browser, &site, "a"),
        round_trip(&client, &browser, &site, "b"),
    );
    browser.close().await?;
    left?;
    right?;
    assert!(site.counts.visits.load(Ordering::SeqCst) >= 12);
    println!("Verified two isolated handoffs, captured responses and early stream exits");
    Ok(())
}
