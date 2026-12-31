<h1 align="center">
  <img src="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/nightfall.svg" width="104" height="104" alt="">
  <br>
  Umbrarum
</h1>

<p align="center"><strong>Async HTTP and browser automation in Rust</strong></p>

<p align="center">
  <a href="#installation"><img alt="Rust 1.88 or newer" src="https://img.shields.io/badge/Rust-1.88%2B-303d4d?style=flat-square&amp;labelColor=161b22"></a>
  <a href="#browser-engines"><img alt="Tested with Obscura 0.3.0" src="https://img.shields.io/badge/Obscura-0.3.0-303d4d?style=flat-square&amp;labelColor=161b22"></a>
  <a href="#browser-engines"><img alt="Tested with Chrome 159" src="https://img.shields.io/badge/Chrome-159-303d4d?style=flat-square&amp;labelColor=161b22"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick&nbsp;start</a> ·
  <a href="#installation">Install</a> ·
  <a href="#examples">Examples</a> ·
  <a href="#browser-engines">Engines</a> ·
  <a href="#documentation">Docs</a>
</p>

Start with an HTTP request, let **Obscura** or **Chrome** run the page’s
JavaScript, then continue over HTTP with the updated cookies. Umbrarum’s
[HTTP client](#http-requests) and [browser API](#browser-automation)
also work independently.

## Quick start

Run the [HTTP example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/http.rs)
with Rust 1.88 or newer. It streams a response and checks a JSON POST against
a local server. No browser is required.

```sh
git clone https://github.com/melvinsarabia/Umbrarum.git
cd Umbrarum
cargo run --locked --example http
```

### Cookie handoff

The [hybrid example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/hybrid.rs)
runs two **HTTP → browser → HTTP** round trips concurrently. Both use the
same client and browser. Each `HybridSession` gets its own cookie jar,
browser context and tab.

This test follows one session. The [local server](https://github.com/melvinsarabia/Umbrarum/blob/main/tests/support/mod.rs)
echoes the cookies it receives, so you can check both transfers.

```rust
use umbrarum::{HybridSession, Result};

async fn round_trip(session: &HybridSession, origin: &str) -> Result<String> {
    let catalog = format!("{origin}/catalog");
    let check = format!("{origin}/scoped/check");

    let seed = session.http().get(format!("{origin}/seed/a")).send().await?;
    assert!(seed.status().is_success() && seed.cookie_issues().is_empty());
    drop(seed);

    let sent = session.to_browser(&catalog).await?;
    assert_eq!(sent.copied, 2);

    let page = session.page();
    assert_eq!(page.navigate(&catalog).await?.status, Some(200));
    let seen: String = page
        .evaluate("fetch('/set-view').then(r => r.text())")
        .await?;
    assert!(seen.split("; ").any(|cookie| cookie == "sid=a"));

    let received = session.to_http(&check).await?;
    assert_eq!(received.copied, 1);
    session.http().get(&check).send().await?.text().await
}
```

Pass the **next request’s URL** to each transfer. Only two of the three
initial cookies apply to `/catalog`. The page’s fetch sets one new cookie,
`view=from-page`, with `Path=/scoped`. Transferring to `/scoped/check`
lets the final request carry both `sid=a` and `view=from-page`.

<details>
<summary>Run with Obscura or Chrome on Linux or Windows</summary>

Set one variable to the absolute path of a trusted browser. Umbrarum starts
a temporary profile. The examples enable private network access in Obscura
to reach the local server. That setting also permits other private addresses.

**Linux**

```sh
export OBSCURA="/path/to/obscura"
# or
export CHROME="/path/to/google-chrome"
```

**Windows PowerShell**

```powershell
$env:OBSCURA = 'C:\path\to\obscura.exe'
# or
$env:CHROME = 'C:\Program Files\Google\Chrome\Application\chrome.exe'
```

**Run from the repository root**

```sh
cargo run --locked --example hybrid -- obscura
# or
cargo run --locked --example hybrid -- chrome
```

```text
Verified two isolated handoffs, captured responses and early stream exits
```

</details>

<details>
<summary>Cookie scope, conflicts and transfer reports</summary>

- `to_browser` and `to_http` apply direct GET rules. For a different method or
  initiating site, use `transfer` with a `SiteContext`. No transfer navigates a tab.
- Inspect the report's `copied`, `deleted`, `preserved`, `unchanged` and `excluded`
  counts. Umbrarum preserves edits made only at the destination. Conflicting
  edits return `Error::CookieConflict`. Pause concurrent writes during a transfer.
- To keep an existing cookie jar, call `HybridSession::from_http(http, &browser)`.
  Headers, bearer tokens, local storage and proxy settings stay where they are.
- Partitioned cookies never enter the HTTP jar. For new browser cookies on DNS
  hosts or cookies marked `Secure`, see [browser support](#browser-engines).

</details>

## Installation

Add Umbrarum and Tokio to your project’s `Cargo.toml`.

```toml
[dependencies]
umbrarum = { git = "https://github.com/melvinsarabia/Umbrarum.git", branch = "main" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Both features are enabled by default. To build with just one, add the
corresponding options to the `umbrarum` dependency.

| Mode | Cargo options | Entry point |
| --- | --- | --- |
| [HTTP](#http-requests) | `default-features = false, features = ["http"]` | `Client::new()?.session()` |
| [Browser](#browser-automation) | `default-features = false, features = ["browser"]` | `Browser::builder()` |
| [Hybrid](#cookie-handoff) | Default | `HybridSession::new(&client, &browser).await?` |

Keep your application’s `Cargo.lock` to pin the Git revision. For a local
checkout, replace `git` and `branch` with `path = "../Umbrarum"`.

## Examples

### HTTP requests

A `Client` pools connections across sessions. Call `client.session()` to get a
fresh cookie jar. Cloning an existing session shares its cookies and cancellation.

```rust
use umbrarum::{Bytes, HttpSession, Result, StatusCode};

async fn first_chunk(
    session: &HttpSession,
    url: &str,
) -> Result<(StatusCode, Option<Bytes>)> {
    let mut response = session
        .get(url)
        .query(&[("format", "json")])
        .byte_limit(4 * 1024 * 1024)
        .send()
        .await?;

    let status = response.status();
    let first = response.chunk().await?;
    Ok((status, first))
}
```

The limit counts decoded bytes. A chunk can end mid-document. Use `bytes()`,
`text()` or `json()` to read the remainder, or drop the response to stop early.
HTTP error statuses remain available through `status()`. Inspect `retry_after()`
and `cookie_issues()` before deciding how to proceed.

### Browser automation

Call `browser.new_context().await?` for an isolated session, then
`context.new_page().await?` for each tab. Tabs in a context share cookies.
This function fills the local catalog’s search field and reads the result.

```rust
use umbrarum::{Error, Page, Result};

async fn search(page: &Page, url: &str, term: &str) -> Result<String> {
    if page.navigate(url).await?.status != Some(200) {
        return Err(Error::Unexpected("catalog status"));
    }
    page.locator("#term").fill(term).await?;
    page.locator("#apply").click().await?;
    page.locator("#result").text().await
}
```

Locators resolve against the current document. For asynchronous content, use
`wait_for` with a side-effect-free predicate. Pass dynamic values into trusted
scripts with `evaluate_with`.

The [browser example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/browser.rs)
also verifies eight rows after three scrolls. Set `OBSCURA` or `CHROME` as
shown in the [quick start](#quick-start), then pass `obscura` or `chrome`.

```sh
cargo run --locked --example browser -- obscura
```

### Network capture

Subscribe **before** the action that sends the request. Here, one scroll
triggers a POST. Check the final report even when the page action succeeds.

```rust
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
    }
    .await;
    let report = listener.stop().await?;
    let exchange = observed?;

    if !report.is_complete() {
        return Err(Error::Unexpected("incomplete batch capture"));
    }
    let body = exchange
        .body
        .value()
        .ok_or(Error::Unexpected("missing body"))?;
    Ok(body.len())
}
```

`capacity` limits queued exchanges, `body_limit` limits one decoded body and
`retained_bytes` covers pending metadata, reserved reads and queued records.
Budget separately for records your application keeps.

Check `report.stats` and `report.remaining` for dropped or unfinished work.
An empty response, an unavailable body and a failed request are distinct
outcomes. Without an expected count, the report covers only events the
engine exposed. Passive capture never turns on request interception.

## Browser engines

Umbrarum uses the Chrome DevTools Protocol (CDP) to control
[Obscura](https://github.com/h4ckf0r0day/obscura) and Chrome. Declare the
capabilities your workflow requires before opening a page.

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

`select()` checks the configured profiles without launching a process.
`plan.connect().await?` starts the selected browser or attaches to a configured
loopback endpoint. Umbrarum prefers Obscura when both qualify. A pinned engine
must satisfy every requirement. A failure never triggers an engine switch.

| Capability | Obscura 0.3.0 | Obscura + patch | Chrome 159 |
| --- | --- | --- | --- |
| Contexts, tabs, navigation and CSS actions | Yes | Yes | Yes |
| Exact cookie scope | Limited | Yes | Yes |
| Passive fetch headers | Unavailable | Application headers | CDP headers |
| Passive POST data and early fetch events | Unavailable | Yes | Yes |
| Intermediate document redirects | Unavailable | Yes | Yes |
| XPath | Nested HTML tags | Nested HTML tags | Native |
| Per-page time zone and synchronous XHR | Unavailable | Unavailable | Yes |

Stock Obscura omits some domain and partition information. Umbrarum rejects
ambiguous transfers. Require `ExactCookieScope` when importing new DNS-host
or Secure cookies. The [optional patch](https://github.com/melvinsarabia/Umbrarum/tree/main/integrations/obscura-0.3.0)
is built separately on Linux. See the [engine matrix](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ENGINES.md)
for tested versions, attachment rules and limits.

## Documentation

| Guide | What you'll find |
| --- | --- |
| [Examples](https://github.com/melvinsarabia/Umbrarum/tree/main/examples) | Complete HTTP, browser and concurrent hybrid programs |
| [Architecture](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ARCHITECTURE.md) | Connection pools, ownership, cancellation and resource limits |
| [Benchmarks](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/PERFORMANCE.md) | Throughput, latency, CPU and memory on a local workload |
| [Reproduce the benchmarks](https://github.com/melvinsarabia/Umbrarum/tree/main/benchmarks) | Workload definitions, commands and validation tools |
| [Verification](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/VERIFICATION.md) | Windows 11 GNU and Ubuntu 24.04 under WSL2 |
| [Testing guide](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ROADMAP.md) | Feature combinations, fixture setup and real-browser tests |

Build the API reference locally and run the browser-free test suite.

```sh
cargo doc --locked --all-features --no-deps
cargo test --locked --all-features
```

### Running in a service

- Reuse compatible clients and browsers. Limit concurrent work and create
  a fresh session for each independent identity.
- Cancel a single HTTP request with its token. Cancelling a session also
  cancels its outstanding work.
- Stop listeners and filters, then await `close()` on hybrid sessions,
  owned contexts and browsers before Tokio exits. Closing an attachment
  leaves the host browser running.
- After `Error::Uncertain`, verify the effect before retrying. A lost reply can
  follow a successful write.
- Use a `tracing` subscriber for timings and failure classes. Protect CDP
  endpoints, headers, URLs, response bodies and script results.
- Track browser memory separately from the Rust process. A browser can
  retain memory after its contexts close.

## License

Use the original Umbrarum code under either the
[MIT License](https://github.com/melvinsarabia/Umbrarum/blob/main/LICENSE-MIT) or the
[Apache License, Version 2.0](https://github.com/melvinsarabia/Umbrarum/blob/main/LICENSE-APACHE).
See [notices and credits](https://github.com/melvinsarabia/Umbrarum/blob/main/NOTICE.md)
and [dependency licenses](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/DEPENDENCIES.md)
for third-party terms. Browsers and the optional patch have separate licenses.
