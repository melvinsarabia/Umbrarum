//! Disposable loopback service shared by the contract tests and examples.

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{Html, IntoResponse, Response},
};
use serde_json::json;
use std::{
    io::Write,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle};

#[derive(Default)]
pub struct Counters {
    pub writes: AtomicUsize,
    pub pixels: AtomicUsize,
    pub blocked: AtomicUsize,
    pub batches: AtomicUsize,
    pub visits: AtomicUsize,
    pub held: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}

pub struct Site {
    pub origin: String,
    pub counts: Arc<Counters>,
    task: JoinHandle<()>,
}

impl Site {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let counts = Arc::new(Counters::default());
        let app = Router::new().fallback(route).with_state(counts.clone());
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        Self {
            origin,
            counts,
            task,
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn response(value: impl IntoResponse, cookies: &[&str]) -> Response {
    let mut out = value.into_response();
    for cookie in cookies {
        out.headers_mut()
            .append(header::SET_COOKIE, HeaderValue::from_str(cookie).unwrap());
    }
    out
}

fn redirect(code: u16, to: &str) -> Response {
    let mut r = StatusCode::from_u16(code).unwrap().into_response();
    r.headers_mut()
        .insert(header::LOCATION, HeaderValue::from_str(to).unwrap());
    r
}

async fn route(
    State(counts): State<Arc<Counters>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    data: Bytes,
) -> Response {
    counts.visits.fetch_add(1, Ordering::Relaxed);
    let get = |name: &str| {
        headers
            .get(name)
            .and_then(|s| s.to_str().ok())
            .unwrap_or("")
    };
    let cookies = get("cookie");
    let query = uri.query().unwrap_or("");
    let path = uri.path();
    match path {
        "/catalog" | "/other" => Html(include_str!("catalog.html")).into_response(),
        "/jump" => response(
            redirect(302, "/catalog"),
            &["arrival=yes; HttpOnly; Path=/; SameSite=Lax"],
        ),
        "/hops" => redirect(301, "/jump"),
        "/loop" => redirect(302, "/loop"),
        "/deny" => (StatusCode::FORBIDDEN, "denied").into_response(),
        "/rate" => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "7")],
            Json(json!({"wait":7})),
        )
            .into_response(),
        "/preserve" => redirect(307, "/echo"),
        "/see" => redirect(303, "/echo"),
        "/swap" => redirect(
            302,
            &format!(
                "http://localhost:{}/echo",
                get("host").rsplit(':').next().unwrap()
            ),
        ),
        "/echo" => {
            let repeated = headers
                .get_all("x-item")
                .iter()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            let mut r = Json(json!({
                "method": method.as_str(), "query":query, "port":peer.port(),
                "cookies":cookies, "auth":get("authorization"), "token":get("x-secret"),
                "contentType":get("content-type"), "items":repeated,
                "body":String::from_utf8_lossy(&data),
            }))
            .into_response();
            r.headers_mut()
                .append("x-multi", HeaderValue::from_static("one"));
            r.headers_mut()
                .append("x-multi", HeaderValue::from_static("two"));
            r
        }
        "/seed/a" | "/seed/b" | "/seed/c" => {
            let id = path.rsplit('/').next().unwrap();
            response(
                redirect(302, "/check"),
                &[
                    &format!("sid={id}; Path=/; HttpOnly; SameSite=Lax"),
                    "scope=root; Path=/; SameSite=Lax",
                    "scope=nested; Path=/scoped; SameSite=Lax",
                ],
            )
        }
        "/delete" => response(
            "deleted",
            &["sid=; Max-Age=0; Path=/; HttpOnly; SameSite=Lax"],
        ),
        "/invalid" => response(
            "done",
            &[
                "unsafe=x; Secure",
                "third=x; Partitioned; Secure; SameSite=None",
                "wrong=x; Domain=example.org",
                "expired=x; Expires=Sun, 06 Nov 1994 08:49:37 GMT",
                "strict=one; SameSite=Strict",
                "lax=two; SameSite=Lax",
            ],
        ),
        "/check" | "/scoped/check" | "/scopedX" => cookies.to_owned().into_response(),
        "/set-view" => response(
            cookies.to_owned(),
            &["view=from-page; Path=/scoped; SameSite=Lax"],
        ),
        "/partition" => response(
            "test",
            &[
                "safe=yes; Path=/",
                "part=server; Secure; Path=/; SameSite=None; Partitioned",
            ],
        ),
        "/reset-view" => response("done", &["view=; Max-Age=0; Path=/scoped; SameSite=Lax"]),
        "/xhr" => Json(json!({"value":"café 日本"})).into_response(),
        "/blank" => (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain")], "").into_response(),
        "/blob" => {
            let n = query.parse::<usize>().unwrap_or(0).min(12 * 1024 * 1024);
            let mut bytes = vec![b'a'; n];
            if let Some(last) = bytes.last_mut() {
                *last = b'z';
            }
            ([(header::CONTENT_TYPE, "text/plain")], bytes).into_response()
        }
        "/binary" => vec![0, 255, 128, 32, 1, 2].into_response(),
        "/upload" => {
            if method != Method::POST || get("x-fixture") != "upload" {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let valid = if query == "binary" {
                data.as_ref() == [0, 255, 128, 32, 1, 2]
            } else {
                query.parse::<usize>().ok() == Some(data.len()) && data.iter().all(|&b| b == b'u')
            };
            if !valid {
                return StatusCode::UNPROCESSABLE_ENTITY.into_response();
            }
            counts.writes.fetch_add(1, Ordering::SeqCst);
            data.len().to_string().into_response()
        }
        "/gzip" => {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(&vec![b'p'; 32768]).unwrap();
            (
                [
                    (header::CONTENT_ENCODING, "gzip"),
                    (header::CONTENT_TYPE, "text/plain"),
                ],
                enc.finish().unwrap(),
            )
                .into_response()
        }
        "/stream" => {
            let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(2);
            tokio::spawn(async move {
                if tx.send(Ok(Bytes::from_static(b"prefix"))).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let _ = tx.send(Ok(Bytes::from_static(b"suffix"))).await;
                }
            });
            Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)).into_response()
        }
        "/slow" | "/write" | "/late" => {
            if path == "/write" {
                counts.writes.fetch_add(1, Ordering::SeqCst);
            }
            let ms = if path == "/late" {
                query.parse::<u64>().unwrap_or(10).min(1000)
            } else {
                1000
            };
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Json(json!({"ms":ms,"text":"café 日本"})).into_response()
        }
        "/batch" => {
            let n = query.parse::<u32>().unwrap_or(0);
            let valid = method == Method::POST
                && get("x-fixture") == "list"
                && data.as_ref() == format!("{{\"n\":{n}}}").as_bytes()
                && (1..=3).contains(&n);
            if !valid {
                return StatusCode::BAD_REQUEST.into_response();
            }
            counts.batches.fetch_add(1, Ordering::SeqCst);
            Json(json!({"n":n,"rows":[2*n+1,2*n+2],"ok":true})).into_response()
        }
        "/pixel.gif" => {
            counts.pixels.fetch_add(1, Ordering::SeqCst);
            ([(header::CONTENT_TYPE,"image/gif"),(header::CACHE_CONTROL,"no-store")],
                b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;".as_slice()).into_response()
        }
        "/blocked" => {
            counts.blocked.fetch_add(1, Ordering::SeqCst);
            "allowed".into_response()
        }
        "/held" => {
            counts.held.notify_one();
            if tokio::time::timeout(Duration::from_secs(4), counts.release.notified())
                .await
                .is_ok()
            {
                "released".into_response()
            } else {
                StatusCode::GATEWAY_TIMEOUT.into_response()
            }
        }
        "/favicon.ico" => StatusCode::NO_CONTENT.into_response(),
        _ => (StatusCode::NOT_FOUND, "missing").into_response(),
    }
}
