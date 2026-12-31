use super::*;
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
};

fn browser_cookie() -> Value {
    json!({"domain":".example.test","name":"value","value":"x","path":"/scope","secure":true,
        "session":true,"httpOnly":true,"sameSite":"None"})
}

#[test]
fn partition_and_unrepresentable_attributes_fail_before_import() {
    let url = Url::parse("https://one.example.test/scope/doc").unwrap();
    for (field, value) in [
        ("partitionKey", json!({"topLevelSite":"https://other.test"})),
        ("partitionKeyOpaque", json!(true)),
        ("partitioned", json!(true)),
        ("sameSite", json!("Unknown")),
        ("partitionKeyOpaque", json!(0)),
        ("partitioned", json!("false")),
        ("session", json!(false)),
        ("secure", json!(false)),
        ("httpOnly", Value::Null),
    ] {
        let mut c = browser_cookie();
        c[field] = value;
        assert!(
            matches!(parse_browser(&c, &url), Err(Error::CookieScope(_))),
            "{field}"
        );
    }
    let (key, attrs) = parse_browser(&browser_cookie(), &url).unwrap();
    assert!(!key.host_only);
    assert_eq!(key.domain.as_ref(), "example.test");
    let attrs = attrs.unwrap();
    assert!(attrs.http_only && attrs.secure);
    assert_eq!(attrs.same_site, Some(SameSite::None));
    let other = Url::parse("https://one.example.test/scoped").unwrap();
    assert!(
        parse_browser(&browser_cookie(), &other)
            .unwrap()
            .1
            .is_none()
    );
}

#[test]
fn a_deletion_cannot_resurrect_a_value_or_overwrite_a_concurrent_change() {
    let url = Url::parse("https://one.example.test/scope/doc").unwrap();
    let access = Access::new(&url, &SiteContext::Direct, &Method::GET);
    let (k, attrs) = parse_browser(&browser_cookie(), &url).unwrap();
    let mut attrs = attrs.unwrap();
    let seeded = Entries::from([(k.clone(), attrs.clone())]);
    let empty = Entries::new();
    let preserved = Plan::between(&seeded, &empty, &seeded, &url, &access).unwrap();
    assert_eq!(preserved.report.preserved, 1);
    assert!(preserved.changed.is_empty());
    let deletion = Plan::between(&empty, &seeded, &seeded, &url, &access).unwrap();
    assert_eq!(deletion.report.deleted, 1);
    attrs.value = "changed".into();
    let alternative = Entries::from([(k, attrs)]);
    assert!(matches!(
        Plan::between(&empty, &alternative, &seeded, &url, &access),
        Err(Error::CookieConflict { count: 1 })
    ));
    assert!(matches!(
        deletion.check(&seeded, &alternative),
        Err(Error::CookieConflict { count: 1 })
    ));
}

async fn engine_cookies(engine: Engine, extended: bool) -> Result<()> {
    let key = if extended {
        "OBSCURA_PATCHED"
    } else if engine == Engine::Chrome {
        "CHROME"
    } else {
        "OBSCURA"
    };
    let mut builder = Browser::builder()
        .executable(engine, std::env::var_os(key).unwrap())
        .allow_private_network(true);
    if extended {
        builder = builder
            .obscura_extension()
            .require(crate::Capability::ExactCookieScope);
    }
    let browser = builder.connect().await?;
    let exact = browser
        .selection()
        .supports(crate::Capability::ExactCookieScope);
    let keys = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    #[expect(
        deprecated,
        reason = "the isolated TLS fixture uses the same ring provider as the HTTP feature"
    )]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let tls = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![keys.cert.der().clone()],
            PrivatePkcs8KeyDer::from(keys.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let accept = TlsAcceptor::from(Arc::new(tls));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/path", listener.local_addr().unwrap());
    let service = tokio::spawn(async move {
        for n in 0..2 {
            let (s, _) = listener.accept().await.unwrap();
            let mut stream = accept.accept(s).await.unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                assert!(header.len() < 8192);
                header.push(stream.read_u8().await.unwrap());
            }
            let line = String::from_utf8(header)
                .unwrap()
                .lines()
                .find(|s| s.to_ascii_lowercase().starts_with("cookie:"))
                .unwrap_or("")
                .to_owned();
            let extra = if n == 0 {
                assert!(line.is_empty());
                "Set-Cookie: __Host-id=one; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=600\r\n"
            } else {
                assert!(line.contains("__Host-id=one"));
                assert!(line.contains("returned=two"));
                ""
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\n{extra}Connection: close\r\nContent-Length: 2\r\n\r\nok"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.shutdown().await.unwrap();
        }
    });
    let client = Client::builder().add_root_pem(keys.cert.pem()).build()?;
    let session = HybridSession::new(&client, &browser).await?;
    assert_eq!(session.http.get(&url).send().await?.text().await?, "ok");
    let report = session.to_browser(&url).await?;
    assert_eq!(report.copied, 1);
    let stored = session
        .browser_entries(&Url::parse(&url).unwrap(), session.page.deadline()?)
        .await?;
    let (name, cookie) = stored.entries.first_key_value().unwrap();
    assert_eq!(name.name.as_ref(), "__Host-id");
    assert!(name.host_only && cookie.http_only && cookie.secure && cookie.expires.unwrap() > now());
    assert_eq!(cookie.same_site, Some(SameSite::Strict));
    let subdomain = "https://one.example.test/path";
    let params = json!({"cookies":[
        {"url":url,"name":"returned","value":"two","path":"/","httpOnly":true,"secure":true,"sameSite":"None"},
        {"domain":".example.test","name":"wide","value":"parent","path":"/","sameSite":"Lax"},
        {"url":subdomain,"name":"narrow","value":"local","path":"/","sameSite":"Lax"},
    ]});
    session
        .page
        .call("Network.setCookies", params, session.page.deadline()?)
        .await?;
    let raw = session
        .page
        .call("Network.getAllCookies", json!({}), session.page.deadline()?)
        .await?;
    let wide = raw["cookies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "wide")
        .unwrap();
    assert_eq!(wide["domain"].as_str().unwrap().starts_with('.'), exact);
    if !exact {
        assert!(matches!(
            session.to_http(&url).await,
            Err(Error::CookieScope(_))
        ));
        assert_eq!(session.http.jar()?.entries.len(), 1);
        session
            .page
            .call(
                "Network.deleteCookies",
                json!({"name":"returned","domain":"127.0.0.1","path":"/"}),
                session.page.deadline()?,
            )
            .await?;
        session
            .page
            .call(
                "Network.setCookies",
                json!({"cookies":[{"url":"http://127.0.0.1/","name":"returned",
            "value":"two","path":"/","httpOnly":true,"secure":false,"sameSite":"Strict"}]}),
                session.page.deadline()?,
            )
            .await?;
    }
    assert_eq!(session.to_http(&url).await?.copied, 1);
    assert_eq!(session.http.get(&url).send().await?.text().await?, "ok");
    service.await.unwrap();
    if !exact {
        for target in [subdomain, "https://example.test/path"] {
            assert!(matches!(
                session.to_http(target).await,
                Err(Error::CookieScope(_))
            ));
        }
        assert_eq!(session.http.jar()?.entries.len(), 2);
    } else {
        assert_eq!(session.to_http(subdomain).await?.copied, 2);
        let another = Url::parse("https://two.example.test/path").unwrap();
        let access = Access::new(&another, &SiteContext::Direct, &Method::GET);
        assert_eq!(
            session.http.jar()?.header(&another, &access)?.unwrap(),
            "wide=parent"
        );
        let check = HybridSession::from_http(session.http.clone(), &browser).await?;
        assert_eq!(check.to_browser(subdomain).await?.copied, 2);
        let cookies = check
            .page
            .call(
                "Network.getCookies",
                json!({"urls":[another.as_str()]}),
                check.page.deadline()?,
            )
            .await?;
        let list = cookies["cookies"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["domain"], ".example.test");
        assert_eq!(list[0]["name"], "wide");
        check.context.close().await?;
        let params = json!({"cookies":[
            {"url":url,"name":"other","value":"x","path":"/","httpOnly":true,"secure":true,"sameSite":"Strict"},
            {"url":url,"name":"part","value":"y","path":"/","httpOnly":true,"secure":true,"sameSite":"None",
             "partitionKey":{"topLevelSite":"https://example.test","hasCrossSiteAncestor":true}}
        ]});
        let result = session
            .page
            .call("Network.setCookies", params, session.page.deadline()?)
            .await;
        if extended {
            assert!(matches!(result, Err(Error::Protocol { .. })));
            assert_eq!(session.to_http(&url).await?.copied, 0);
        } else {
            result?;
            assert!(matches!(
                session.to_http(&url).await,
                Err(Error::CookieScope("partitioned cookies"))
            ));
        }
        assert_eq!(session.http.jar()?.entries.len(), 4, "no partial import");
    }
    assert_eq!(
        session.page.evaluate::<String>("location.href").await?,
        "about:blank"
    );
    session.close().await?;
    browser.close().await
}

#[tokio::test]
#[ignore = "requires CHROME"]
async fn chrome_cookie_scopes() -> Result<()> {
    engine_cookies(Engine::Chrome, false).await
}
#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn obscura_cookie_scopes() -> Result<()> {
    engine_cookies(Engine::Obscura, false).await
}
#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_cookie_scopes() -> Result<()> {
    engine_cookies(Engine::Obscura, true).await
}

#[test]
fn transfer_history_cannot_grow_past_the_session_limit() {
    let source = Url::parse("https://one.example.test/scope/").unwrap();
    let access = Access::new(&source, &SiteContext::Direct, &Method::GET);
    let (k, v) = parse_browser(&browser_cookie(), &source).unwrap();
    let other = Key {
        domain: "other.test".into(),
        ..k.clone()
    };
    let old = Entries::from([(other, v.clone().unwrap())]);
    let entries = Entries::from([(k, v.unwrap())]);
    let plan = Plan::between(&entries, &Entries::new(), &old, &source, &access).unwrap();
    assert!(matches!(
        plan.check_history(&old, &entries, 1),
        Err(Error::Limit { limit: 1, .. })
    ));
    assert!(plan.check_history(&old, &entries, 2).is_ok());
    assert!(matches!(
        plan.check_obscura(Direction::ToBrowser, &entries, &source),
        Err(Error::CookieScope(_))
    ));
}

#[test]
fn scope_collisions_and_unrelated_eviction_are_detected() {
    let url = Url::parse("https://example.test/scope/").unwrap();
    let access = Access::new(&url, &SiteContext::Direct, &Method::GET);
    let (wide, value) = parse_browser(&browser_cookie(), &url).unwrap();
    let local = Key {
        host_only: true,
        ..wide.clone()
    };
    let unrelated = Key {
        domain: "other.test".into(),
        ..local.clone()
    };
    let mut source = Entries::from([(wide.clone(), value.clone().unwrap())]);
    let before = BrowserSnapshot {
        entries: Entries::new(),
        keys: BTreeSet::from([unrelated.clone()]),
    };
    let plan = Plan::between(&source, &before.entries, &Entries::new(), &url, &access).unwrap();
    assert!(matches!(
        plan.check_browser_slots(&source, &BTreeSet::from([local.clone()])),
        Err(Error::CookieScope(_))
    ));
    let mut after = BrowserSnapshot {
        keys: BTreeSet::from([wide]),
        entries: source.clone(),
    };
    assert!(!plan.verified(&before, &after, &source));
    after.keys.insert(unrelated);
    assert!(plan.verified(&before, &after, &source));
    // A missing value alone is insufficient proof of deletion. An expired
    // or unreported entry may still occupy its browser storage slot.
    let empty = Entries::new();
    let deletion = Plan::between(&empty, &source, &source, &url, &access).unwrap();
    let hidden = BrowserSnapshot {
        keys: after.keys.clone(),
        entries: Entries::new(),
    };
    assert!(!deletion.verified(&after, &hidden, &empty));
    assert!(deletion.verified(&after, &before, &empty));
    source.insert(local, value.unwrap());
    let plan = Plan::between(&source, &before.entries, &Entries::new(), &url, &access).unwrap();
    assert!(matches!(
        plan.check_browser_slots(&source, &before.keys),
        Err(Error::CookieScope(_))
    ));
}

#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_preserves_out_of_scope_host_cookie_when_domain_conflicts() -> Result<()> {
    let browser = Browser::builder()
        .executable(
            Engine::Obscura,
            std::env::var_os("OBSCURA_PATCHED").unwrap(),
        )
        .obscura_extension()
        .connect()
        .await?;
    let session = HybridSession::new(&Client::new()?, &browser).await?;
    let parent = "https://example.test/scope/";
    let origin = Url::parse("https://one.example.test/scope/").unwrap();
    let (key, value) = parse_browser(&browser_cookie(), &origin)?;
    session.http.jar()?.put(key, value);
    session.page.call("Network.setCookies", json!({"cookies":[
        {"url":parent,"name":"value","value":"prior","path":"/scope","secure":true,"httpOnly":true}
    ]}),session.page.deadline()?).await?;
    assert!(matches!(
        session.to_browser(&origin).await,
        Err(Error::CookieScope(_))
    ));
    let snapshot = session
        .page
        .call("Network.getAllCookies", json!({}), session.page.deadline()?)
        .await?;
    assert_eq!(snapshot["cookies"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["cookies"][0]["hostOnly"], true);
    assert_eq!(snapshot["cookies"][0]["value"], "prior");
    session.close().await?;
    browser.close().await
}
