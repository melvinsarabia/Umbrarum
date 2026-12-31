//! Independent HTTP → browser → HTTP flows. Assertions use receiving-server data.
#![cfg(all(feature = "http", feature = "browser"))]

mod support;
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Duration};
use support::Site;
use umbrarum::{
    Browser, Capture, Client, Direction, Engine, Error, HybridSession, Method, Result, SiteContext,
    Url,
};

fn pairs(line: &str) -> Vec<&str> {
    let mut result = line
        .split("; ")
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    result.sort_unstable();
    result
}

async fn check_browser(session: &HybridSession, path: &str) -> Result<String> {
    session
        .page()
        .evaluate_with("p=>fetch(p).then(r=>r.text())", &path)
        .await
}

async fn roundtrip(session: &HybridSession, site: &Site, id: &str) -> Result<()> {
    let page = session.page();
    let http = session.http();
    let nested = site.url("/scoped/check");
    let root = site.url("/check");
    let response = http.get(site.url(&format!("/seed/{id}"))).send().await?;
    assert_eq!(response.history().len(), 1);
    assert_eq!(response.text().await?, format!("sid={id}; scope=root"));
    let report = session.to_browser(&nested).await?;
    assert_eq!(report.copied, 3);
    assert_eq!(
        page.evaluate::<String>("location.href").await?,
        "about:blank"
    );
    let mut network = page.subscribe(
        Capture::default()
            .url_contains("/batch?")
            .expected(1)
            .retained_bytes(32768)
            .body_limit(2048),
    )?;
    page.navigate(site.url("/catalog")).await?;
    assert_eq!(
        pairs(&check_browser(session, "/check").await?),
        pairs(&format!("sid={id}; scope=root"))
    );
    assert_eq!(
        pairs(&check_browser(session, "/scoped/check").await?),
        pairs(&format!("sid={id}; scope=root; scope=nested"))
    );
    assert_eq!(
        page.evaluate::<String>("document.cookie").await?,
        "scope=root"
    );
    page.evaluate::<Value>("window.appendBatch()").await?;
    let post = network.next().await?;
    assert_eq!(
        serde_json::from_slice::<Value>(post.body.value().unwrap()).unwrap(),
        json!({"n":1,"rows":[3,4],"ok":true})
    );
    let report = network.stop().await?;
    assert!(report.is_complete());
    assert!(report.stats.peak_retained_bytes <= 32768);
    assert!(
        check_browser(session, "/set-view")
            .await?
            .contains(&format!("sid={id}"))
    );
    page.evaluate_with::<Value>(
        "id=>{document.cookie='local='+id+'; Path=/; SameSite=Lax';return null}",
        &id,
    )
    .await?;
    let first = session.to_http(&root).await?;
    assert_eq!(first.copied, 1);
    let data = http.get(&nested).send().await?.text().await?;
    assert!(
        !data.contains("view="),
        "path-restricted cookie copied outside target"
    );
    let next = session.to_http(&nested).await?;
    assert_eq!(next.copied, 1);
    let data = http.get(&nested).send().await?.text().await?;
    assert_eq!(
        pairs(&data),
        pairs(&format!(
            "sid={id}; local={id}; view=from-page; scope=root; scope=nested"
        ))
    );
    let unchanged = session.to_http(&nested).await?;
    assert_eq!((unchanged.copied, unchanged.deleted), (0, 0));
    let mut stream = http.get(site.url("/stream")).send().await?;
    assert_eq!(stream.chunk().await?.unwrap(), "prefix");
    drop(stream);
    check_browser(session, "/reset-view").await?;
    let changes = session.to_http(&nested).await?;
    assert_eq!(changes.deleted, 1);
    assert!(
        !http
            .get(&nested)
            .send()
            .await?
            .text()
            .await?
            .contains("view=")
    );
    drop(http.get(site.url("/delete")).send().await?);
    assert_eq!(session.to_browser(&root).await?.deleted, 1);
    assert!(!check_browser(session, "/check").await?.contains("sid="));
    assert_eq!(session.to_http(&root).await?.copied, 0);
    assert!(!http.get(&root).send().await?.text().await?.contains("sid="));
    Ok(())
}

async fn exercise(engine: Engine, extended: bool) -> Result<()> {
    let key = if extended {
        "OBSCURA_PATCHED"
    } else if engine == Engine::Chrome {
        "CHROME"
    } else {
        "OBSCURA"
    };
    let mut builder = Browser::builder()
        .executable(engine, std::env::var_os(key).unwrap())
        .allow_private_network(true)
        .timeout(Duration::from_secs(10));
    if extended {
        builder = builder.obscura_extension();
    }
    let browser = builder.connect().await?;
    let client = Client::new()?;
    let site = Site::start().await;
    let (a, b) = tokio::try_join!(
        HybridSession::new(&client, &browser),
        HybridSession::new(&client, &browser)
    )?;
    assert_eq!(site.counts.visits.load(Ordering::SeqCst), 0);
    tokio::try_join!(roundtrip(&a, &site, "a"), roundtrip(&b, &site, "b"))?;
    assert_eq!(site.counts.batches.load(Ordering::SeqCst), 2);
    a.close().await?;
    let root = site.url("/check");
    assert!(
        b.http()
            .get(&root)
            .send()
            .await?
            .text()
            .await?
            .contains("local=b")
    );
    assert!(check_browser(&b, "/check").await?.contains("local=b"));
    let before = site.counts.visits.load(Ordering::SeqCst);
    let report = b
        .transfer(
            Direction::ToBrowser,
            &root,
            SiteContext::Subresource(Url::parse("https://other.invalid").unwrap()),
            Method::POST,
        )
        .await?;
    assert_eq!(report.unchanged + report.copied + report.deleted, 0);
    assert_eq!(site.counts.visits.load(Ordering::SeqCst), before);
    drop(b.http().get(site.url("/seed/a")).send().await?);
    assert_eq!(b.to_browser(&root).await?.copied, 1);
    drop(b.http().get(site.url("/seed/b")).send().await?);
    check_browser(&b, "/seed/c").await?;
    assert!(matches!(
        b.to_http(&root).await,
        Err(Error::CookieConflict { count: 1 })
    ));
    assert!(matches!(
        b.to_browser(&root).await,
        Err(Error::CookieConflict { count: 1 })
    ));
    assert!(
        b.http()
            .get(&root)
            .send()
            .await?
            .text()
            .await?
            .contains("sid=b")
    );
    assert!(check_browser(&b, "/check").await?.contains("sid=c"));
    b.close().await?;
    browser.close().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CHROME"]
async fn chrome_hybrid() -> Result<()> {
    exercise(Engine::Chrome, false).await
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires OBSCURA"]
async fn obscura_hybrid() -> Result<()> {
    exercise(Engine::Obscura, false).await
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_hybrid() -> Result<()> {
    exercise(Engine::Obscura, true).await
}

#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn stock_obscura_excludes_secure_partition_candidates_and_rejects_https_import() -> Result<()>
{
    let site = Site::start().await;
    let browser = Browser::builder()
        .executable(Engine::Obscura, std::env::var_os("OBSCURA").unwrap())
        .allow_private_network(true)
        .connect()
        .await?;
    let client = Client::new()?;
    let url = site.url("/check");
    // No TLS traffic is needed to compare the two transfer scopes.
    let secure = url.replacen("http://", "https://", 1);
    for path in ["/partition", "/catalog"] {
        let s = HybridSession::new(&client, &browser).await?;
        s.page().navigate(site.url(path)).await?;
        if path == "/catalog" {
            s.page().evaluate::<Value>("document.cookie='safe=yes; Path=/';document.cookie='part=js; Path=/; Secure; Partitioned';null").await?;
        }
        let line = check_browser(&s, "/check").await?;
        assert!(line.contains("safe=yes") && line.contains("part="));
        assert!(matches!(
            s.to_http(&secure).await,
            Err(Error::CookieScope(_))
        ));
        assert_eq!(s.http().get(&url).send().await?.text().await?, "");
        let report = s.to_http(&url).await?;
        assert_eq!((report.copied, report.excluded), (1, 1));
        assert_eq!(s.http().get(&url).send().await?.text().await?, "safe=yes");
        s.close().await?;
    }
    browser.close().await
}

#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_partition_inputs_block_import_but_leave_siblings_clean() -> Result<()> {
    let site = Site::start().await;
    let browser = Browser::builder()
        .executable(
            Engine::Obscura,
            std::env::var_os("OBSCURA_PATCHED").unwrap(),
        )
        .allow_private_network(true)
        .obscura_extension()
        .connect()
        .await?;
    let client = Client::new()?;
    let url = site.url("/check");
    let clean = HybridSession::new(&client, &browser).await?;
    for path in ["/partition", "/catalog"] {
        let s = HybridSession::new(&client, &browser).await?;
        s.page().navigate(site.url(path)).await?;
        if path == "/catalog" {
            s.page().evaluate::<Value>("document.cookie='safe=yes; Path=/';document.cookie='part=js; Path=/; Secure; Partitioned';null").await?;
        }
        let line = check_browser(&s, "/check").await?;
        assert!(line.contains("safe=yes") && !line.contains("part="));
        assert!(matches!(s.to_http(&url).await, Err(Error::CookieScope(_))));
        assert_eq!(s.http().get(&url).send().await?.text().await?, "");
        s.close().await?;
        assert_eq!(clean.to_http(&url).await?.copied, 0);
    }
    assert!(site.counts.visits.load(Ordering::SeqCst) >= 6);
    clean.close().await?;
    browser.close().await
}
