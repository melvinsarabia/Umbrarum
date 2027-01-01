//! Regression tests for public traits and diagnostic privacy.
#![cfg(any(feature = "http", feature = "browser"))]

mod support;

use std::{
    io,
    sync::{Arc, Mutex, atomic::Ordering},
};
use tracing_subscriber::{filter::Targets, prelude::*};
use umbrarum::{Error, Result};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn record(&self) -> tracing::subscriber::DefaultGuard {
        let writer = self.clone();
        let sink = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer.clone())
            .with_filter(Targets::new().with_target("umbrarum", tracing::Level::TRACE));
        tracing::subscriber::set_default(tracing_subscriber::registry().with(sink))
    }

    fn verify(&self, required: &[&str]) {
        let output = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        for field in required {
            assert!(output.contains(field), "missing {field}");
        }
        assert_private(&output);
    }
}

fn assert_private(s: &str) {
    for sentinel in [
        "PRIVATE_MARKER",
        "127.0.0.1",
        "/echo",
        "/seed",
        "/catalog",
        "secret-header",
        "input-selector",
        "sid=a",
    ] {
        assert!(!s.contains(sentinel), "unexpected user data in diagnostics");
    }
}

#[test]
fn shareable_handles_are_send_sync_and_debuggable() {
    fn shared<T: Send + Sync + std::fmt::Debug>() {}
    shared::<Error>();
    #[cfg(feature = "http")]
    {
        shared::<umbrarum::Client>();
        shared::<umbrarum::HttpSession>();
        shared::<umbrarum::Request>();
    }
    #[cfg(feature = "browser")]
    {
        shared::<umbrarum::Browser>();
        shared::<umbrarum::Context>();
        shared::<umbrarum::Page>();
        shared::<umbrarum::WindowSize>();
        shared::<umbrarum::Locator>();
        shared::<umbrarum::Capture>();
        shared::<umbrarum::Exchange>();
    }
    #[cfg(all(feature = "browser", feature = "http"))]
    shared::<umbrarum::HybridSession>();
}

#[cfg(feature = "browser")]
#[tokio::test]
async fn rejected_chrome_launch_keeps_switch_values_private() {
    let log = Log::default();
    let _guard = log.record();
    let builder = umbrarum::Browser::builder()
        .executable(umbrarum::Engine::Chrome, "unused.exe")
        .chrome_arg("--lang=PRIVATE_MARKER_locale")
        .chrome_arg("--user-data-dir=PRIVATE_MARKER_profile");
    assert_private(&format!("{builder:?}"));
    let error = builder.connect().await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    assert_private(&format!("{error} {error:?}"));
    log.verify(&["reserved Chrome switch"]);
}

#[cfg(feature = "http")]
#[tokio::test]
async fn http_events_and_debug_do_not_expose_inputs() -> Result<()> {
    let log = Log::default();
    let _guard = log.record();
    let site = support::Site::start().await;
    let client = umbrarum::Client::new()?;
    let session = client.session();
    let seed = session
        .get(site.url("/seed/a"))
        .redirect_limit(0)
        .send()
        .await?;
    assert!(
        seed.headers()
            .get_all("set-cookie")
            .iter()
            .all(|v| v.is_sensitive())
    );
    assert_private(&format!(
        "{client:?} {session:?} {seed:?} {:?}",
        seed.headers()
            .get_all("set-cookie")
            .iter()
            .collect::<Vec<_>>()
    ));
    let request = session
        .post(site.url("/echo?PRIVATE_MARKER_query"))
        .header("secret-header", "PRIVATE_MARKER_header")
        .header("Authorization", "Bearer PRIVATE_MARKER_bearer")
        .body("PRIVATE_MARKER_payload");
    assert_private(&format!("{request:?}"));
    let response = request.send().await?;
    assert_private(&format!("{response:?}"));
    assert!(response.text().await?.contains("PRIVATE_MARKER_payload"));
    let bad = session
        .get(site.url("/echo?PRIVATE_MARKER_token"))
        .byte_limit(1)
        .send()
        .await?
        .bytes()
        .await
        .unwrap_err();
    assert!(matches!(bad, Error::Limit { .. }));
    assert_private(&format!("{bad:?} {bad}"));
    assert_eq!(site.counts.visits.load(Ordering::SeqCst), 3);
    log.verify(&[
        "status=200",
        "redirects=0",
        "elapsed_ms=",
        "bytes=",
        "complete=true",
        "complete=false",
        "decoded body bytes",
    ]);
    Ok(())
}

#[cfg(feature = "browser")]
#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn connection_page_and_capture_log_only_operational_fields() -> Result<()> {
    use umbrarum::{Browser, Capture, Engine};
    let log = Log::default();
    let _guard = log.record();
    let site = support::Site::start().await;
    let builder = Browser::builder()
        .executable(Engine::Obscura, std::env::var_os("OBSCURA").unwrap())
        .allow_private_network(true)
        .bearer("PRIVATE_MARKER_ephemeral_01234567890");
    assert_private(&format!("{builder:?}"));
    let browser = builder.connect().await?;
    let ctx = browser.new_context().await?;
    let page = ctx.new_page().await?;
    let nav = page
        .navigate(site.url("/catalog?PRIVATE_MARKER_user"))
        .await?;
    let node = page.locator("#input-selector");
    let config = Capture::default()
        .url_contains("/echo?PRIVATE_MARKER")
        .expected(1);
    assert_private(&format!(
        "{browser:?} {ctx:?} {page:?} {nav:?} {node:?} {config:?}"
    ));
    let mut capture = page.subscribe(config)?;
    let body=page.evaluate::<String>("fetch('/echo?PRIVATE_MARKER_query',{method:'POST',body:'PRIVATE_MARKER_payload'}).then(r=>r.text())").await?;
    assert!(body.contains("PRIVATE_MARKER_payload"));
    let record = capture.next().await?;
    assert_private(&format!("{capture:?} {record:?}"));
    let report = capture.stop().await?;
    assert!(report.is_complete());
    assert_private(&format!("{report:?}"));
    let error = page
        .evaluate::<String>("throw new Error('PRIVATE_MARKER_script')")
        .await
        .unwrap_err();
    assert_private(&format!("{error:?} {error}"));
    ctx.close().await?;
    browser.close().await?;
    assert!(site.counts.visits.load(Ordering::SeqCst) >= 2);
    log.verify(&[
        "browser connected",
        "engine=Obscura",
        "qualified=",
        "reason=",
        "document ready",
        "recorded=1",
        "peak_retained_bytes=",
        "lost_records=0",
        "pending_reads=0",
        "browser closed",
    ]);
    Ok(())
}
