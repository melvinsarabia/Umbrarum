//! Native browser checks. Run the ignored tests with the named binary paths set.
#![cfg(feature = "browser")]

mod support;

use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Duration};
use support::Site;
use umbrarum::{Browser, Capability, Engine, Error, Result};

fn launch(engine: Engine) -> umbrarum::BrowserBuilder {
    let key = match engine {
        Engine::Obscura => "OBSCURA",
        Engine::Chrome => "CHROME",
        _ => unreachable!(),
    };
    let path = std::env::var_os(key)
        .unwrap_or_else(|| panic!("set {key} to a standard local browser executable"));
    Browser::builder()
        .executable(engine, path)
        .pin(engine)
        .allow_private_network(true)
        .timeout(Duration::from_secs(8))
}

#[test]
fn capability_selection_is_pure_and_never_changes_a_pin() {
    let both = || {
        Browser::builder()
            .executable(Engine::Obscura, "unused-a")
            .executable(Engine::Chrome, "unused-b")
    };
    assert_eq!(both().select().unwrap().engine, Engine::Obscura);
    assert_eq!(
        both()
            .require(Capability::NestedXPath)
            .select()
            .unwrap()
            .engine,
        Engine::Obscura
    );
    for cap in [
        Capability::ExactCookieScope,
        Capability::RequestHeaders,
        Capability::PostData,
        Capability::TimeZone,
        Capability::ResponseBytes((2 << 20) + 1),
        Capability::SynchronousXhr,
        Capability::EarlyRequestEvents,
        Capability::RedirectEvents,
    ] {
        assert_eq!(both().require(cap).select().unwrap().engine, Engine::Chrome);
        assert!(matches!(
            both().pin(Engine::Obscura).require(cap).select(),
            Err(Error::Unsupported(_))
        ));
    }
    assert!(
        both()
            .require(Capability::ResponseBytes((10 << 20) + 1))
            .select()
            .is_err()
    );
    for limit in [0, (10 << 20) + 1] {
        assert!(both().obscura_body_limit(limit).select().is_err());
    }
    assert_eq!(
        both()
            .obscura_body_limit(10 << 20)
            .require(Capability::ResponseBytes(10 << 20))
            .select()
            .unwrap()
            .engine,
        Engine::Obscura
    );
    assert!(
        Browser::builder()
            .endpoint(Engine::Obscura, "http://127.0.0.1:9")
            .obscura_body_limit(1)
            .select()
            .is_err()
    );
    for cap in [
        Capability::ExactCookieScope,
        Capability::RequestHeaders,
        Capability::PostData,
    ] {
        let profile = both().obscura_extension().require(cap).select().unwrap();
        assert!(profile.obscura_extension && profile.supports(cap));
        assert_eq!(profile.engine, Engine::Obscura);
    }
    let chrome = both()
        .obscura_extension()
        .require(Capability::TimeZone)
        .select()
        .unwrap();
    assert_eq!(chrome.engine, Engine::Chrome);
    assert!(!chrome.obscura_extension);
    assert!(
        both()
            .endpoint(Engine::Chrome, "http://127.0.0.1:9")
            .select()
            .is_err()
    );
}

#[tokio::test]
#[ignore = "requires stock OBSCURA"]
async fn stock_refuses_unverified_obscura_protocol() {
    let result = launch(Engine::Obscura)
        .obscura_extension()
        .require(Capability::ExactCookieScope)
        .connect()
        .await;
    assert!(matches!(
        result,
        Err(Error::Unsupported("Obscura extension revision 1"))
    ));
}

#[tokio::test]
async fn refuses_missing_executables_and_unsafe_endpoints_before_navigation() {
    assert!(matches!(
        Browser::builder()
            .executable(Engine::Chrome, "umbrarum-missing-engine-8031")
            .connect()
            .await,
        Err(Error::Io { .. })
    ));
    for endpoint in [
        "http://example.invalid",
        "http://secret@127.0.0.1:9222",
        "file:///",
        "http://127.0.0.1:9222/path",
    ] {
        assert!(matches!(
            Browser::builder()
                .endpoint(Engine::Chrome, endpoint)
                .connect()
                .await,
            Err(Error::Invalid(_))
        ));
    }
}

async fn exercise(engine: Engine, extended: bool) -> Result<()> {
    let site = Site::start().await;
    let browser = if extended {
        Browser::builder()
            .executable(
                Engine::Obscura,
                std::env::var_os("OBSCURA_PATCHED").unwrap(),
            )
            .obscura_extension()
            .allow_private_network(true)
            .connect()
            .await?
    } else {
        launch(engine).connect().await?
    };
    eprintln!("connected {engine:?} {}", browser.reported_product());
    assert!(browser.process_id().is_some());
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    let nav = page.navigate(site.url("/jump")).await?;
    eprintln!("navigation ready");
    assert_eq!(
        page.evaluate::<Value>("({count:2,values:[1.25,-4]})")
            .await?,
        json!({"count":2,"values":[1.25,-4]})
    );
    assert_eq!(nav.status, Some(200));
    assert_eq!(nav.url.path(), "/catalog");
    assert_eq!(
        page.evaluate::<String>("document.readyState").await?,
        "complete"
    );
    assert_eq!(
        page.evaluate::<Value>("JSON.parse(document.querySelector('#data').textContent)")
            .await?,
        json!({"rows":[1,2]})
    );
    assert_eq!(page.locator("main ul li").count().await?, 2);
    assert_eq!(page.xpath_texts("//li").await?, ["1", "2"]);
    for path in ["//main/ul/li", "//ul//li", "//main//li"] {
        assert_eq!(page.xpath_texts(path).await?, ["1", "2"]);
    }
    assert!(page.xpath_texts("//main/li").await?.is_empty());
    eprintln!("document and selectors ready");
    if engine == Engine::Chrome {
        let sync:Value=page.evaluate("(()=>{const x=new XMLHttpRequest();x.open('GET','/xhr',false);x.send();return JSON.parse(x.responseText)})()").await?;
        assert_eq!(sync["value"], "café 日本");
        for (name, offset) in [("Pacific/Honolulu", 600), ("Asia/Manila", -480)] {
            page.set_timezone(name).await?;
            assert_eq!(
                page.evaluate::<i32>("new Date('2026-01-01T12:00:00Z').getTimezoneOffset()")
                    .await?,
                offset
            );
        }
    } else {
        assert!(matches!(
            page.set_timezone("Asia/Manila").await,
            Err(Error::Unsupported(_))
        ));
        for path in [
            "//main/",
            "//",
            "//div///li",
            "//1",
            "//li[1]",
            "//ul *",
            "//a,b",
            "//main/../li",
            "//*[@id='x']",
        ] {
            assert!(matches!(
                page.xpath_texts(path).await,
                Err(Error::Unsupported(_))
            ));
        }
    }
    let input = page.locator("#term");
    let text = "a');throw Error('x')// ☁";
    input.fill(text).await?;
    eprintln!("filled");
    page.locator("button").click().await?;
    assert_eq!(page.locator("#result").text().await?, text);
    assert_eq!(input.attribute("id").await?.as_deref(), Some("term"));
    assert!(input.attribute("absent").await?.is_none());
    assert!(input.html().await?.contains("term"));
    // A late element may require several lookups. The action still runs once.
    page.evaluate::<()>(
        r#"(() => {
            window.clicks = 0;
            setTimeout(() => {
                const b = document.createElement('button');
                b.id = 'later';
                b.onclick = () => { window.clicks++ };
                document.body.appendChild(b);
            }, 60);
            return null;
        })()"#,
    )
    .await?;
    page.locator("#later").click().await?;
    assert_eq!(page.evaluate::<usize>("window.clicks").await?, 1);
    assert!(page.html().await?.contains("Sample list"));
    let node = page.locator("#result");
    assert!(page.evaluate::<bool>("(()=>{const old=document.querySelector('#result');const fresh=document.createElement('output');fresh.id='result';fresh.textContent='replaced';old.parentNode.replaceChild(fresh,old);return document.querySelector('#result')!==old})()").await?);
    assert_eq!(node.text().await?, "replaced");
    eprintln!("replacement observed");
    assert_eq!(
        page.evaluate_with::<String>("x=>x.text", &json!({"text":text}))
            .await?,
        text
    );
    let mut last = 0;
    for i in 1..=3 {
        page.wheel(140, 140, 500).await?;
        page.wait_for(&format!("window.completed === {i}")).await?;
        let current = page.evaluate::<f64>("window.scrollY").await? as i32;
        assert!(current > last);
        last = current;
    }
    assert_eq!(
        page.locator("li").texts().await?,
        ["1", "2", "3", "4", "5", "6", "7", "8"]
    );
    assert_eq!(site.counts.batches.load(Ordering::SeqCst), 3);
    eprintln!("wheel POSTs verified");
    assert_eq!(page.reload().await?.status, Some(200));
    assert_eq!(page.locator("li").count().await?, 2);
    assert_eq!(
        page.evaluate::<String>("fetch('/check').then(r=>r.text())")
            .await?,
        "arrival=yes"
    );
    assert_eq!(page.evaluate::<String>("document.cookie").await?, "");
    page.evaluate::<Value>("localStorage.setItem('one','mine')")
        .await?;
    eprintln!("storage set");
    let other = browser.new_context().await?;
    let independent = other.new_page().await?;
    independent.navigate(site.url("/catalog")).await?;
    assert_eq!(
        independent
            .evaluate::<String>("fetch('/check').then(r=>r.text())")
            .await?,
        ""
    );
    assert_eq!(
        independent
            .evaluate::<Value>("localStorage.getItem('one')")
            .await?,
        Value::Null
    );
    let tab = context.new_page().await?;
    for (path, status) in [("/missing", 404), ("/rate", 429), ("/xhr", 200)] {
        assert_eq!(tab.navigate(site.url(path)).await?.status, Some(status));
    }
    let doc = tab
        .evaluate::<String>("document.body.innerText.trim()")
        .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&doc).unwrap(),
        json!({"value":"café 日本"})
    );
    tab.close().await?;
    tab.close().await?;
    assert_eq!(
        page.evaluate::<String>("document.title").await?,
        "Sample list"
    );
    page.block_urls(&["*/blocked*"]).await?;
    let probe = "fetch('/blocked').then(r=>r.status).catch(()=>0)";
    assert_eq!(page.evaluate::<u16>(probe).await?, 0);
    page.block_urls(&[]).await?;
    assert_eq!(page.evaluate::<u16>(probe).await?, 200);
    let mut intercepted = page.interception_events(32, 65536)?;
    let filter = page.filter_resources(&[umbrarum::Resource::Image]).await?;
    assert!(
        page.filter_resources(&[umbrarum::Resource::Font])
            .await
            .is_err()
    );
    let image = "q=>new Promise(resolve=>{const img=new Image();img.onerror=()=>resolve('error');img.onload=()=>resolve('loaded');document.body.appendChild(img);img.src='/pixel.gif?'+q})";
    assert_eq!(
        page.evaluate_with::<String>(image, &"blocked").await?,
        "error"
    );
    assert_eq!(
        page.evaluate::<u16>("fetch('/xhr').then(r=>r.status)")
            .await?,
        200
    );
    page.evaluate::<Value>("window.appendBatch()").await?;
    let post = loop {
        if let umbrarum::NetworkEvent::Paused(p) = intercepted.next().await?
            && p.method == umbrarum::Method::POST
        {
            break p;
        }
    };
    assert_eq!(post.url.path(), "/batch");
    assert_eq!(post.headers.value().unwrap()["x-fixture"], "list");
    if engine == Engine::Chrome || extended {
        assert_eq!(post.post_data.value().unwrap().as_ref(), br#"{"n":1}"#);
    } else {
        assert_eq!(
            post.post_data.missing(),
            Some(umbrarum::Missing::Unsupported)
        );
    }
    assert_eq!(site.counts.batches.load(Ordering::SeqCst), 4);
    assert_eq!(intercepted.lost(), 0);
    drop(intercepted);
    let report = filter.stop().await?;
    assert_eq!(report.blocked, 1);
    assert!(report.continued >= 2);
    assert_eq!(site.counts.pixels.load(Ordering::SeqCst), 0);
    assert_eq!(
        page.evaluate_with::<String>(image, &"control").await?,
        "loaded"
    );
    assert_eq!(site.counts.pixels.load(Ordering::SeqCst), 1);
    context.cancellation().cancel();
    assert!(page.evaluate::<u32>("1").await.is_err());
    context.close().await?;
    assert_eq!(
        independent.evaluate::<String>("document.title").await?,
        "Sample list"
    );
    other.close().await?;
    let (first, second) = tokio::join!(browser.close(), browser.close());
    first?;
    second?;
    assert_eq!(browser.process_id(), None);
    assert!(browser.new_context().await.is_err());
    Ok(())
}

async fn attach(engine: Engine) -> Result<()> {
    let site = Site::start().await;
    let auth = engine == Engine::Obscura;
    let token = "only-for-this-disposable-engine-184309868711";
    let mut opts = launch(engine);
    if auth {
        opts = opts.bearer(token);
    }
    let owner = opts.connect().await?;
    let context = owner.new_context().await?;
    let sibling = context.new_page().await?;
    sibling.navigate(site.url("/catalog")).await?;
    let attach = || Browser::builder().endpoint(engine, owner.endpoint().as_str());
    let mut borrow = attach();
    if auth {
        let rejected = attach().bearer("wrong").connect().await.err();
        let denied = |err: &Option<Error>| {
            matches!(err, Some(Error::Authentication("discovery")))
                || (cfg!(windows)
                    && matches!(
                        err,
                        Some(Error::Transport {
                            phase: "CDP discovery",
                            kind: umbrarum::Failure::Disconnected
                        })
                    ))
        };
        assert!(denied(&rejected), "{rejected:?}");
        let empty = attach().connect().await.err();
        assert!(denied(&empty), "{empty:?}");
        // Authorize discovery independently, then fail the upgrade with a different credential.
        use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};
        let discovery = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
            .get(owner.endpoint().join("/json/version").unwrap())
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let info: Value = serde_json::from_slice(&discovery).unwrap();
        let ws = umbrarum::Url::parse(info["webSocketDebuggerUrl"].as_str().unwrap()).unwrap();
        assert_eq!(ws.host(), owner.endpoint().host());
        assert_eq!(ws.port(), owner.endpoint().port());
        let mut upgrade = ws.as_str().into_client_request().unwrap();
        upgrade.headers_mut().insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_static("Bearer wrong"),
        );
        let rejected = tokio::time::timeout(
            Duration::from_secs(3),
            tokio_tungstenite::connect_async(upgrade),
        )
        .await
        .unwrap();
        assert!(
            match rejected {
                Err(tungstenite::Error::Http(resp)) => matches!(resp.status().as_u16(), 401 | 403),
                Err(tungstenite::Error::Io(_) | tungstenite::Error::Protocol(_)) => true,
                _ => false,
            },
            "unauthorized WebSocket upgrade succeeded or failed unexpectedly"
        );
        borrow = borrow.bearer(token);
    }
    let borrowed = borrow.connect().await?;
    assert_eq!(borrowed.process_id(), None);
    let separate = borrowed.new_context().await?;
    let target = separate.new_page().await?;
    target.navigate(site.url("/jump")).await?;
    assert_eq!(
        target
            .evaluate::<String>("fetch('/echo').then(r=>r.json()).then(x=>x.auth)")
            .await?,
        ""
    );
    borrowed.close().await?;
    assert_eq!(
        sibling.evaluate::<String>("document.title").await?,
        "Sample list"
    );
    assert_eq!(
        sibling
            .evaluate::<String>("fetch('/check').then(r=>r.text())")
            .await?,
        ""
    );
    context.close().await?;
    owner.close().await
}

#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn obscura_browser() -> Result<()> {
    exercise(Engine::Obscura, false).await
}
#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_browser() -> Result<()> {
    exercise(Engine::Obscura, true).await
}
#[tokio::test]
#[ignore = "requires CHROME"]
async fn chrome_browser() -> Result<()> {
    exercise(Engine::Chrome, false).await
}
#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn obscura_attach() -> Result<()> {
    attach(Engine::Obscura).await
}
#[tokio::test]
#[ignore = "requires CHROME"]
async fn chrome_attach() -> Result<()> {
    attach(Engine::Chrome).await
}
