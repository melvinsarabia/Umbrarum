//! Verify page delivery and observer retention independently at native limits.
#![cfg(feature = "browser")]

mod support;
use serde_json::Value;
use std::time::Duration;
use support::Site;
use umbrarum::{Browser, Capability, Capture, Engine, Missing, Result};

async fn boundaries(engine: Engine, extended: bool) -> Result<()> {
    let site = Site::start().await;
    let key = if engine == Engine::Obscura {
        "OBSCURA"
    } else {
        "CHROME"
    };
    let mut builder = Browser::builder()
        .executable(engine, std::env::var_os(key).expect("set browser path"))
        .allow_private_network(true)
        .timeout(Duration::from_secs(30));
    if extended {
        builder = builder
            .obscura_body_limit(10 << 20)
            .require(Capability::ResponseBytes(10 << 20));
    }
    let browser = builder.connect().await?;
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    page.navigate(site.url("/catalog")).await?;
    let mib = 1024 * 1024;
    let mut records = page.subscribe(
        Capture::default()
            .url_contains("/blob?")
            .body_limit(10 * mib + 1)
            .expected(7)
            .retained_bytes(12 * mib),
    )?;
    for size in [
        65536,
        2 * mib,
        2 * mib + 1,
        3 * mib,
        8 * mib,
        10 * mib,
        10 * mib + 1,
    ] {
        let data=page.evaluate_with::<Value>(
            "async n=>{const r=await fetch('/blob?'+n);const b=await r.text();return [r.status,b.length,b==='a'.repeat(n-1)+'z']}",&size).await?;
        assert_eq!(data, serde_json::json!([200, size, true]));
        let event = records.next().await?;
        assert_eq!(event.request.url.query(), Some(size.to_string().as_str()));
        assert_eq!(event.response.as_ref().unwrap().status, 200);
        eprintln!(
            "{engine:?} {size} observed {:?} missing {:?}",
            event.body.value().map(|b| b.len()),
            event.body.missing()
        );
        if size <= page.selection().response_limit {
            let bytes = event.body.value().expect("qualified body missing");
            assert_eq!(bytes.len(), size);
            assert!(bytes[..size - 1].iter().all(|&b| b == b'a'));
            assert_eq!(bytes[size - 1], b'z');
        } else {
            assert!(matches!(event.body.missing(), Some(Missing::Protocol(_))));
        }
    }
    let report = records.stop().await?;
    assert!(!report.is_complete());
    assert_eq!(
        report.stats.incomplete,
        if engine == Engine::Obscura && !extended {
            5
        } else {
            1
        }
    );
    assert_eq!(report.stats.recorded, 7);
    assert_eq!(report.stats.lost_events + report.stats.lost_records, 0);
    assert!(report.stats.peak_retained_bytes <= 12 * mib);
    assert!(site.counts.visits.load(std::sync::atomic::Ordering::SeqCst) >= 8);
    context.close().await?;
    browser.close().await
}

#[tokio::test]
#[ignore = "requires OBSCURA, up to 10 MiB + 1 per body"]
async fn obscura_boundaries() -> Result<()> {
    boundaries(Engine::Obscura, false).await
}
#[tokio::test]
#[ignore = "requires OBSCURA, enlarged 10 MiB response cache"]
async fn obscura_configured_boundaries() -> Result<()> {
    boundaries(Engine::Obscura, true).await
}
#[tokio::test]
#[ignore = "requires CHROME, up to 10 MiB + 1 per body"]
async fn chrome_boundaries() -> Result<()> {
    boundaries(Engine::Chrome, false).await
}
