//! End-to-end TLS through both transports without changing system trust.
use super::*;
use crate::{Browser, Capability, Client, HybridSession};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use rcgen::PublicKeyData;
use ring::digest::{SHA256, digest};
use std::{io, path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
};

#[derive(Debug)]
struct Receipt {
    path: String,
    host: String,
    cookies: Vec<String>,
}

async fn serve_one(
    stream: TcpStream,
    acceptor: TlsAcceptor,
    receipts: mpsc::Sender<Receipt>,
) -> io::Result<()> {
    let mut tls = acceptor.accept(stream).await?;
    let mut input = BufReader::new((&mut tls).take(16 << 10));
    let mut line = String::new();
    input.read_line(&mut line).await?;
    let Some(path) = line.split_whitespace().nth(1).map(str::to_owned) else {
        return Ok(());
    };
    let mut host = String::new();
    let mut cookies = vec![];
    loop {
        line.clear();
        if input.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("cookie") {
                cookies.extend(value.split(';').map(|v| v.trim().to_owned()));
            } else if name.eq_ignore_ascii_case("host") {
                host = value.trim().to_owned();
            }
        }
    }
    cookies.sort_unstable();
    let cookie = match path.as_str() {
        "/seed" => "Set-Cookie: __Host-session=one; Secure; HttpOnly; Path=/; SameSite=Lax\r\n",
        "/view" => "Set-Cookie: __Host-returned=two; Secure; HttpOnly; Path=/; SameSite=Lax\r\n",
        _ => "",
    };
    if path != "/favicon.ico" {
        let _ = receipts
            .send(Receipt {
                path,
                host,
                cookies,
            })
            .await;
    }
    tls.write_all(format!("HTTP/1.1 200 OK\r\n{cookie}Content-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").as_bytes()).await?;
    tls.shutdown().await
}

async fn check(receipts: &mut mpsc::Receiver<Receipt>, path: &str, host: &str, expected: &[&str]) {
    let value = timeout(Duration::from_secs(5), receipts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(value.path, path);
    assert_eq!(value.host, host);
    assert_eq!(value.cookies, expected);
}

async fn tls_flow(engine: Engine, executable: &str, extension: bool) -> Result<()> {
    let keys =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    #[expect(deprecated, reason = "match the HTTP feature's TLS provider")]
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
    let port = listener.local_addr().unwrap().port();
    let (tx, mut receipts) = mpsc::channel(16);
    let service = tokio::spawn(async move {
        let mut calls = JoinSet::new();
        loop {
            tokio::select! {
                Ok((socket,_))=listener.accept()=>{
                    // Browsers may open speculative sockets and leave them idle.
                    let accept=accept.clone();
                    let tx=tx.clone();
                    calls.spawn(async move {timeout(Duration::from_secs(10),serve_one(socket,accept,tx)).await});
                }
                Some(_)=calls.join_next(),if !calls.is_empty()=>{}
            }
        }
    });
    let path = PathBuf::from(std::env::var_os(executable).unwrap());
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).unwrap();
    let credential = URL_SAFE_NO_PAD.encode(secret);
    let token = (engine == Engine::Obscura).then_some(credential.as_str());
    let mut launch = Browser::builder().executable(engine, &path);
    if extension {
        launch = launch.obscura_extension();
    }
    let (mut cmd, profile) =
        Owned::prepare(launch.select()?, &path, token, true, &launch.chrome_launch)?;
    match engine {
        Engine::Obscura => {
            let root = profile.path().join("fixture.pem");
            std::fs::write(&root, keys.cert.pem()).unwrap();
            cmd.env("SSL_CERT_FILE", root).env_remove("SSL_CERT_DIR");
        }
        Engine::Chrome => {
            // Allow only this run's ephemeral fixture key on this disposable process.
            let fingerprint = digest(&SHA256, &keys.signing_key.subject_public_key_info());
            cmd.arg(format!(
                "--ignore-certificate-errors-spki-list={}",
                STANDARD.encode(fingerprint)
            ));
        }
    }
    let mut child = Owned::spawn(cmd, profile)?;
    let control = timeout(Duration::from_secs(20), child.ready(engine))
        .await
        .unwrap()?;
    let mut attach = Browser::builder().endpoint(engine, control);
    if let Some(token) = token {
        attach = attach.bearer(token);
    }
    if extension {
        attach = attach.obscura_extension();
    }
    let browser = attach.connect().await?;
    let exact = browser.selection().supports(Capability::ExactCookieScope);
    let client = Client::builder().add_root_pem(keys.cert.pem()).build()?;
    let session = HybridSession::new(&client, &browser).await?;
    let host = format!("127.0.0.1:{port}");
    let other = format!("localhost:{port}");
    let origin = format!("https://{host}");
    let seed = session.http().get(format!("{origin}/seed")).send().await?;
    assert!(seed.cookie_issues().is_empty());
    assert_eq!(seed.text().await?, "ok");
    check(&mut receipts, "/seed", &host, &[]).await;
    let view = format!("{origin}/view");
    assert_eq!(session.to_browser(&view).await?.copied, 1);
    assert_eq!(session.page().navigate(&view).await?.status, Some(200));
    check(&mut receipts, "/view", &host, &["__Host-session=one"]).await;
    assert_eq!(
        session.page().evaluate::<String>("document.cookie").await?,
        ""
    );
    assert_eq!(
        session
            .page()
            .navigate(format!("https://{other}/other"))
            .await?
            .status,
        Some(200)
    );
    check(&mut receipts, "/other", &other, &[]).await;
    let end = format!("{origin}/done");
    let result = session.to_http(&end).await;
    let expected: &[&str] = if exact {
        let report = result?;
        assert_eq!((report.copied, report.unchanged), (1, 1));
        &["__Host-returned=two", "__Host-session=one"]
    } else {
        assert!(matches!(result, Err(Error::CookieScope(_))));
        &["__Host-session=one"]
    };
    assert_eq!(session.http().get(&end).send().await?.text().await?, "ok");
    check(&mut receipts, "/done", &host, expected).await;
    session.close().await?;
    browser.close().await?;
    assert!(child.child.try_wait().unwrap().is_none());
    child.stop(false).await?;
    service.abort();
    let _ = service.await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires CHROME"]
async fn chrome_real_tls_handoff() -> Result<()> {
    tls_flow(Engine::Chrome, "CHROME", false).await
}

#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn obscura_real_tls_handoff() -> Result<()> {
    tls_flow(Engine::Obscura, "OBSCURA", false).await
}

#[tokio::test]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_real_tls_handoff() -> Result<()> {
    tls_flow(Engine::Obscura, "OBSCURA_PATCHED", true).await
}
