//! Scripted loopback CDP endpoints exercise failures without a browser binary.
#![cfg(feature = "browser")]

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};
use umbrarum::{Browser, Capture, Engine, Error, Failure, Missing, Result, Terminal};

type Socket = WebSocketStream<TcpStream>;
const MAX_WAIT: Duration = Duration::from_secs(3);

struct Server {
    listener: TcpListener,
    addr: SocketAddr,
}

impl Server {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        Self { listener, addr }
    }
    fn builder(&self) -> umbrarum::BrowserBuilder {
        Browser::builder()
            .endpoint(Engine::Chrome, format!("http://{}", self.addr))
            .bearer("ephemeral")
            .startup_timeout(MAX_WAIT)
            .timeout(MAX_WAIT)
    }
    async fn accept(&self) -> TcpStream {
        timeout(MAX_WAIT, self.listener.accept())
            .await
            .unwrap()
            .unwrap()
            .0
    }
    async fn http(&self, expected: &str) -> TcpStream {
        let mut stream = self.accept().await;
        let mut bytes = Vec::new();
        timeout(MAX_WAIT, async {
            while !bytes.ends_with(b"\r\n\r\n") {
                assert!(bytes.len() < 8192);
                bytes.push(stream.read_u8().await.unwrap());
            }
        })
        .await
        .unwrap();
        let raw = String::from_utf8(bytes).unwrap().to_ascii_lowercase();
        assert!(raw.starts_with(expected));
        assert!(raw.contains("\r\nauthorization: bearer ephemeral\r\n"));
        stream
    }
    async fn discover(&self, addr: SocketAddr) {
        let mut stream = self.http("get /json/version ").await;
        let body=json!({"Browser":"Chrome/159.0.0.0","webSocketDebuggerUrl":format!("ws://{addr}/socket")}).to_string();
        stream
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    }
    async fn socket(&self) -> Socket {
        self.discover(self.addr).await;
        tokio_tungstenite::accept_hdr_async(self.accept().await, |r: &Request, res: Response| {
            assert_eq!(r.headers()["authorization"], "Bearer ephemeral");
            assert_eq!(r.uri().path(), "/socket");
            Ok(res)
        })
        .await
        .unwrap()
    }
}

async fn read(ws: &mut Socket) -> Value {
    let frame = timeout(MAX_WAIT, ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
}
async fn write(ws: &mut Socket, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}
async fn respond(ws: &mut Socket, call: &Value, result: Value) {
    let mut msg = json!({"id":call["id"],"result":result});
    if let Some(id) = call.get("sessionId") {
        msg["sessionId"] = id.clone();
    }
    write(ws, msg).await;
}
async fn exchange(ws: &mut Socket, method: &str, value: Value) {
    let req = read(ws).await;
    assert_eq!(req["method"], method);
    respond(ws, &req, value).await;
}

async fn context(server: &Server) -> Socket {
    let mut ws = server.socket().await;
    exchange(
        &mut ws,
        "Browser.getVersion",
        json!({"product":"Chrome/159.0.0.0"}),
    )
    .await;
    exchange(
        &mut ws,
        "Target.createBrowserContext",
        json!({"browserContextId":"owned"}),
    )
    .await;
    exchange(&mut ws, "Target.createTarget", json!({"targetId":"tab"})).await;
    ws
}
async fn setup_commands(ws: &mut Socket) -> [Value; 3] {
    exchange(ws, "Target.attachToTarget", json!({"sessionId":"primary"})).await;
    let commands = [read(ws).await, read(ws).await, read(ws).await];
    for (command, method) in
        commands
            .iter()
            .zip(["Page.enable", "Runtime.enable", "Network.enable"])
    {
        assert_eq!(command["method"], method);
        assert_eq!(command["sessionId"], "primary");
    }
    commands
}
async fn page(server: &Server) -> Socket {
    let mut ws = context(server).await;
    // Independent domain replies can arrive in any order.
    for command in setup_commands(&mut ws).await.iter().rev() {
        respond(&mut ws, command, json!({})).await;
    }
    ws
}
async fn dispose(ws: &mut Socket) {
    let close = read(ws).await;
    assert_eq!(close["method"], "Target.disposeBrowserContext");
    assert_eq!(close["params"]["browserContextId"], "owned");
    respond(ws, &close, json!({})).await;
}

#[tokio::test]
async fn screenshot_rejects_malformed_images_without_losing_the_page() -> Result<()> {
    let server = Server::new().await;
    let replies = [
        json!({}),
        json!({"data":""}),
        json!({"data":"not base64!"}),
        json!({"data":"bm90IGFuIGltYWdl"}),
        json!({"data":"iVBORw0KGgo="}),
    ];
    let fixture = async {
        let mut ws = page(&server).await;
        for reply in &replies {
            let call = read(&mut ws).await;
            assert_eq!(call["sessionId"], "primary");
            assert_eq!(call["method"], "Page.captureScreenshot");
            assert_eq!(call["params"]["format"], "png");
            assert_eq!(call["params"]["captureBeyondViewport"], false);
            respond(&mut ws, &call, reply.clone()).await;
        }
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let tab = browser.new_context().await?.new_page().await?;
        for _ in &replies {
            assert!(matches!(
                tab.screenshot().await,
                Err(Error::Decode(_) | Error::Unexpected(_))
            ));
        }
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn cancelling_a_pending_screenshot_discards_the_late_reply() -> Result<()> {
    let server = Server::new().await;
    let sent = tokio::sync::Notify::new();
    let cancelled = tokio::sync::Notify::new();
    let fixture = async {
        let mut ws = page(&server).await;
        let call = read(&mut ws).await;
        assert_eq!(call["method"], "Page.captureScreenshot");
        sent.notify_one();
        cancelled.notified().await;
        respond(&mut ws, &call, json!({"data":"late"})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let tab = browser.new_context().await?.new_page().await?;
        let cancel = async {
            sent.notified().await;
            tab.cancellation().cancel();
        };
        let (image, ()) = tokio::join!(tab.screenshot(), cancel);
        assert!(matches!(
            image,
            Err(Error::Cancelled("Page.captureScreenshot"))
        ));
        cancelled.notify_one();
        browser.close().await
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

#[tokio::test]
async fn resize_uses_the_target_window_and_reports_the_size_chrome_applied() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let lookup = read(&mut ws).await;
        assert_eq!(lookup["method"], "Browser.getWindowForTarget");
        assert_eq!(lookup["params"]["targetId"], "tab");
        respond(
            &mut ws,
            &lookup,
            json!({"windowId":19,"bounds":{"width":800,"height":600}}),
        )
        .await;
        let resize = read(&mut ws).await;
        assert_eq!(resize["method"], "Browser.setWindowBounds");
        assert_eq!(resize["params"]["windowId"], 19);
        assert_eq!(resize["params"]["bounds"]["width"], 1366);
        assert_eq!(resize["params"]["bounds"]["height"], 768);
        respond(&mut ws, &resize, json!({})).await;
        exchange(
            &mut ws,
            "Browser.getWindowForTarget",
            json!({"windowId":19,"bounds":{"width":1280,"height":720}}),
        )
        .await;
        exchange(
            &mut ws,
            "Browser.getWindowForTarget",
            json!({"windowId":19,"bounds":{"width":0,"height":720}}),
        )
        .await;
        exchange(
            &mut ws,
            "Browser.getWindowForTarget",
            json!({"bounds":{"width":1024,"height":720}}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let tab = browser.new_context().await?.new_page().await?;
        for (width, height) in [(0, 1), (1, 0), (u32::MAX, 1), (65_536, 65_536)] {
            assert!(matches!(
                tab.set_window_size(width, height).await,
                Err(Error::Invalid(_))
            ));
        }
        let applied = tab.set_window_size(1366, 768).await?;
        assert_eq!((applied.width, applied.height), (1280, 720));
        assert!(matches!(tab.window_size().await, Err(Error::Unexpected(_))));
        assert!(matches!(
            tab.set_window_size(1200, 700).await,
            Err(Error::Unexpected(_))
        ));
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn cancelled_resize_is_uncertain_and_is_not_repeated() -> Result<()> {
    let server = Server::new().await;
    let sent = tokio::sync::Notify::new();
    let fixture = async {
        let mut ws = page(&server).await;
        exchange(
            &mut ws,
            "Browser.getWindowForTarget",
            json!({"windowId":17,"bounds":{"width":800,"height":600}}),
        )
        .await;
        let resize = read(&mut ws).await;
        assert_eq!(resize["method"], "Browser.setWindowBounds");
        sent.notify_one();
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let tab = browser.new_context().await?.new_page().await?;
        let cancel = async {
            sent.notified().await;
            tab.cancellation().cancel();
        };
        let (resized, ()) = tokio::join!(tab.set_window_size(1024, 720), cancel);
        assert!(matches!(
            resized,
            Err(Error::Uncertain {
                operation: "Browser.setWindowBounds",
                ..
            })
        ));
        assert!(matches!(tab.screenshot().await, Err(Error::Cancelled(_))));
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn a_different_window_cannot_confirm_the_resize() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        exchange(
            &mut ws,
            "Browser.getWindowForTarget",
            json!({"windowId":7,"bounds":{"width":800,"height":600}}),
        )
        .await;
        exchange(&mut ws, "Browser.setWindowBounds", json!({})).await;
        exchange(
            &mut ws,
            "Browser.getWindowForTarget",
            json!({"windowId":8,"bounds":{"width":900,"height":700}}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let tab = browser.new_context().await?.new_page().await?;
        assert!(
            tab.set_window_size(900, 700)
                .await
                .unwrap_err()
                .is_uncertain()
        );
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn attachment_cannot_forward_credentials_to_another_port() {
    let server = Server::new().await;
    let other = Server::new().await;
    let (result, _) = tokio::join!(server.builder().connect(), server.discover(other.addr));
    assert!(matches!(result, Err(Error::Unexpected("WebSocket origin"))));
    assert!(
        timeout(Duration::from_millis(50), other.listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn authorized_discovery_does_not_imply_authorized_upgrade() {
    let server = Server::new().await;
    let reject = async {
        server.discover(server.addr).await;
        let mut s = server.http("get /socket ").await;
        s.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    };
    let (result, _) = tokio::join!(server.builder().connect(), reject);
    assert!(matches!(
        result,
        Err(Error::Authentication("WebSocket upgrade"))
    ));
}

#[tokio::test]
async fn discovery_redirect_does_not_send_another_request() {
    let server = Server::new().await;
    let reject = async {
        let mut s = server.http("get /json/version ").await;
        s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await.unwrap();
    };
    let (result, _) = tokio::join!(server.builder().connect(), reject);
    assert!(matches!(result, Err(Error::Unexpected("discovery status"))));
    assert!(
        timeout(Duration::from_millis(50), server.listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn remote_tab_detach_is_sticky_and_distinct_from_cancellation() -> Result<()> {
    let server = Server::new().await;
    let (detach, ready) = tokio::sync::oneshot::channel();
    let fixture = async {
        let mut ws = page(&server).await;
        ready.await.unwrap();
        write(
            &mut ws,
            json!({"method":"Target.detachedFromTarget","params":{"sessionId":"primary"}}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        tab.cancellation().cancel();
        assert!(
            timeout(Duration::from_millis(30), tab.wait_closed())
                .await
                .is_err()
        );
        detach.send(()).unwrap();
        let clone = tab.clone();
        let (a, b) = tokio::join!(tab.wait_closed(), clone.wait_closed());
        a?;
        b?;
        timeout(MAX_WAIT, tab.wait_closed()).await.unwrap()?;
        assert!(
            timeout(Duration::from_millis(30), browser.wait_disconnected())
                .await
                .is_err()
        );
        browser.close().await?;
        timeout(MAX_WAIT, browser.wait_disconnected())
            .await
            .unwrap();
        Ok(())
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

#[tokio::test]
async fn local_page_and_context_close_wake_waiters_without_detach_events() -> Result<()> {
    for scope in ["page", "context", "browser"] {
        let server = Server::new().await;
        let fixture = async {
            let mut ws = page(&server).await;
            if scope == "page" {
                exchange(&mut ws, "Target.closeTarget", json!({"success":true})).await;
            }
            dispose(&mut ws).await;
            if let Some(Ok(frame)) = timeout(MAX_WAIT, ws.next()).await.unwrap() {
                assert!(frame.is_close());
            }
        };
        let client = async {
            let browser = server.builder().connect().await?;
            let context = browser.new_context().await?;
            let tab = context.new_page().await?;
            let close = async {
                match scope {
                    "page" => tab.close().await,
                    "context" => context.close().await,
                    _ => browser.close().await,
                }
            };
            tokio::try_join!(tab.wait_closed(), close)?;
            timeout(MAX_WAIT, tab.wait_closed()).await.unwrap()?;
            browser.close().await
        };
        timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
            .await
            .unwrap()?;
    }
    Ok(())
}

#[tokio::test]
async fn collection_is_explicit_routed_and_never_replayed_after_a_lost_reply() -> Result<()> {
    let server = Server::new().await;
    let (sent, notified) = tokio::sync::oneshot::channel();
    let fixture = async {
        let mut ws = page(&server).await;
        let request = read(&mut ws).await;
        assert_eq!(request["sessionId"], "primary");
        assert_eq!(request["method"], "HeapProfiler.collectGarbage");
        assert_eq!(request["params"], json!({}));
        sent.send(()).unwrap();
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let context = browser.new_context().await?;
        let tab = context.new_page().await?;
        let cancel = async {
            notified.await.unwrap();
            tab.cancellation().cancel();
        };
        let (result, ()) = tokio::join!(tab.collect_garbage(), cancel);
        assert!(result.unwrap_err().is_uncertain());
        browser.close().await
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

#[tokio::test]
async fn refused_target_close_does_not_signal_or_repeat_the_command() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        exchange(&mut ws, "Target.closeTarget", json!({"success":false})).await;
        dispose(&mut ws).await;
        if let Some(Ok(frame)) = timeout(MAX_WAIT, ws.next()).await.unwrap() {
            assert!(frame.is_close());
        }
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let context = browser.new_context().await?;
        let tab = context.new_page().await?;
        for _ in 0..2 {
            assert!(matches!(
                tab.close().await,
                Err(Error::Unexpected("target close"))
            ));
        }
        assert!(
            timeout(Duration::from_millis(30), tab.wait_closed())
                .await
                .is_err()
        );
        context.close().await?;
        tab.wait_closed().await?;
        browser.close().await
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

#[tokio::test]
async fn socket_loss_does_not_confirm_a_target_close() -> Result<()> {
    let server = Server::new().await;
    let (drop_socket, ready) = tokio::sync::oneshot::channel();
    let fixture = async {
        let ws = page(&server).await;
        ready.await.unwrap();
        drop(ws);
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        drop_socket.send(()).unwrap();
        let ((), closed) = tokio::join!(browser.wait_disconnected(), tab.wait_closed());
        assert!(matches!(
            closed,
            Err(Error::Transport {
                kind: Failure::Disconnected,
                ..
            })
        ));
        assert!(matches!(
            tab.wait_closed().await,
            Err(Error::Transport {
                kind: Failure::Disconnected,
                ..
            })
        ));
        assert!(browser.close().await.is_err());
        Ok(())
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

#[tokio::test]
async fn failed_target_attachment_disposes_the_partial_tab() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = context(&server).await;
        let attach = read(&mut ws).await;
        assert_eq!(attach["method"], "Target.attachToTarget");
        write(
            &mut ws,
            json!({"id":attach["id"],"error":{"code":-32300,"message":"secret from endpoint"}}),
        )
        .await;
        let close = read(&mut ws).await;
        assert_eq!(close["method"], "Target.closeTarget");
        assert_eq!(close["params"]["targetId"], "tab");
        respond(&mut ws, &close, json!({"success":true})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let err = ctx.new_page().await.err().unwrap();
        assert!(matches!(err, Error::Protocol { code: -32300, .. }));
        assert!(!format!("{err} {err:?}").contains("secret"));
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn locators_only_poll_when_the_element_is_missing() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        // One command for a ready text read, two for a late node, one
        // each for a missing attribute and an unrecognized action reply.
        for value in [
            json!(["ready"]),
            json!([]),
            json!([null]),
            json!([null]),
            Value::Null,
        ] {
            exchange(
                &mut ws,
                "Runtime.evaluate",
                json!({"result":{"value":value}}),
            )
            .await;
        }
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let context = browser.new_context().await?;
        let tab = context.new_page().await?;
        let node = tab.locator("button");
        assert_eq!(node.text().await?, "ready");
        node.click().await?;
        assert_eq!(node.attribute("absent").await?, None);
        assert!(matches!(node.click().await, Err(Error::Decode(_))));
        context.close().await?;
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn disconnect_after_action_is_uncertain_and_never_replayed() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let req = read(&mut ws).await;
        assert_eq!(req["method"], "Runtime.evaluate");
        assert_eq!(req["sessionId"], "primary");
        drop(ws);
        assert!(
            timeout(Duration::from_millis(150), server.listener.accept())
                .await
                .is_err()
        );
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let capture = tab.subscribe(Capture::default())?;
        let error = tab
            .evaluate::<Value>("incrementCounter()")
            .await
            .unwrap_err();
        assert!(error.is_uncertain());
        assert!(matches!(
            error,
            Error::Uncertain {
                operation: "Runtime.evaluate",
                ..
            }
        ));
        let report = capture.stop().await?;
        assert!(report.interrupted);
        assert!(!report.is_complete());
        assert!(matches!(
            browser.close().await,
            Err(Error::Transport {
                kind: Failure::Disconnected,
                ..
            })
        ));
        Ok(())
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn failed_domain_setup_closes_the_tab_and_ignores_late_replies() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = context(&server).await;
        let [page, runtime, network] = setup_commands(&mut ws).await;
        write(
            &mut ws,
            json!({"id":runtime["id"],"sessionId":"primary","error":{"code":-32001}}),
        )
        .await;
        let close = read(&mut ws).await;
        assert_eq!(close["method"], "Target.closeTarget");
        assert_eq!(close["params"]["targetId"], "tab");
        respond(&mut ws, &network, json!({})).await;
        respond(&mut ws, &page, json!({})).await;
        respond(&mut ws, &close, json!({"success":true})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let context = browser.new_context().await?;
        assert!(matches!(
            context.new_page().await,
            Err(Error::Protocol {
                method: "Runtime.enable",
                code: -32001,
                ..
            })
        ));
        context.close().await?;
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn context_close_during_tab_setup_does_not_deadlock_or_double_close() -> Result<()> {
    let server = Server::new().await;
    let enabling = tokio::sync::Notify::new();
    let fixture = async {
        let mut ws = context(&server).await;
        setup_commands(&mut ws).await;
        enabling.notify_one();
        exchange(&mut ws, "Target.closeTarget", json!({"success":true})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let close = async {
            enabling.notified().await;
            ctx.close().await
        };
        let (opening, closing) = tokio::join!(ctx.new_page(), close);
        assert!(matches!(opening, Err(Error::Cancelled("Page.enable"))));
        closing?;
        browser.close().await
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

async fn events(ws: &mut Socket, session: &str) {
    for (method, p) in [
        (
            "Network.requestWillBeSent",
            json!({"requestId":"1","type":"Fetch","request":{"method":"GET","headers":{},"url":"http://127.0.0.1/body"}}),
        ),
        (
            "Network.responseReceived",
            json!({"requestId":"1","response":{"url":"http://127.0.0.1/body","status":200,"headers":{"content-length":"3"}}}),
        ),
        ("Network.loadingFinished", json!({"requestId":"1"})),
    ] {
        write(ws, json!({"sessionId":session,"method":method,"params":p})).await;
    }
}

#[tokio::test]
async fn excluded_uploads_preserve_redirect_steps_and_invalid_identities_count_as_loss()
-> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let trigger = read(&mut ws).await;
        for (method, params) in [
            (
                "Network.requestWillBeSent",
                json!({"requestId":"bad",
                "request":{"url":"not a URL","method":"POST"}}),
            ),
            (
                "Network.requestWillBeSent",
                json!({"requestId":"a","type":"Fetch",
                "request":{"url":"http://example.test/other","method":"POST",
                    "postData":"x".repeat(8192)}}),
            ),
            (
                "Network.requestWillBeSent",
                json!({"requestId":"a","type":"Fetch",
                "redirectResponse":{"status":307},"request":{"method":"POST",
                    "url":"http://EXAMPLE.test:80/dir/../keep","headers":{"X-Test":"yes"},
                    "postDataEntries":[{"bytes":"AQID"}]}}),
            ),
            (
                "Network.responseReceived",
                json!({"requestId":"a","response":{
                "url":"http://example.test/keep","status":200,"headers":{}}}),
            ),
            ("Network.loadingFinished", json!({"requestId":"a"})),
        ] {
            write(
                &mut ws,
                json!({"sessionId":"primary","method":method,"params":params}),
            )
            .await;
        }
        respond(&mut ws, &trigger, json!({"result":{"value":true}})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let context = browser.new_context().await?;
        let tab = context.new_page().await?;
        let capture = tab.subscribe(
            Capture::default()
                .url_contains("example.test/keep")
                .resource_type("fetch")
                .method(umbrarum::Method::POST)
                .metadata_only()
                .retained_bytes(2048),
        )?;
        assert!(tab.evaluate::<bool>("trigger()").await?);
        let report = capture.stop().await?;
        assert_eq!(report.stats.lost_events, 0);
        assert_eq!(report.stats.lost_records, 1);
        assert_eq!(report.stats.matched, 1);
        assert_eq!(report.stats.recorded, 1);
        assert_eq!(report.stats.incomplete, 0);
        let request = &report.remaining[0].request;
        assert_eq!(request.redirect_step, 1);
        assert_eq!(request.headers.value().unwrap()["x-test"], "yes");
        assert_eq!(request.post_data.value().unwrap().as_ref(), &[1, 2, 3]);
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn routes_by_tab_and_rejects_a_truncated_engine_body() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let action = read(&mut ws).await;
        events(&mut ws, "unrelated").await;
        events(&mut ws, "primary").await;
        // The reply and network result can complete in a different order.
        exchange(
            &mut ws,
            "Network.getResponseBody",
            json!({"body":"ab","base64Encoded":false}),
        )
        .await;
        respond(
            &mut ws,
            &action,
            json!({"result":{"type":"boolean","value":true}}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let mut capture = tab.subscribe(Capture::default().expected(1))?;
        assert!(tab.evaluate::<bool>("trigger()").await?);
        let result = capture.next().await?;
        assert_eq!(result.terminal, Terminal::Finished);
        assert_eq!(result.body.missing(), Some(Missing::Invalid));
        let report = capture.stop().await?;
        assert!(!report.is_complete());
        assert_eq!(report.stats.matched, 1);
        assert_eq!(report.stats.incomplete, 1);
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn malformed_body_reply_preserves_the_exchange_and_later_commands() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let action = read(&mut ws).await;
        events(&mut ws, "primary").await;
        exchange(&mut ws, "Network.getResponseBody", json!([])).await;
        respond(&mut ws, &action, json!({"result":{"value":true}})).await;
        exchange(&mut ws, "Runtime.evaluate", json!({"result":{"value":42}})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let mut sub = tab.subscribe(Capture::default().expected(1))?;
        assert!(tab.evaluate::<bool>("trigger()").await?);
        let record = sub.next().await?;
        assert_eq!(record.response.unwrap().status, 200);
        assert_eq!(record.body.missing(), Some(Missing::Invalid));
        let report = sub.stop().await?;
        assert!(!report.is_complete());
        assert_eq!(report.stats.incomplete, 1);
        assert_eq!(report.stats.lost_records, 0);
        assert_eq!(tab.evaluate::<u8>("6 * 7").await?, 42);
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn malformed_post_reply_is_fallible_and_an_ambiguous_action_is_not_replayed() -> Result<()> {
    let server = Server::new().await;
    let fixture =
        async {
            let mut ws = page(&server).await;
            let action = read(&mut ws).await;
            write(&mut ws, json!({
            "sessionId":"primary","method":"Network.requestWillBeSent",
            "params":{"requestId":"p","request":{"method":"POST","url":"http://127.0.0.1/data"}}
        })).await;
            respond(&mut ws, &action, json!({"result":{"value":true}})).await;
            exchange(&mut ws, "Network.getRequestPostData", json!("wrong shape")).await;
            let action = read(&mut ws).await;
            assert_eq!(action["method"], "Runtime.evaluate");
            write(
                &mut ws,
                json!({"sessionId":"primary","id":action["id"],"error":null,"result":{}}),
            )
            .await;
            dispose(&mut ws).await;
        };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let mut stream = tab.network_events(2, 4096)?;
        assert!(tab.evaluate::<bool>("trigger()").await?);
        let umbrarum::NetworkEvent::Request { request, .. } = stream.next().await? else {
            panic!("expected a request");
        };
        assert!(matches!(
            tab.request_post_data(&request).await,
            Err(Error::Transport {
                kind: Failure::Protocol,
                ..
            })
        ));
        assert!(
            tab.evaluate::<bool>("update()")
                .await
                .unwrap_err()
                .is_uncertain()
        );
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn conflicting_responses_cannot_overwrite_an_earlier_status_silently() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let action = read(&mut ws).await;
        let url = "http://127.0.0.1/ambiguous";
        for (method, params) in [
            (
                "Network.requestWillBeSent",
                json!({"requestId":"1","request":{"url":url,"method":"GET","headers":{}}}),
            ),
            (
                "Network.responseReceived",
                json!({"requestId":"1","response":{"url":url,"status":429,"headers":{}}}),
            ),
            // An actual redirect would have its own requestWillBeSent event.
            (
                "Network.responseReceived",
                json!({"requestId":"1","response":{"url":url,"status":200,"headers":{}}}),
            ),
            ("Network.loadingFinished", json!({"requestId":"1"})),
        ] {
            write(
                &mut ws,
                json!({"sessionId":"primary","method":method,"params":params}),
            )
            .await;
        }
        respond(&mut ws, &action, json!({"result":{"value":true}})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let sub = tab.subscribe(Capture::default().metadata_only().expected(1))?;
        assert!(tab.evaluate::<bool>("trigger()").await?);
        let report = sub.stop().await?;
        assert!(!report.is_complete());
        assert_eq!(report.stats.lost_records, 1);
        assert_eq!(report.stats.matched, 1);
        assert_eq!(report.stats.recorded, 0);
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn pending_read_cutoff_preserves_loss_counters_and_control_traffic() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        let action = read(&mut ws).await;
        events(&mut ws, "primary").await;
        let pending = read(&mut ws).await;
        assert_eq!(pending["method"], "Network.getResponseBody");
        respond(
            &mut ws,
            &action,
            json!({"result":{"type":"boolean","value":true}}),
        )
        .await;
        let next = read(&mut ws).await;
        // An obsolete reply must never be delivered to the new caller.
        respond(
            &mut ws,
            &pending,
            json!({"body":"abc","base64Encoded":false}),
        )
        .await;
        respond(
            &mut ws,
            &next,
            json!({"result":{"type":"number","value":7}}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let capture = tab.subscribe(
            Capture::default()
                .expected(1)
                .drain_timeout(Duration::from_millis(35)),
        )?;
        assert!(tab.evaluate::<bool>("trigger()").await?);
        assert_eq!(capture.stats().pending_reads, 1);
        let report = capture.stop().await?;
        assert!(!report.is_complete());
        assert_eq!(report.stats.unfinished, 1);
        assert_eq!(report.stats.lost_records, 1);
        assert_eq!(report.stats.pending_reads, 0);
        assert_eq!(tab.evaluate::<u32>("next()").await?, 7);
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn protocol_revision_is_checked_before_creating_any_context() {
    for version in [json!(0), json!(2), json!("1"), Value::Null] {
        let server = Server::new().await;
        let client = Browser::builder()
            .endpoint(Engine::Obscura, format!("http://{}", server.addr))
            .bearer("ephemeral")
            .obscura_extension()
            .connect();
        let fixture = async {
            let mut ws = server.socket().await;
            exchange(
                &mut ws,
                "Browser.getVersion",
                json!({"product":"Chrome/159.0.0.0","umbrarumProtocol":version}),
            )
            .await;
            if let Some(Ok(message)) = timeout(MAX_WAIT, ws.next()).await.unwrap() {
                assert!(message.is_close());
            }
        };
        let (result, _) = tokio::join!(client, fixture);
        assert!(matches!(
            result,
            Err(Error::Unsupported("Obscura extension revision 1"))
        ));
    }
}

#[tokio::test]
async fn failed_subframe_cannot_hide_the_top_level_status() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        for method in ["Page.navigate", "Page.reload"] {
            let req = read(&mut ws).await;
            assert_eq!(req["method"], method);
            for (event, params) in [
                (
                    "Network.requestWillBeSent",
                    json!({"requestId":"top","frameId":"root","loaderId":"loader","type":"Document"}),
                ),
                (
                    "Network.responseReceived",
                    json!({"requestId":"top","frameId":"root","loaderId":"loader","type":"Document","response":{"status":201}}),
                ),
                (
                    "Page.frameNavigated",
                    json!({"frame":{"id":"root","loaderId":"loader"}}),
                ),
                (
                    "Network.requestWillBeSent",
                    json!({"requestId":"iframe","frameId":"child","loaderId":"inner","type":"Document"}),
                ),
                (
                    "Network.loadingFailed",
                    json!({"requestId":"iframe","type":"Document","canceled":false}),
                ),
                (
                    "Network.responseReceived",
                    json!({"requestId":"second","frameId":"other","loaderId":"inner2","type":"Document","response":{"status":404}}),
                ),
                ("Page.loadEventFired", json!({})),
            ] {
                write(
                    &mut ws,
                    json!({"sessionId":"primary","method":event,"params":params}),
                )
                .await;
            }
            let result = if method == "Page.navigate" {
                json!({"frameId":"root","loaderId":"loader"})
            } else {
                json!({})
            };
            respond(&mut ws, &req, result).await;
            exchange(
                &mut ws,
                "Runtime.evaluate",
                json!({"result":{"value":"http://127.0.0.1/final"}}),
            )
            .await;
        }
        let request = read(&mut ws).await;
        assert_eq!(request["method"], "Page.reload");
        respond(&mut ws, &request, json!({})).await;
        for (event, params) in [
            (
                "Network.requestWillBeSent",
                json!({"requestId":"broken","frameId":"root","loaderId":"last","type":"Document"}),
            ),
            (
                "Network.loadingFailed",
                json!({"requestId":"broken","type":"Document","canceled":false}),
            ),
        ] {
            write(
                &mut ws,
                json!({"sessionId":"primary","method":event,"params":params}),
            )
            .await;
        }
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        assert_eq!(tab.navigate("http://127.0.0.1/").await?.status, Some(201));
        assert_eq!(tab.reload().await?.status, Some(201));
        assert!(matches!(
            tab.reload().await,
            Err(Error::Transport {
                kind: Failure::Transfer,
                ..
            })
        ));
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn external_detach_cancels_the_page_without_another_action() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = page(&server).await;
        assert_eq!(read(&mut ws).await["method"], "Runtime.evaluate");
        write(
            &mut ws,
            json!({"method":"Target.detachedFromTarget","params":{"sessionId":"primary"}}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let capture = tab.subscribe(Capture::default())?;
        assert!(
            tab.evaluate::<bool>("change()")
                .await
                .unwrap_err()
                .is_uncertain()
        );
        assert!(tab.cancellation().is_cancelled());
        assert!(!ctx.cancellation().is_cancelled());
        assert!(matches!(
            tab.evaluate::<bool>("other()").await,
            Err(Error::Cancelled(_))
        ));
        assert!(tab.network_events(8, 16384).is_err());
        assert!(capture.stop().await?.interrupted);
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn filter_finishes_one_decision_despite_lag_and_cancellation() -> Result<()> {
    let server = Server::new().await;
    let waiting = tokio::sync::Notify::new();
    let cancelled = tokio::sync::Notify::new();
    let fixture = async {
        let mut ws = page(&server).await;
        exchange(&mut ws, "Fetch.enable", json!({})).await;
        write(&mut ws,json!({"sessionId":"primary","method":"Fetch.requestPaused",
            "params":{"requestId":"pause","resourceType":"Fetch","request":{"method":"GET","url":"http://127.0.0.1/control"}}})).await;
        let decision = read(&mut ws).await;
        assert_eq!(decision["method"], "Fetch.continueRequest");
        assert_eq!(decision["params"]["requestId"], "pause");
        waiting.notify_one();
        cancelled.notified().await;
        respond(&mut ws, &decision, json!({})).await;
        exchange(&mut ws, "Fetch.disable", json!({})).await;
        dispose(&mut ws).await;
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let mut slow = tab.interception_events(1, 1)?;
        let guard = tab.filter_resources(&[umbrarum::Resource::Image]).await?;
        waiting.notified().await;
        assert!(matches!(slow.next().await, Err(Error::Lagged { lost: 1 })));
        tab.cancellation().cancel();
        cancelled.notify_one();
        assert!(matches!(
            guard.stop().await,
            Err(Error::Cancelled("resource filter"))
        ));
        browser.close().await
    };
    timeout(MAX_WAIT, async { tokio::join!(client, fixture).0 })
        .await
        .unwrap()
}

#[tokio::test]
async fn failed_context_disposal_is_not_sent_twice() -> Result<()> {
    let server = Server::new().await;
    let fixture = async {
        let mut ws = server.socket().await;
        exchange(
            &mut ws,
            "Browser.getVersion",
            json!({"product":"Chrome/159.0.0.0"}),
        )
        .await;
        exchange(
            &mut ws,
            "Target.createBrowserContext",
            json!({"browserContextId":"owned"}),
        )
        .await;
        let first = read(&mut ws).await;
        assert_eq!(first["method"], "Target.disposeBrowserContext");
        write(
            &mut ws,
            json!({"id":first["id"],"sessionId":"wrong","result":{}}),
        )
        .await;
        if let Some(Ok(message)) = timeout(MAX_WAIT, ws.next()).await.unwrap() {
            assert!(message.is_close());
        }
    };
    let client = async {
        let browser = server.builder().connect().await?;
        let ctx = browser.new_context().await?;
        for _ in 0..2 {
            assert!(ctx.close().await.unwrap_err().is_uncertain());
        }
        browser.close().await
    };
    tokio::join!(client, fixture).0
}

#[tokio::test]
async fn same_wire_ids_on_two_browsers_never_alias() -> Result<()> {
    let first = Server::new().await;
    let second = Server::new().await;
    let sender = async {
        let mut ws = page(&first).await;
        let action = read(&mut ws).await;
        events(&mut ws, "primary").await;
        respond(&mut ws, &action, json!({"result":{"value":true}})).await;
        exchange(
            &mut ws,
            "Network.getRequestPostData",
            json!({"postData":"only from this browser"}),
        )
        .await;
        dispose(&mut ws).await;
    };
    let sibling = async {
        let mut ws = page(&second).await;
        // The first command after setup must be disposal, never a body read.
        dispose(&mut ws).await;
    };
    let client = async {
        let (a, b) = tokio::try_join!(first.builder().connect(), second.builder().connect())?;
        let (ca, cb) = tokio::try_join!(a.new_context(), b.new_context())?;
        let (left, right) = tokio::try_join!(ca.new_page(), cb.new_page())?;
        let mut sub = left.subscribe(Capture::default().metadata_only().expected(1))?;
        assert!(left.evaluate::<bool>("trigger()").await?);
        let record = sub.next().await?;
        assert_eq!(record.request.session, "primary");
        assert_eq!(record.request.target, "tab");
        assert!(matches!(
            right.request_post_data(&record.request).await,
            Err(Error::Invalid(_))
        ));
        assert_eq!(
            left.request_post_data(&record.request).await?,
            "only from this browser"
        );
        assert!(sub.stop().await?.is_complete());
        tokio::try_join!(a.close(), b.close())?;
        Ok(())
    };
    tokio::join!(client, sender, sibling).0
}
