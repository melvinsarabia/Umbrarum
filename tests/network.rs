//! Browser capture and queue-pressure checks over the public API.
#![cfg(feature = "browser")]

mod support;

use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Duration};
use support::Site;
use umbrarum::{Browser, Capture, Engine, Error, Method, Missing, NetworkEvent, Result, Terminal};

async fn capture(engine: Engine, extended: bool) -> Result<()> {
    let site = Site::start().await;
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
        .timeout(Duration::from_secs(6));
    if extended {
        builder = builder
            .obscura_extension()
            .require(umbrarum::Capability::RequestHeaders)
            .require(umbrarum::Capability::PostData);
    }
    let browser = builder.connect().await?;
    let ctx = browser.new_context().await?;
    let page = ctx.new_page().await?;
    let mut config = Capture::default()
        .method(Method::POST)
        .url_contains("/batch?")
        .resource_type("fetch")
        .expected(3);
    if engine == Engine::Chrome || extended {
        config = config.require_post_data().require_request_headers();
    } else {
        assert!(matches!(
            page.subscribe(config.clone().require_post_data()),
            Err(Error::Unsupported(_))
        ));
    }
    let mut posts = page.subscribe(config)?;
    page.navigate(site.url("/catalog")).await?;
    let mut events = page.network_events(128, 1 << 20)?;
    for i in 1..=3 {
        page.wheel(90, 90, 500).await?;
        if let Err(e) = page.wait_for(&format!("window.completed==={i}")).await {
            eprintln!(
                "wheel {i}, observed {:?}",
                page.evaluate::<Value>(
                    "[window.completed,scrollY,document.visibilityState,document.body.scrollHeight]"
                )
                .await?
            );
            return Err(e);
        }
        let record = posts.next().await?;
        assert_eq!(record.terminal, Terminal::Finished);
        let mut order = Vec::new();
        loop {
            match events.next().await? {
                NetworkEvent::Request { request, .. } if request.id == record.request.id => {
                    order.push("request")
                }
                NetworkEvent::Response { id, .. } if id == record.request.id => {
                    order.push("response")
                }
                NetworkEvent::Finished { id } if id == record.request.id => {
                    order.push("finished");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(order, ["request", "response", "finished"]);
        assert_eq!(record.request.url.query(), Some(i.to_string().as_str()));
        assert_eq!(record.response.as_ref().unwrap().status, 200);
        let body = record
            .body
            .value()
            .unwrap_or_else(|| panic!("post body missing {:?}", record.body.missing()));
        assert_eq!(
            serde_json::from_slice::<Value>(body).unwrap(),
            json!({"n":i,"rows":[2*i+1,2*i+2],"ok":true})
        );
        if engine == Engine::Chrome || extended {
            assert_eq!(record.request.headers.value().unwrap()["x-fixture"], "list");
            assert_eq!(
                record.request.post_data.value().unwrap().as_ref(),
                format!("{{\"n\":{i}}}").as_bytes()
            );
            assert_eq!(
                page.request_post_data(&record.request).await?,
                format!("{{\"n\":{i}}}")
            );
        } else {
            assert!(matches!(
                page.request_post_data(&record.request).await,
                Err(Error::Unsupported(_))
            ));
            assert_eq!(record.request.headers.missing(), Some(Missing::Unsupported));
            assert_eq!(
                record.request.post_data.missing(),
                Some(Missing::Unsupported)
            );
        }
    }
    assert_eq!(site.counts.batches.load(Ordering::SeqCst), 3);
    assert_eq!(events.lost(), 0);
    drop(events);
    let report = posts.stop().await?;
    assert!(report.is_complete(), "{:?}", report.stats);
    assert_eq!(report.stats.recorded, 3);
    eprintln!("POST correlation passed");
    let mut xhr = page.subscribe(Capture::default().url_contains("/xhr").expected(1))?;
    page.evaluate::<Value>("new Promise(ok=>{const x=new XMLHttpRequest();x.open('GET','/xhr');x.onload=()=>ok(x.responseText);x.send()})").await?;
    let xhr_record = xhr.next().await?;
    assert_eq!(xhr_record.request.resource_type, "XHR");
    assert_eq!(
        serde_json::from_slice::<Value>(xhr_record.body.value().unwrap()).unwrap()["value"],
        "café 日本"
    );
    assert!(xhr.stop().await?.is_complete());
    let mut late = page.subscribe(Capture::default().url_contains("/late?").expected(4))?;
    let batch = page
        .evaluate::<Vec<Value>>(
            "Promise.all([180,20,85].map(ms=>fetch('/late?'+ms).then(r=>r.json())))",
        )
        .await?;
    assert_eq!(batch.len(), 3);
    for _ in 0..3 {
        let rec = late.next().await?;
        let data = serde_json::from_slice::<Value>(rec.body.value().unwrap()).unwrap();
        assert_eq!(data["text"], "café 日本");
        assert_eq!(data["ms"].to_string(), rec.request.url.query().unwrap());
    }
    let aborted=page.evaluate::<String>("(async()=>{const c=new AbortController();const p=fetch('/late?800',{signal:c.signal});setTimeout(()=>c.abort(),30);try{await p;return 'loaded'}catch(e){return e.name}})()").await?;
    assert_eq!(aborted, "AbortError");
    assert_eq!(late.next().await?.terminal, Terminal::Failed);
    let r = late.stop().await?;
    assert!(!r.is_complete());
    assert_eq!(r.stats.failed, 1);
    eprintln!("XHR and abort passed");
    for (path, code) in [
        ("/rate", 429),
        ("/blank", 200),
        ("/gzip", 200),
        ("/binary", 200),
    ] {
        let mut sub = page.subscribe(Capture::default().url_contains(path).expected(1))?;
        let status = page
            .evaluate_with::<u16>(
                "async p=>{const r=await fetch(p);await r.arrayBuffer();return r.status}",
                &path,
            )
            .await?;
        assert_eq!(status, code);
        let item = sub.next().await?;
        let response = item.response.unwrap();
        assert_eq!(response.status, code);
        eprintln!(
            "{path} {:?} {:?}",
            item.body.missing(),
            item.body.value().map(|b| b.len())
        );
        match path {
            "/rate" => assert_eq!(response.headers.value().unwrap()["retry-after"], "7"),
            "/blank" => assert_eq!(item.body.value().unwrap().len(), 0),
            "/gzip" => assert_eq!(item.body.value().unwrap().as_ref(), vec![b'p'; 32768]),
            "/binary" => assert_eq!(
                item.body.value().unwrap().as_ref(),
                &[0, 255, 128, 32, 1, 2]
            ),
            _ => unreachable!(),
        }
        assert!(sub.stop().await?.is_complete());
    }
    let mut sizes = page.subscribe(
        Capture::default()
            .url_contains("/blob?")
            .body_limit(65536)
            .expected(2),
    )?;
    for n in [65536, 65537] {
        let delivered = page
            .evaluate_with::<usize>(
                "n=>fetch('/blob?'+n).then(r=>r.text()).then(b=>b.length)",
                &n,
            )
            .await?;
        assert_eq!(delivered, n);
        let e = sizes.next().await?;
        if n == 65536 {
            assert_eq!(e.body.value().unwrap().len(), n);
        } else {
            assert_eq!(e.body.missing(), Some(Missing::TooLarge));
        }
    }
    let sizes = sizes.stop().await?;
    assert!(!sizes.is_complete());
    assert_eq!(sizes.stats.incomplete, 1);
    let mut no_body = page.subscribe(
        Capture::default()
            .url_contains("/xhr")
            .metadata_only()
            .expected(2),
    )?;
    page.evaluate::<Value>("fetch('/xhr').then(r=>r.json())")
        .await?;
    assert!(matches!(
        no_body.next().await?.body,
        umbrarum::Captured::Skipped
    ));
    assert!(
        !no_body.stop().await?.is_complete(),
        "missing required request must be visible"
    );
    let slow = page.subscribe(
        Capture::default()
            .capacity(1)
            .retained_bytes(65536)
            .body_limit(4096)
            .url_contains("/xhr?"),
    )?;
    let loaded=page.evaluate::<usize>("(async()=>{let n=0;for(let i=0;i<12;i++){const r=await fetch('/xhr?'+i);if(r.ok)n++;await r.text()}return n})()").await?;
    assert_eq!(loaded, 12);
    assert_eq!(
        page.evaluate::<String>("document.title").await?,
        "Sample list"
    );
    let slow = slow.stop().await?;
    assert!(!slow.is_complete());
    assert_eq!(slow.remaining.len(), 1);
    assert_eq!(slow.stats.lost_records + slow.stats.recorded, 12);
    assert!(slow.stats.peak_retained_bytes <= 65536);
    assert_eq!(slow.stats.pending_reads, 0);
    eprintln!("queue pressure {:?}", slow.stats);
    let mut raw = page.subscribe(Capture::default().event_bytes(1).url_contains("/xhr"))?;
    page.evaluate::<Value>("fetch('/xhr').then(r=>r.json())")
        .await?;
    assert!(matches!(raw.next().await,Err(Error::Lagged {lost}) if lost>0));
    let report = raw.stop().await?;
    assert!(!report.is_complete());
    assert!(report.stats.lost_events >= 1);
    let mut phases = page.network_events(1, 1)?;
    page.evaluate::<Value>("fetch('/xhr').then(r=>r.json())")
        .await?;
    assert!(matches!(phases.next().await,Err(Error::Lagged {lost}) if lost>=1));
    drop(phases);
    let mut over = page.subscribe(Capture::default().url_contains("/xhr").retained_bytes(8192))?;
    page.evaluate::<Value>("fetch('/xhr').then(r=>r.json())")
        .await?;
    assert_eq!(over.next().await?.body.missing(), Some(Missing::Budget));
    assert!(!over.stop().await?.is_complete());
    let unfinished = page.subscribe(Capture::default().url_contains("/held").expected(1))?;
    let mut events = page.network_events(32, 65536)?;
    let observe = async {
        tokio::time::timeout(Duration::from_secs(3), site.counts.held.notified())
            .await
            .unwrap();
        let seen=tokio::time::timeout(Duration::from_millis(750),async {
            while !matches!(events.next().await?,NetworkEvent::Request {request,..} if request.url.path()=="/held") {}
            Ok::<_,Error>(())
        }).await.ok().transpose()?.is_some();
        let report = unfinished.stop().await?;
        site.counts.release.notify_one();
        assert_eq!(
            seen,
            page.selection()
                .supports(umbrarum::Capability::EarlyRequestEvents)
        );
        assert_eq!(report.stats.unfinished, u64::from(seen));
        Ok::<_, Error>(report)
    };
    let trigger = page.evaluate::<String>("fetch('/held').then(r=>r.text())");
    let (result, body) = tokio::try_join!(observe, trigger)?;
    assert_eq!(body, "released");
    assert!(!result.is_complete());
    drop(events);
    let redirects = page.subscribe(Capture::default().resource_type("Document").expected(3))?;
    let filtered = page.subscribe(Capture::default().url_contains("/catalog").expected(1))?;
    let nav = page.navigate(site.url("/hops")).await?;
    assert_eq!(nav.status, Some(200));
    assert_eq!(nav.url.path(), "/catalog");
    let report = redirects.stop().await?;
    let chain = report
        .remaining
        .iter()
        .map(|e| {
            (
                e.request.url.path(),
                e.request.redirect_step,
                e.response.as_ref().unwrap().status,
                e.terminal,
            )
        })
        .collect::<Vec<_>>();
    let scoped = filtered.stop().await?;
    assert!(scoped.is_complete());
    assert_eq!(
        report.is_complete(),
        page.selection()
            .supports(umbrarum::Capability::RedirectEvents)
    );
    if engine == Engine::Chrome || extended {
        assert_eq!(
            chain,
            [
                ("/hops", 0, 301, Terminal::Redirect),
                ("/jump", 1, 302, Terminal::Redirect),
                ("/catalog", 2, 200, Terminal::Finished)
            ]
        );
        assert_eq!(scoped.remaining[0].request.redirect_step, 2);
        for (entry, location) in report.remaining.iter().zip(["/jump", "/catalog"]) {
            assert_eq!(
                entry.response.as_ref().unwrap().headers.value().unwrap()["location"],
                location
            );
        }
    } else {
        assert_eq!(chain, [("/catalog", 0, 200, Terminal::Finished)]);
        assert_eq!(scoped.remaining[0].request.redirect_step, 0);
    }
    ctx.close().await?;
    browser.close().await
}

#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn obscura_capture() -> Result<()> {
    capture(Engine::Obscura, false).await
}
#[tokio::test]
#[ignore = "requires CHROME"]
async fn chrome_capture() -> Result<()> {
    capture(Engine::Chrome, false).await
}

#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_capture() -> Result<()> {
    capture(Engine::Obscura, true).await
}

#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_request_bounds_and_cross_tab_reads() -> Result<()> {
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
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    let other = context.new_page().await?;
    page.navigate(site.url("/catalog")).await?;
    let config = Capture::default()
        .url_contains("/upload?")
        .require_request_headers()
        .require_post_data()
        .body_limit(128)
        .expected(6);
    let mut events = page.subscribe(config)?;
    let upload =
        "async n=>{const body=n==='binary'?new Uint8Array([0,255,128,32,1,2]):'u'.repeat(+n);
        const r=await fetch('/upload?'+n,{method:'POST',headers:{'X-Fixture':'upload'},body});
        return [r.status,+(await r.text())]}";
    let binary = page.evaluate_with::<Value>(upload, &"binary").await?;
    assert_eq!(binary, json!([200, 6]));
    let rec = events.next().await?;
    assert_eq!(
        rec.request.post_data.value().unwrap().as_ref(),
        [0, 255, 128, 32, 1, 2]
    );
    assert!(matches!(
        page.request_post_data(&rec.request).await,
        Err(Error::Protocol { .. })
    ));
    let max = 1 << 20;
    let mut first = None;
    for size in [max, max, max, max, max + 1] {
        let result = page.evaluate_with::<Value>(upload, &size).await?;
        assert_eq!(result, json!([200, size]));
        let rec = events.next().await?;
        assert_eq!(rec.request.headers.value().unwrap()["x-fixture"], "upload");
        assert_eq!(
            rec.body.value().unwrap().as_ref(),
            size.to_string().as_bytes()
        );
        if size == max {
            let body = rec.request.post_data.value().expect("exact-size upload");
            assert_eq!(body.len(), size);
            assert!(body.iter().all(|&b| b == b'u'));
            let text = page.request_post_data(&rec.request).await?;
            assert_eq!(text.as_bytes(), body.as_ref());
            assert!(matches!(
                other.request_post_data(&rec.request).await,
                Err(Error::Invalid(_))
            ));
            if first.is_none() {
                first = Some(rec.request);
            }
        } else {
            assert_eq!(rec.request.post_data.missing(), Some(Missing::NotReported));
            assert!(matches!(
                page.request_post_data(&rec.request).await,
                Err(Error::Protocol { .. })
            ));
        }
    }
    // Four entries plus their metadata exceed the aggregate four MiB budget.
    assert!(matches!(
        page.request_post_data(&first.unwrap()).await,
        Err(Error::Protocol { .. })
    ));
    let report = events.stop().await?;
    assert!(!report.is_complete());
    assert_eq!((report.stats.incomplete, report.stats.recorded), (1, 6));
    assert_eq!(site.counts.writes.load(Ordering::SeqCst), 6);
    context.close().await?;
    browser.close().await
}
