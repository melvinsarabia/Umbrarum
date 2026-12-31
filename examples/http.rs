//! Stream part of a local response and reuse the session for a JSON POST.
#[path = "../tests/support/mod.rs"]
mod support;

use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use umbrarum::{Client, Result, StatusCode};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let site = support::Site::start().await;
    let session = Client::new()?.session();

    let mut stream = session
        .get(site.url("/stream"))
        .byte_limit(4096)
        .send()
        .await?;
    assert_eq!(stream.status(), StatusCode::OK);
    let first = stream.chunk().await?.expect("fixture has a first chunk");
    assert!(first.starts_with(b"prefix"));
    println!("Read {} bytes before stopping", stream.bytes_read());
    drop(stream);

    let response = session
        .post(site.url("/echo"))
        .query(&[("source", "example")])
        .json(&json!({"rows": [1, 2]}))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let data: Value = response.json().await?;
    assert_eq!(data["method"], "POST");
    assert_eq!(data["query"], "source=example");
    assert_eq!(data["body"], r#"{"rows":[1,2]}"#);
    assert_eq!(site.counts.visits.load(Ordering::SeqCst), 2);
    println!("Verified the method, query and JSON echoed by the server");
    session.close();
    Ok(())
}
