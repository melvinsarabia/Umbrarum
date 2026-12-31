//! Counter-checked, loopback-only server, started separately from the controller.

use super::{Commands, document, emit, payload};
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{Html, IntoResponse, Response},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::net::TcpListener;

#[derive(Default)]
struct Totals {
    progress: Mutex<Vec<u8>>,
    rejected: AtomicUsize,
}

impl Totals {
    fn stats(&self) -> Value {
        let progress = self.progress.lock().unwrap();
        let accepted: [usize; 4] =
            std::array::from_fn(|i| progress.iter().filter(|&&n| usize::from(n) > i).count());
        json!({"phase":"stats","accepted":accepted,"tickets":progress.len(),
            "rejected":self.rejected.load(Ordering::SeqCst)})
    }

    fn advance(&self, id: usize, stage: u8) -> bool {
        // Accept out-of-order arrivals across flows, never within a flow.
        // The largest run permits a cold flow and two warm rounds of 16.
        if !(1..=1_000_033).contains(&id) {
            return false;
        }
        let mut progress = self.progress.lock().unwrap();
        if id > progress.len() {
            progress.resize(id, 0);
        }
        if progress[id - 1] != stage {
            return false;
        }
        progress[id - 1] += 1;
        true
    }
    fn reject(&self) -> Response {
        self.rejected.fetch_add(1, Ordering::SeqCst);
        StatusCode::BAD_REQUEST.into_response()
    }
}

async fn route(
    State(totals): State<Arc<Totals>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if uri.path() == "/favicon.ico" {
        return StatusCode::NO_CONTENT.into_response();
    }
    let Some((step, id)) = uri.path().trim_start_matches('/').split_once("/ticket-") else {
        return totals.reject();
    };
    if id.starts_with('0') || id.len() > 12 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return totals.reject();
    }
    let Ok(number) = id.parse::<usize>() else {
        return totals.reject();
    };
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .map(str::trim)
        .collect::<Vec<_>>();
    cookies.sort_unstable();
    let ticket = format!("ticket={id}");
    let returned = format!("returned={id}");
    let session = cookies == [&ticket];
    let (index, mut response, cookie) = match (method, step) {
        (Method::GET, "seed") if cookies.is_empty() => {
            (0, Html(document(id)).into_response(), Some(ticket))
        }
        (Method::GET, "view") if session => (1, Html(document(id)).into_response(), None),
        (Method::POST, "data") if session && body.as_ref() == id.as_bytes() => {
            (2, payload(id).into_response(), Some(returned))
        }
        (Method::GET, "done") if cookies == [&returned, &ticket] => {
            (3, format!("checked:{id}").into_response(), None)
        }
        _ => return totals.reject(),
    };
    if let Some(pair) = cookie {
        response.headers_mut().insert(
            header::SET_COOKIE,
            format!("{pair}; Path=/; HttpOnly; SameSite=Lax")
                .parse()
                .unwrap(),
        );
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    if !totals.advance(number, index) {
        return totals.reject();
    }
    response
}

pub async fn run(mut commands: Commands) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let totals = Arc::new(Totals::default());
    let app = Router::new().fallback(route).with_state(totals.clone());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    emit(json!({"phase":"site","origin":origin}));
    while let Ok(Some(cmd)) = commands.next_line().await {
        match cmd.as_str() {
            "stats" => emit(totals.stats()),
            "exit" => break,
            _ => panic!("unknown fixture command"),
        }
    }
    task.abort();
}
