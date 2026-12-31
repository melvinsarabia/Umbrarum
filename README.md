<p align="center">
  <img src="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/umbrarum.png" width="154" height="154" alt="Umbrarum eclipse casting two shadows">
</p>

<h1 align="center">Umbrarum</h1>

<p align="center">
  <strong>Async HTTP requests and browser automation in Rust</strong><br>
  Share a connection pool. Isolate each session. Choose when cookies cross the boundary.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#cookie-handoff">Cookie handoff</a> ·
  <a href="#browser-engines">Browser engines</a> ·
  <a href="#network-capture">Network capture</a> ·
  <a href="https://github.com/melvinsarabia/Umbrarum/blob/main/docs/PERFORMANCE.md">Benchmarks</a>
</p>

<p align="center"><samp>Rust 1.88+ &nbsp;·&nbsp; Tokio &nbsp;·&nbsp; Windows and Linux &nbsp;·&nbsp; MIT or Apache-2.0</samp></p>

---

An HTTP response sets a cookie. A page reads it, runs JavaScript and receives a
second cookie. Your next HTTP request needs both. Umbrarum lets you make those
two transfers explicitly, inspect what changed and keep other sessions isolated.

Use either transport on its own, or combine them in a single workflow.

| Mode | Start with | What you get |
| --- | --- | --- |
| [HTTP](#http-requests) | `Client::new()?.session()` | An independent cookie jar, pooled connections, redirects and streaming bodies |
| [Browser](#browser-automation) | `Browser::builder()` | Isolated contexts, tabs, DOM actions and network events over CDP |
| [Hybrid](#cookie-handoff) | `HybridSession::new(&client, &browser)` | An HTTP session, a browser context, a tab and a shared history of cookie changes |

## Quick start

The examples start their own loopback servers. The first one needs only Rust
and Cargo. It reads the start of a response, drops the stream, then sends a JSON
POST and checks the bytes received by the server.

```sh
git clone https://github.com/melvinsarabia/Umbrarum.git
cd Umbrarum
cargo run --locked --no-default-features --features http --example http
```

For the browser examples, point `OBSCURA` or `CHROME` at a trusted executable.
Umbrarum does not download a browser. Use the command for your shell and adjust
the path to match your installation.

```sh
# Linux
export OBSCURA="/path/to/obscura"
export CHROME="/path/to/google-chrome"
```

```powershell
# Windows PowerShell
$env:OBSCURA = 'C:\path\to\obscura.exe'
$env:CHROME = 'C:\Program Files\Google\Chrome\Application\chrome.exe'
```

Choose the engine you configured. Replace `obscura` with `chrome` in either command.

```sh
cargo run --locked --no-default-features --features browser --example browser -- obscura
cargo run --locked --example hybrid -- obscura
```

The [browser example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/browser.rs) checks eight rows
after three scrolls and verifies the corresponding POST responses. The
[hybrid example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/hybrid.rs) runs two sessions
concurrently against the same origin. Each session must get its own cookie
value back from the server.

```text
Verified two isolated handoffs, captured responses and early stream exits
```

### Add Umbrarum to your project

Use the Git dependency below, or replace `git` and `branch` with
`path = "../Umbrarum"` for a neighboring checkout.

```toml
[dependencies]
umbrarum = { git = "https://github.com/melvinsarabia/Umbrarum.git", branch = "main" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Both transports are enabled by default. For one transport, add
`default-features = false, features = ["http"]` or
`default-features = false, features = ["browser"]` to the dependency.
Commit your application's lockfile to keep the chosen Git revision reproducible.

## Cookie handoff

Each handoff takes a **destination URL**. This matters when a cookie is scoped
to a path. A cookie with `Path=/scoped` belongs on `/scoped/check` even if the
page that caused the browser to receive it lives at `/catalog`.

| Step | Call | Effect |
| --- | --- | --- |
| 1 | `session.http().get(seed).send()` | Receive cookies in the HTTP jar |
| 2 | `session.to_browser(catalog)` | Copy eligible changes into the context. The tab stays on its current page |
| 3 | `session.page().navigate(catalog)` | Load the document and let the page perform its work |
| 4 | `session.to_http(check)` | Import eligible browser changes back into the jar |
| 5 | `session.http().get(check).send()` | Make the final request with the reconciled cookies |

This function uses the routes from the [local fixture](https://github.com/melvinsarabia/Umbrarum/blob/main/tests/support/mod.rs).
The browser fetch completes before the return transfer, so the server has
already set `view=from-page` for `/scoped`. The original `sid` cookie is
`HttpOnly` and stays invisible to page scripts.

```rust,no_run
use umbrarum::{Browser, Client, Error, HybridSession, Result};

async fn round_trip(client: &Client, browser: &Browser, origin: &str) -> Result<String> {
    let session = HybridSession::new(client, browser).await?;
    let result = async {
        let http = session.http();
        let page = session.page();
        let catalog = format!("{origin}/catalog");
        let check = format!("{origin}/scoped/check");

        let seed = http.get(format!("{origin}/seed/a")).send().await?;
        if !seed.status().is_success() || !seed.cookie_issues().is_empty() {
            return Err(Error::Unexpected("seed response"));
        }
        drop(seed);

        let sent = session.to_browser(&catalog).await?;
        if page.navigate(&catalog).await?.status != Some(200) {
            return Err(Error::Unexpected("catalog response"));
        }
        page.evaluate::<String>("fetch('/set-view').then(r => r.text())").await?;

        let received = session.to_http(&check).await?;
        println!("Sent {} cookies, received {}", sent.copied, received.copied);
        http.get(&check).send().await?.text().await
    }.await;

    session.close().await?;
    result
}
```

Already have an HTTP session? `HybridSession::from_http(http, &browser)` keeps
its jar and creates a fresh browser context. Clones of that HTTP session still
share the jar.

- **What moves** · Cookies eligible for the destination. Headers, bearer
  tokens, local storage and proxy settings stay with their original transport.
- **What changed** · Inspect `copied`, `deleted`, `unchanged`, `preserved` and
  `excluded` on the transfer report. A destination-only change is preserved.
  Divergent edits to the same cookie return `Error::CookieConflict`.
- **When to transfer** · Pause competing cookie writes. Browser storage has
  no atomic compare-and-swap operation. Use `transfer` with an explicit site
  context and method when direct GET semantics are inappropriate.

## HTTP requests

Reuse a `Client` for requests with compatible proxy and trust settings.
Call `client.session()` for each independent cookie jar. Cloning a session
shares the existing jar and cancellation state.

```rust,no_run
use umbrarum::{Bytes, HttpSession, Result, StatusCode};

async fn first_chunk(session: &HttpSession, url: &str) -> Result<(StatusCode, Option<Bytes>)> {
    let mut response = session.get(url)
        .query(&[("format", "json")])
        .byte_limit(4 * 1024 * 1024)
        .send()
        .await?;

    let status = response.status();
    let first = response.chunk().await?;
    Ok((status, first))
}
```

The byte limit applies to decoded data. A chunk can end anywhere in a document.
For a complete response, call `bytes()`, `text()` or `json()` before consuming
chunks. After a partial read these methods collect the unread remainder.

HTTP error statuses remain inspectable. Check `status()`, `retry_after()` and
`cookie_issues()` before deciding what to do. The [HTTP example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/http.rs)
also demonstrates a JSON POST and early stream cleanup.

## Browser engines

Umbrarum talks to [Obscura](https://github.com/h4ckf0r0day/obscura) and
Chrome over the Chrome DevTools Protocol (CDP). Configure trusted executables,
declare the capabilities your workflow needs, then inspect the selection.

```rust
use umbrarum::{Browser, Capability, Engine, Result};

fn main() -> Result<()> {
    let plan = Browser::builder()
        .executable(Engine::Obscura, "obscura")
        .executable(Engine::Chrome, "chrome")
        .require(Capability::ExactCookieScope)
        .require(Capability::PostData);

    assert_eq!(plan.select()?.engine, Engine::Chrome);
    Ok(())
}
```

`select()` performs no I/O. `plan.connect().await?` launches the selected
engine or attaches to a configured loopback endpoint. When both stock engines
qualify, Obscura is preferred. A pinned engine must meet every requirement.
A failed launch, denied request or lost connection never triggers a switch.

| Capability | Obscura 0.3.0 | Obscura + extension | Chrome 159 |
| --- | --- | --- | --- |
| Isolated contexts, tabs, CSS actions and navigation | Yes | Yes | Yes |
| Exact cookie scope | Restricted | Yes | Yes |
| Passive scripted fetch headers | Unavailable | Application headers | CDP headers |
| Passive POST data and early fetch events | Unavailable | Yes | Yes |
| Intermediate document redirects | Unavailable | Yes | Yes |
| XPath | Nested HTML tags | Nested HTML tags | Native |
| Time zone override and synchronous XHR | Unavailable | Unavailable | Yes |

**Cookie scope matters.** Stock Obscura omits information needed to distinguish
some host-only, domain and partitioned cookies. Umbrarum rejects ambiguous
transfers. A new non-Secure, host-only cookie on an IP literal can be imported.
Require `ExactCookieScope` for new DNS-host or Secure browser cookies.
Partitioned cookies never enter the HTTP jar.

The optional [Obscura extension](https://github.com/melvinsarabia/Umbrarum/tree/main/integrations/obscura-0.3.0)
is a separate, opt-in source patch. The integration was built on Linux and
also tested from a Windows client. See the [engine matrix](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ENGINES.md)
for protocol limits, attachment requirements and version-specific behavior.

## Browser automation

Open a context for each independent session. Tabs within that context share
browser state. This example fills the local catalog's search field and reads
the result after clicking **Show**.

```rust,no_run
use umbrarum::{Browser, Error, Result};

async fn search(browser: &Browser, url: &str, term: &str) -> Result<String> {
    let context = browser.new_context().await?;
    let result = async {
        let page = context.new_page().await?;
        if page.navigate(url).await?.status != Some(200) {
            return Err(Error::Unexpected("catalog status"));
        }
        page.locator("#term").fill(term).await?;
        page.locator("#apply").click().await?;
        page.locator("#result").text().await
    }.await;
    context.close().await?;
    result
}
```

Locators resolve against the current document. For asynchronous rendering,
wait for a condition with `wait_for`. Keep its predicate free of side effects.
Pass dynamic values through `evaluate_with` and keep the script itself trusted.

## Network capture

**Subscribe before triggering the request.** A successful page action alone
cannot tell you whether a listener saw every response. This example expects
one POST after a scroll and checks the final report as well as the body.

```rust,no_run
use umbrarum::{Capture, Error, Method, Page, Result};

async fn next_batch(page: &Page) -> Result<usize> {
    let capture = Capture::default()
        .method(Method::POST)
        .url_contains("/batch?")
        .expected(1)
        .capacity(4)
        .body_limit(64 * 1024)
        .retained_bytes(256 * 1024);

    let mut listener = page.subscribe(capture)?;
    let observed = async {
        page.wheel(100, 100, 500).await?;
        listener.next().await
    }.await;
    let report = listener.stop().await?;
    let exchange = observed?;

    if !report.is_complete() {
        return Err(Error::Unexpected("incomplete batch capture"));
    }
    let body = exchange.body.value().ok_or(Error::Unexpected("missing body"))?;
    Ok(body.len())
}
```

- `capacity` bounds queued exchanges. `body_limit` bounds one decoded body.
  `retained_bytes` covers pending metadata, reserved reads and queued records.
  Budget separately for records your application keeps.
- `stop()` reports unfinished requests, failures and loss, including drops
  caused by a full queue. Inspect `stats` and `remaining`. Without an expected
  count, completeness applies only to events the engine exposed.
- An empty body, an unavailable body and a failed request are distinct
  outcomes. Require POST data or request headers explicitly when essential.
  Passive subscriptions and active resource filters have separate lifetimes.

## Running in a service

| Concern | Recommended practice |
| --- | --- |
| Concurrency | Reuse compatible clients and browsers. Bound simultaneous workflows in your application and create fresh sessions for separate identities. |
| Cancellation | Use a request token for one HTTP operation. Cancelling a page, context or session also affects its descendants. |
| Uncertain writes | Inspect `Error::Uncertain` and verify the effect independently before retrying. A lost acknowledgement can follow a completed operation. |
| Cleanup | Stop listeners and filters, then await `close()` on owned contexts and browsers while Tokio is running. Disconnecting from a borrowed process leaves it running. |
| Diagnostics | Install a `tracing` subscriber for durations, counts and failure classes. Treat headers, URLs, script results and response bodies as potentially sensitive. |

Connect only to trusted browser executables or authorized loopback endpoints.
Keep CDP private. The examples enable private network access for Obscura to
reach the local fixture. That setting also permits other private addresses.

### Tested configurations

The [verification record](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/VERIFICATION.md) covers
Windows 11 x86-64 GNU and Ubuntu 24.04 x86-64 under WSL2, with Rust 1.88 and
1.101. The combined live suites passed 77 applicable cases on Windows and
85 on Linux, including nine Linux extension cases.

The [performance report](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/PERFORMANCE.md) covers
159,616 verified loopback workflows across three datasets. Read the workload
definitions alongside the numbers. Each primary workflow opens an isolated
session, verifies four exchanges and checks a 64 KiB response before closing.
Browser memory can grow even after contexts close. Monitor the browser process
tree separately and shut down owned browsers at safe workflow boundaries.

## Project guide

| Guide | What it covers |
| --- | --- |
| [Architecture](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ARCHITECTURE.md) | Ownership, HTTP policy, cookie reconciliation and memory budgets |
| [Engine matrix](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ENGINES.md) | Profile selection, supported events and body limits |
| [Examples](https://github.com/melvinsarabia/Umbrarum/tree/main/examples) | Standalone HTTP, browser and concurrent hybrid workflows |
| [Benchmarks](https://github.com/melvinsarabia/Umbrarum/tree/main/benchmarks) | Reproduction commands, measurement protocol and validators |
| [Acceptance suite](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ROADMAP.md) | Feature combinations, test prerequisites and release checks |
| [Dependencies](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/DEPENDENCIES.md) | Locked versions and third-party license declarations |

Run the ordinary tests without external browser binaries. The acceptance guide
lists the additional commands for tests that launch real engines.

```sh
cargo test --locked --all-features
cargo doc --locked --all-features --no-deps
```

## License

Original Umbrarum code is available under either the
[MIT License](https://github.com/melvinsarabia/Umbrarum/blob/main/LICENSE-MIT) or the
[Apache License, Version 2.0](https://github.com/melvinsarabia/Umbrarum/blob/main/LICENSE-APACHE), at your option.
See [notices and design influences](https://github.com/melvinsarabia/Umbrarum/blob/main/NOTICE.md) for credits.
Browsers, dependencies and the separate Obscura patch have their own terms.
