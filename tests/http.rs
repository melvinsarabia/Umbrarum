//! Public HTTP contract over real loopback sockets.
#![cfg(feature = "http")]

mod support;

use serde_json::{Value, json};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use support::Site;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use umbrarum::{
    CancellationToken, Client, CookieIssue, Error, Failure, Method, SiteContext, StatusCode, Url,
};

#[tokio::test]
async fn methods_encodings_headers_and_reuse() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let s = Client::new()?.session();
    let r = s
        .request(Method::PATCH, site.url("/echo?x=1"))
        .query(&[("x", "2"), ("q", "a b")])
        .header("x-item", "first")
        .header("x-item", "second")
        .body(vec![97, 98])
        .send()
        .await?;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.headers().get_all("x-multi").iter().collect::<Vec<_>>(),
        ["one", "two"]
    );
    let data = r.json::<Value>().await?;
    assert_eq!(data["items"], json!(["first", "second"]));
    assert_eq!(data["query"], "x=1&x=2&q=a+b");
    assert_eq!(data["method"], "PATCH");
    assert_eq!(data["body"], "ab");
    let next = s
        .post(site.url("/echo"))
        .form(&[("a", "+ b")])
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(
        data["port"], next["port"],
        "connection should be reused after consuming the body"
    );
    assert_eq!(next["body"], "a=%2B+b");
    assert_eq!(next["contentType"], "application/x-www-form-urlencoded");
    let payload = json!({"x":"日本"});
    let next = s
        .post(site.url("/echo"))
        .json(&payload)
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(next["body"], payload.to_string());
    assert_eq!(next["contentType"], "application/json");
    assert_eq!(
        &s.get(site.url("/binary")).send().await?.bytes().await?[..],
        &[0, 255, 128, 32, 1, 2]
    );
    assert!(matches!(
        s.get(site.url("/binary")).send().await?.text().await,
        Err(Error::Decode("UTF-8"))
    ));
    Ok(())
}

#[tokio::test]
async fn redirect_scope_and_returned_statuses() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let s = Client::new()?.session();
    let r = s.get(site.url("/hops")).send().await?;
    assert_eq!(
        r.history()
            .iter()
            .map(|h| h.status.as_u16())
            .collect::<Vec<_>>(),
        [301, 302]
    );
    assert_eq!(r.url().path(), "/catalog");
    assert!(r.text().await?.contains("Sample list"));
    assert_eq!(
        s.get(site.url("/check")).send().await?.text().await?,
        "arrival=yes"
    );
    let remote = s
        .get(site.url("/swap"))
        .header("authorization", "Bearer fixture")
        .header("x-secret", "private")
        .send()
        .await?
        .json::<Value>()
        .await?;
    for key in ["auth", "token", "cookies"] {
        assert_eq!(remote[key], "");
    }
    assert_eq!(
        s.get(site.url("/jump"))
            .redirect_limit(0)
            .send()
            .await?
            .status()
            .as_u16(),
        302
    );
    assert!(matches!(
        s.get(site.url("/loop")).redirect_limit(2).send().await,
        Err(Error::Limit { limit: 2, .. })
    ));
    assert_eq!(
        s.post(site.url("/preserve"))
            .body("x")
            .send()
            .await?
            .status()
            .as_u16(),
        307
    );
    assert_eq!(
        s.get(site.url("/swap"))
            .body("private")
            .send()
            .await?
            .status()
            .as_u16(),
        302
    );
    let see = s
        .post(site.url("/see"))
        .body("x")
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(see["method"], "GET");
    assert_eq!(see["body"], "");
    for (path, code) in [("/deny", 403), ("/missing", 404), ("/rate", 429)] {
        let before = site.counts.visits.load(Ordering::SeqCst);
        let r = s.get(site.url(path)).send().await?;
        assert_eq!(r.status().as_u16(), code);
        if code == 429 {
            assert_eq!(r.retry_after(), Some(Duration::from_secs(7)));
        }
        assert_eq!(site.counts.visits.load(Ordering::SeqCst), before + 1);
    }
    Ok(())
}

#[tokio::test]
async fn isolates_same_name_and_path_cookies() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let client = Client::new()?;
    let a = client.session();
    let b = client.session();
    let (ra, rb) = tokio::try_join!(
        a.get(site.url("/seed/a")).send(),
        b.get(site.url("/seed/b")).send()
    )?;
    assert_eq!(ra.text().await?, "sid=a; scope=root");
    assert_eq!(rb.text().await?, "sid=b; scope=root");
    assert_eq!(
        a.get(site.url("/scoped/check"))
            .send()
            .await?
            .text()
            .await?,
        "scope=nested; sid=a; scope=root"
    );
    assert_eq!(
        b.get(site.url("/scopedX")).send().await?.text().await?,
        "sid=b; scope=root"
    );
    drop(a.get(site.url("/delete")).send().await?);
    assert_eq!(
        a.get(site.url("/check")).send().await?.text().await?,
        "scope=root"
    );
    assert_eq!(
        b.get(site.url("/check")).send().await?.text().await?,
        "sid=b; scope=root"
    );
    b.clear_cookies()?;
    assert!(
        b.get(site.url("/check"))
            .send()
            .await?
            .text()
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn cookie_attributes_and_site_context() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let s = Client::new()?.session();
    let r = s.get(site.url("/invalid")).send().await?;
    assert_eq!(
        r.cookie_issues(),
        [
            CookieIssue::Insecure,
            CookieIssue::Partitioned,
            CookieIssue::Scope
        ]
    );
    assert_eq!(
        s.get(site.url("/check")).send().await?.text().await?,
        "strict=one; lax=two"
    );
    let from = Url::parse("https://unrelated.invalid/").unwrap();
    let request = s
        .get(site.url("/check"))
        .site_context(SiteContext::Subresource(from.clone()));
    assert_eq!(request.send().await?.text().await?, "");
    let top = SiteContext::Navigation(from);
    assert_eq!(
        s.get(site.url("/check"))
            .site_context(top.clone())
            .send()
            .await?
            .text()
            .await?,
        "lax=two"
    );
    assert_eq!(
        s.post(site.url("/check"))
            .site_context(top)
            .send()
            .await?
            .text()
            .await?,
        ""
    );
    let tiny = Client::builder().cookie_capacity(1).build()?.session();
    let r = tiny.get(site.url("/seed/b")).send().await?;
    assert_eq!(
        r.cookie_issues(),
        [CookieIssue::Capacity, CookieIssue::Capacity]
    );
    assert_eq!(r.text().await?, "sid=b");
    Ok(())
}

#[tokio::test]
async fn buffered_reads_check_the_actual_body_even_with_a_length_hint() -> umbrarum::Result<()> {
    const SIZE: usize = 256 * 1024 + 19;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/body", listener.local_addr().unwrap());
    let site = tokio::spawn(async move {
        for length in [SIZE, SIZE, SIZE + 1] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                request.push(socket.read_u8().await.unwrap());
            }
            let head =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&vec![b'a'; SIZE]).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });
    let session = Client::new()?.session();
    let request = || session.get(&url).timeout(Duration::from_secs(5));
    let mut partial = request().byte_limit(SIZE).send().await?;
    let prefix = partial.chunk().await?.unwrap();
    let rest = partial.bytes().await?;
    assert_eq!(prefix.len() + rest.len(), SIZE);
    assert!(prefix.iter().chain(&rest).all(|&b| b == b'a'));
    assert!(matches!(
        request().byte_limit(SIZE - 1).send().await?.bytes().await,
        Err(Error::Limit { limit, .. }) if limit == SIZE - 1
    ));
    assert!(matches!(
        request().send().await?.bytes().await,
        Err(Error::Transport { .. })
    ));
    tokio::time::timeout(Duration::from_secs(5), site)
        .await
        .unwrap()
        .unwrap();
    Ok(())
}

#[tokio::test]
async fn streaming_early_stop_limits_and_deadline() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let s = Client::new()?.session();
    let mut r = s.get(site.url("/stream")).send().await?;
    assert_eq!(r.version(), umbrarum::Version::HTTP_11);
    assert_eq!(r.chunk().await?.unwrap(), "prefix");
    assert_eq!(r.bytes_read(), 6);
    drop(r);
    assert_eq!(
        s.get(site.url("/stream")).send().await?.text().await?,
        "prefixsuffix"
    );
    assert_eq!(
        s.get(site.url("/gzip"))
            .byte_limit(32768)
            .send()
            .await?
            .bytes()
            .await?
            .len(),
        32768
    );
    assert!(matches!(
        s.get(site.url("/gzip"))
            .byte_limit(32767)
            .send()
            .await?
            .bytes()
            .await,
        Err(Error::Limit { limit: 32767, .. })
    ));
    assert!(
        s.get(site.url("/blank"))
            .byte_limit(0)
            .send()
            .await?
            .bytes()
            .await?
            .is_empty()
    );
    let r = s
        .get(site.url("/stream"))
        .timeout(Duration::from_millis(150))
        .send()
        .await?;
    assert!(matches!(r.bytes().await, Err(Error::Timeout(_))));
    Ok(())
}

#[tokio::test]
async fn buffering_after_a_chunk_obeys_the_original_decoded_limit() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let session = Client::new()?.session();
    for limit in [12, 11] {
        let mut response = session
            .get(site.url("/stream"))
            .byte_limit(limit)
            .send()
            .await?;
        assert_eq!(response.chunk().await?.unwrap(), "prefix");
        let rest = response.bytes().await;
        if limit == 12 {
            assert_eq!(rest?, "suffix");
        } else {
            assert!(matches!(rest, Err(Error::Limit { limit: n, .. }) if n == limit));
        }
    }
    Ok(())
}

#[tokio::test]
async fn cancelling_one_reader_leaves_another_session_usable() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let pool = Client::new()?;
    let a = pool.session();
    let b = pool.session();
    let token = CancellationToken::new();
    let mut r = a
        .get(site.url("/stream"))
        .cancellation(token.clone())
        .send()
        .await?;
    assert_eq!(r.chunk().await?.unwrap(), "prefix");
    token.cancel();
    assert!(matches!(r.chunk().await, Err(Error::Cancelled(_))));
    assert!(
        matches!(r.bytes().await, Err(Error::Cancelled(_))),
        "a second read must not report an empty success"
    );
    let r = a.get(site.url("/stream")).send().await?;
    a.close();
    assert!(matches!(r.bytes().await, Err(Error::Cancelled(_))));
    assert!(matches!(
        a.get(site.url("/echo")).send().await,
        Err(Error::Cancelled(_))
    ));
    assert_eq!(b.get(site.url("/check")).send().await?.text().await?, "");
    Ok(())
}

#[tokio::test]
async fn an_ambiguous_write_happens_once() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let s = Client::new()?.session();
    let token = CancellationToken::new();
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        s.post(site.url("/write"))
            .body("never")
            .cancellation(cancelled)
            .send()
            .await,
        Err(Error::Cancelled(_))
    ));
    assert_eq!(site.counts.writes.load(Ordering::SeqCst), 0);
    let task = tokio::spawn(
        s.post(site.url("/write"))
            .body("one")
            .cancellation(token.clone())
            .send(),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while site.counts.writes.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    token.cancel();
    assert!(matches!(task.await.unwrap(), Err(Error::Uncertain { .. })));
    assert_eq!(site.counts.writes.load(Ordering::SeqCst), 1);
    let before = site.counts.visits.load(Ordering::SeqCst);
    assert!(matches!(
        s.get(site.url("/deny"))
            .header("cookie", "unsafe=yes")
            .send()
            .await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(before, site.counts.visits.load(Ordering::SeqCst));
    Ok(())
}

#[tokio::test]
async fn explicit_proxy_receives_absolute_targets_and_respects_origin_boundaries()
-> umbrarum::Result<()> {
    // The proxy is the entire fixture. There is no upstream routing or DNS.
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", server.local_addr().unwrap());
    let responder = tokio::spawn(async move {
        let requests = [
            (
                "http://127.0.0.1:1/start",
                "302 Found",
                "Set-Cookie: ticket=local; Path=/\r\nLocation: /check\r\n",
            ),
            (
                "http://127.0.0.1:1/check",
                "302 Found",
                "Location: http://127.0.0.2:1/finish\r\n",
            ),
            (
                "http://127.0.0.2:1/finish",
                "429 Too Many Requests",
                "Retry-After: Sun, 06 Nov 1994 08:49:37 GMT\r\n",
            ),
        ];
        for (i, (url, status, fields)) in requests.into_iter().enumerate() {
            let (mut connection, _) = server.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                request.push(connection.read_u8().await.unwrap());
            }
            let text = String::from_utf8(request).unwrap().to_ascii_lowercase();
            assert!(text.starts_with(&format!("get {url} http/1.1\r\n")));
            assert_eq!(text.contains("\r\ncookie: ticket=local\r\n"), i == 1);
            assert_eq!(text.contains("\r\nx-session: local\r\n"), i < 2);
            assert_eq!(
                text.contains("\r\nauthorization: bearer fixture\r\n"),
                i < 2
            );
            let reply = format!(
                "HTTP/1.1 {status}\r\n{fields}Content-Length: 2\r\nConnection: close\r\n\r\nok"
            );
            connection.write_all(reply.as_bytes()).await.unwrap();
            connection.shutdown().await.unwrap();
        }
    });
    let result = Client::builder()
        .proxy(proxy)
        .build()?
        .session()
        .get("http://127.0.0.1:1/start")
        .header("x-session", "local")
        .header("Authorization", "Bearer fixture")
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    assert_eq!(result.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(result.history().len(), 2);
    assert_eq!(result.retry_after(), Some(Duration::ZERO));
    assert_eq!(result.text().await?, "ok");
    responder.await.unwrap();
    Ok(())
}

#[tokio::test]
async fn refused_proxy_never_uses_a_direct_route() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let address = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let proxy = format!("http://{address}");
    let s = Client::builder().proxy(&proxy).build()?.session();
    let err = s
        .get(site.url("/echo?secret=forbidden"))
        .send()
        .await
        .err()
        .unwrap();
    assert!(matches!(
        err,
        Error::Transport {
            kind: Failure::Proxy,
            ..
        }
    ));
    assert!(!format!("{err:?}").contains("forbidden"));
    assert_eq!(site.counts.visits.load(Ordering::SeqCst), 0);
    let s = Client::new()?.session();
    assert!(matches!(
        s.get(&proxy).send().await,
        Err(Error::Transport {
            kind: Failure::Connect,
            ..
        })
    ));
    Ok(())
}

#[test]
fn empty_or_invalid_private_root_fails_during_configuration() {
    for pem in [
        "",
        "no certificate here",
        "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n",
    ] {
        assert!(matches!(
            Client::builder().add_root_pem(pem).build(),
            Err(Error::Invalid(_))
        ));
    }
}

fn local_tls() -> (tokio_rustls::rustls::ServerConfig, String) {
    use tokio_rustls::rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
    let keys = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    #[expect(
        deprecated,
        reason = "the isolated TLS fixture uses the same ring provider as the HTTP feature"
    )]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![keys.cert.der().clone()],
            PrivatePkcs8KeyDer::from(keys.signing_key.serialize_der()).into(),
        )
        .unwrap();
    (config, keys.cert.pem())
}

#[tokio::test]
async fn tls_checks_trust_and_secure_cookie_scope() -> umbrarum::Result<()> {
    let site = Site::start().await;
    let (config, root) = local_tls();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        for i in 0..3 {
            let (socket, _) = listener.accept().await.unwrap();
            let Ok(mut stream) = acceptor.accept(socket).await else {
                assert_eq!(i, 0);
                continue;
            };
            let mut req = vec![0; 4096];
            let n = stream.read(&mut req).await.unwrap();
            let header = String::from_utf8_lossy(&req[..n]).to_lowercase();
            assert_eq!(header.contains("cookie: secure=yes"), i == 2);
            stream.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: secure=yes; Path=/; Secure; HttpOnly; SameSite=None\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await.unwrap();
            stream.shutdown().await.unwrap();
        }
    });
    assert!(Client::new()?.session().get(&url).send().await.is_err());
    let unrelated = rcgen::generate_simple_self_signed(vec!["another.invalid".into()]).unwrap();
    let s = Client::builder()
        .add_root_pem(format!("{}{root}", unrelated.cert.pem()))
        .build()?
        .session();
    for _ in 0..2 {
        assert_eq!(s.get(&url).send().await?.text().await?, "ok");
    }
    assert_eq!(s.get(site.url("/check")).send().await?.text().await?, "");
    task.await.unwrap();
    Ok(())
}

#[tokio::test]
async fn https_multiplexes_isolated_sessions_and_preserves_the_response_version()
-> umbrarum::Result<()> {
    use http::{Response, Version, header};
    const SIZE: usize = 128 * 1024 + 7;
    let (mut config, root) = local_tls();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("https://{}", socket.local_addr().unwrap());
    let (finished, done) = tokio::sync::oneshot::channel();
    let server = async {
        let (tcp, _) = socket.accept().await.unwrap();
        let tls = acceptor.accept(tcp).await.unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        let mut conn = h2::server::handshake(tls).await.unwrap();
        let (seed, mut reply) = conn.accept().await.unwrap().unwrap();
        assert_eq!(seed.uri().path(), "/seed");
        let headers = Response::builder()
            .header(header::SET_COOKIE, "sid=one; Path=/; Secure; HttpOnly")
            .body(())
            .unwrap();
        reply.send_response(headers, true).unwrap();

        // Neither response can start until both requests arrive on this socket.
        let mut pending = Vec::new();
        for _ in 0..2 {
            let (req, stream) = conn.accept().await.unwrap().unwrap();
            let cookie = req.headers().get(header::COOKIE);
            let byte = match req.uri().path() {
                "/one" => {
                    assert_eq!(cookie.unwrap(), "sid=one");
                    b'a'
                }
                "/two" => {
                    assert!(cookie.is_none());
                    b'b'
                }
                path => panic!("unexpected path {path}"),
            };
            pending.push((stream, byte));
        }
        assert_ne!(pending[0].1, pending[1].1);
        for (mut stream, byte) in pending {
            let headers = Response::builder()
                .header(header::CONTENT_LENGTH, SIZE)
                .body(())
                .unwrap();
            stream
                .send_response(headers, false)
                .unwrap()
                .send_data(vec![byte; SIZE].into(), true)
                .unwrap();
        }
        tokio::select! {
            biased;
            result = done => result.unwrap(),
            _ = conn.accept() => panic!("unexpected stream or early disconnect"),
            _ = socket.accept() => panic!("unexpected second connection"),
        }
    };
    let client = async {
        let transport = Client::builder().add_root_pem(root).build()?;
        let first = transport.session();
        let second = transport.session();
        let seed = first.get(format!("{origin}/seed")).send().await?;
        assert!(seed.cookie_issues().is_empty());
        assert!(seed.bytes().await?.is_empty());
        let (a, mut b) = tokio::try_join!(
            first.get(format!("{origin}/one")).byte_limit(SIZE).send(),
            second.get(format!("{origin}/two")).byte_limit(SIZE).send()
        )?;
        assert_eq!(a.version(), Version::HTTP_2);
        let stream = async {
            while let Some(chunk) = b.chunk().await? {
                assert!(chunk.iter().all(|&v| v == b'b'));
            }
            assert_eq!(b.bytes_read(), SIZE);
            assert_eq!(b.version(), Version::HTTP_2);
            Ok::<_, Error>(())
        };
        let (collected, ()) = tokio::try_join!(a.bytes(), stream)?;
        assert_eq!(collected.len(), SIZE);
        assert!(collected.iter().all(|&v| v == b'a'));
        finished.send(()).unwrap();
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(client, server).0
    })
    .await
    .expect("multiplexed requests timed out")
}
