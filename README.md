<h1 align="center">
  <img src="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/nightfall.svg" width="104" height="104" alt="">
  <br>
  Umbrarum
</h1>

<p align="center">
  <strong>Async HTTP requests and browser automation&nbsp;in&nbsp;Rust</strong><br>
  Native support for <a href="https://github.com/h4ckf0r0day/obscura">Obscura</a>
</p>

<p align="center">
  <a href="#installation"><img alt="Rust 1.88 or newer" src="https://img.shields.io/badge/Rust-1.88%2B-303d4d?style=flat-square&amp;labelColor=161b22"></a>
  <a href="#browser-engines"><img alt="Tested with Obscura 0.3.0" src="https://img.shields.io/badge/Obscura-0.3.0-303d4d?style=flat-square&amp;labelColor=161b22"></a>
  <a href="#browser-engines"><img alt="Tested with Chrome 159" src="https://img.shields.io/badge/Chrome-159-303d4d?style=flat-square&amp;labelColor=161b22"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick&nbsp;start</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#installation">Install</a> ·
  <a href="#examples">Examples</a> ·
  <a href="#documentation">Docs</a> ·
  <a href="#test-results">Test&nbsp;results</a>
</p>

Stream HTTP responses, interact with web pages and inspect the requests
they make. Use the HTTP client and browser independently or together, with
isolated sessions, [bounded network capture](#network-capture) and
[explicit cookie handoff](#cookie-handoff).

## Benchmarks

These are the best 30-second averages from a Linux loopback test. The
server waited 25 ms per response. Each bar shows verified work per second
on that chart's scale.

<a href="https://github.com/melvinsarabia/Umbrarum/blob/main/docs/STRESS.md">
  <picture>
    <source media="(max-width: 560px)" srcset="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/throughput-narrow.png">
    <img width="864" src="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/throughput.png" alt="Browser averaged 115.4 verified pages per second at 16 tabs. HTTP client averaged 2,463.8 verified requests per second at 64 workers.">
  </picture>
</a>

The browser stalled in a separate one-minute run. The HTTP test used
unencrypted HTTP/1.1. [See the workload, failures and limits](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/STRESS.md).

## Quick start

With **Rust 1.88 or newer**, run the [HTTP example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/http.rs).
It starts a local server, reads the first chunk of a response and verifies
a JSON POST. You can run it without a browser.

```sh
git clone https://github.com/melvinsarabia/Umbrarum.git
cd Umbrarum
cargo run --locked --example http
```

To try [browser automation](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/browser.rs), set `OBSCURA` or
`CHROME` to the absolute path of your browser executable. Umbrarum launches
it with a temporary profile.

<details>
<summary>Set the browser path on Linux or Windows</summary>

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

The examples allow Obscura to reach the local server. This setting also
permits access to other private addresses. Use a trusted executable.

</details>

```sh
cargo run --locked --example browser -- obscura
# or
cargo run --locked --example browser -- chrome
```

The browser fills a form, scrolls three times and checks the resulting rows.

```text
Verified 8 rows and 3 captured responses
```

To open a URL in a fresh, visible Chrome window, run the Rust launcher.

```sh
cargo run --locked --release --bin umbrarum-open -- 'https://example.com/'
```

It checks `CHROME` first, then standard installation paths. Close the tab
or press Ctrl+C to end the session. See the
[launcher guide](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ENGINES.md#open-a-url-in-chrome)
for a browser-only build.

## Installation

Add Umbrarum and Tokio to your project’s `Cargo.toml`. The Git dependency
tracks this repository’s `main` branch.

```toml
[dependencies]
umbrarum = { git = "https://github.com/melvinsarabia/Umbrarum.git", branch = "main" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Both features are enabled by default. To use just one, add the corresponding
options to the `umbrarum` dependency.

| Mode | Cargo options | Entry point |
| --- | --- | --- |
| [HTTP](#http-requests) | `default-features = false, features = ["http"]` | `Client::new()?.session()` |
| [Browser](#browser-automation) | `default-features = false, features = ["browser"]` | `Browser::builder()` |
| [Hybrid](#cookie-handoff) | Default | `HybridSession::new(&client, &browser).await?` |

Keep your application’s `Cargo.lock` to pin the revision. For a local
checkout, replace `git` and `branch` with `path = "../Umbrarum"`.

## Examples

### HTTP requests

Reuse a `Client` to share connections. Call `client.session()` for a fresh
cookie jar. Cloning a session shares its cookies and cancellation state.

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

The limit applies to the decoded response. A chunk can end mid-document.
Use `bytes()`, `text()` or `json()` to read the remainder, or drop the
response to stop early. Read the HTTP version with `version()` and the
status with `status()`. Use `retry_after()` and `cookie_issues()` to inspect the server’s
retry guidance and any rejected cookies.

### Browser automation

Call `browser.new_context().await?` for an isolated context, then
`context.new_page().await?` for a tab. Tabs in the same context share
cookies. This example fills the [local catalog](https://github.com/melvinsarabia/Umbrarum/blob/main/tests/support/catalog.html)
search field and reads the result.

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

Locators resolve against the current document each time you use them.
Wait for asynchronous changes with `wait_for` and a side-effect-free
predicate. Pass values into trusted scripts with `evaluate_with`.

Chrome launches headless by default. To see the page, set `CHROME` as in the
[quick start](#quick-start) and run the [headed Chrome example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/chrome_window.rs)
on a desktop. It reports the window size, viewport and scale, then saves a
PNG of the visible page. Supply a new file path.

```sh
cargo run --locked --no-default-features --features browser --example chrome_window -- viewport.png
```

Use `chrome_headless(false)` and `chrome_window_size(1366, 768)` on the
builder. Pass trusted launch switches with `chrome_arg` or `chrome_args`.
For launched or attached Chrome, `page.window_size().await?` reads the outer
size and `page.set_window_size(1024, 720).await?` returns the size Chrome
reports after resizing. `page.screenshot().await?` returns PNG bytes for
the [visible viewport](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ENGINES.md#chrome-windows-and-screenshots).

### Network capture

Subscribe **before** the action you want to observe. The [browser example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/browser.rs)
matches POST requests triggered by scrolling. You can cap the number of
queued exchanges, the size of each body and the total bytes retained.

<details>
<summary>Capture one response and check the report</summary>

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

Check the report even when the page action succeeds. `report.stats` and
`report.remaining` distinguish drops from unfinished work. Even an HTTP 200
can have an empty body. In that case `body.value()` returns `Some` with
zero bytes. For a missing body it returns `None`. Without `expected`, the
report covers only events the engine exposed.

`retained_bytes` covers pending metadata, reserved reads and queued records.
Budget separately for records you keep. Passive capture never enables
request interception.

</details>

### Cookie handoff

Use a `HybridSession` to start over HTTP, run JavaScript in a page and
continue over HTTP. Pass the **next request’s URL** to `to_browser` or
`to_http` so only matching cookies move.

The [hybrid example](https://github.com/melvinsarabia/Umbrarum/blob/main/examples/hybrid.rs) runs two isolated sessions
concurrently on one client and one browser. Set the browser path as in
the [quick start](#quick-start).

```sh
cargo run --locked --example hybrid -- obscura
# or
cargo run --locked --example hybrid -- chrome
```

<details>
<summary>Follow one session from HTTP to the browser and back</summary>

The [local server](https://github.com/melvinsarabia/Umbrarum/blob/main/tests/support/mod.rs) echoes the cookies it
receives. Only two of the three initial cookies apply to `/catalog`.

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

The page’s fetch sets `view=from-page` with `Path=/scoped`. The final
request to `/scoped/check` carries both `sid=a` and `view=from-page`.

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

## Browser engines

Umbrarum talks directly to Obscura and Chrome over the Chrome DevTools
Protocol (CDP). Supply a trusted executable or attach to a configured
loopback endpoint. With both engines available, Umbrarum prefers Obscura
when it meets your requirements.

| Capability | Obscura 0.3.0 | Obscura + patch | Chrome 159 |
| --- | --- | --- | --- |
| Contexts, tabs, navigation and CSS actions | Yes | Yes | Yes |
| Exact cookie scope | Limited | Yes | Yes |
| Passive fetch headers | Unavailable | Application headers | CDP headers |
| Passive POST data and early fetch events | Unavailable | Yes | Yes |
| Intermediate document redirects | Unavailable | Yes | Yes |
| XPath | Nested HTML tags | Nested HTML tags | Native |
| Per-page time zone and synchronous XHR | Unavailable | Unavailable | Yes |
| Headed launch, window sizing and viewport PNGs | Unavailable | Unavailable | Yes |
| Explicit JavaScript garbage collection | Unavailable | Unavailable | Yes |

Stock Obscura omits some domain and partition information. Umbrarum rejects
ambiguous transfers. Require `ExactCookieScope` when importing new DNS-host
or Secure cookies. The [optional patch](https://github.com/melvinsarabia/Umbrarum/tree/main/integrations/obscura-0.3.0)
is built separately on Linux. See the [engine matrix](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ENGINES.md)
for tested versions, attachment rules and limits.

<details>
<summary>Select an engine by capability before opening a page</summary>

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

`select()` checks configured profiles without launching a process.
`connect().await?` launches or attaches to the selected browser. A pinned
engine must meet every requirement. A failed operation never triggers
a switch to another engine.

</details>

## Documentation

| Guide | What you'll find |
| --- | --- |
| [Examples](https://github.com/melvinsarabia/Umbrarum/tree/main/examples) | Complete HTTP, browser and concurrent hybrid programs |
| [Architecture](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ARCHITECTURE.md) | Connection pools, ownership, cancellation and resource limits |
| [Concurrent load](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/STRESS.md) | Verified page and request rates, latency and the browser follow-up |
| [Session benchmarks](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/PERFORMANCE.md) | Four-request workflows, CPU time and memory |
| [Reproduce the benchmarks](https://github.com/melvinsarabia/Umbrarum/tree/main/benchmarks) | Workload definitions, commands and validation tools |
| [Verification](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/VERIFICATION.md) | Original 1.0.0 qualification on Windows and Linux |
| [Testing guide](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ROADMAP.md) | Feature combinations, fixture setup and real-browser tests |

Build the API reference locally.

```sh
cargo doc --locked --all-features --no-deps
```

<details>
<summary>Running Umbrarum in a service</summary>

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

</details>

## Test results

Run the tests that need no installed browser with the following command.

```sh
cargo test --locked --all-features
```

The [testing guide](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/ROADMAP.md)
covers real browser tests, disposable profiles and the optional extension.
The [original qualification](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/VERIFICATION.md)
records the Windows and Linux checks. On Linux, a forced Chrome shutdown
can leave a temporary socket directory behind.

## License

Use the original Umbrarum code under either the
[MIT License](https://github.com/melvinsarabia/Umbrarum/blob/main/LICENSE-MIT) or the
[Apache License, Version 2.0](https://github.com/melvinsarabia/Umbrarum/blob/main/LICENSE-APACHE).
See [notices and credits](https://github.com/melvinsarabia/Umbrarum/blob/main/NOTICE.md)
and [dependency licenses](https://github.com/melvinsarabia/Umbrarum/blob/main/docs/DEPENDENCIES.md)
for third-party terms. Browsers and the optional patch have separate licenses.
