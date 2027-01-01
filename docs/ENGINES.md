# Browser selection and tested behavior

Configure one or both executables, or attach to one local endpoint. Supply
an accurate engine identity and a trusted build. The product reported by a
CDP endpoint can identify itself as Chrome even when the executable is
Obscura. A product string cannot authenticate the engine or its capabilities.

## Qualification matrix

The stock profiles were exercised with Obscura 0.3.0, Google Chrome
159.0.8154.113 on Windows x86-64 and Chrome for Testing 159.0.8154.112 on
Linux x86-64 under WSL2. The optional extension was built against Obscura
0.3.0 on Linux. See the separate integration directory for its exact revision,
build and test instructions. No native Windows extension build is claimed.

| Requirement or action | Obscura | Obscura with extension 1 | Chrome |
| --- | --- | --- | --- |
| Contexts, tabs, navigation and reload with status | Yes | Yes | Yes |
| CSS, form fill, DOM click, wheel, evaluation and waits | Yes | Yes | Yes |
| `NestedXPath` in `Page::xpath_texts` | HTML tag paths | HTML tag paths | Native XPath |
| `TimeZone` verified using page JavaScript | Unsupported | Unsupported | Yes |
| `WindowBounds` to read and resize a window | Unsupported | Unsupported | Yes |
| `Screenshot` to capture the viewport as a PNG | Unsupported | Unsupported | Yes |
| `GarbageCollection` to request JavaScript garbage collection | Unsupported | Unsupported | Yes |
| `SynchronousXhr` in page JavaScript | Unsupported | Unsupported | Yes |
| `ExactCookieScope` | Restricted handoff | Yes, rejects partitioned writes | Yes, rejects partitioned imports |
| `RequestHeaders` on passive scripted fetch | Unsupported | Application headers | CDP request headers |
| `PostData` on passive JSON POST | Unsupported | Bounded | Bounded |
| `EarlyRequestEvents` while a fetch response is withheld | Unsupported | Yes | Yes |
| `RedirectEvents` for intermediate document hops | Unsupported | Yes | Yes |
| Active resource filtering and separate paused-event observation | Yes | Yes | Yes |
| `ResponseBytes(n)` for a single text response | 2 MiB default, configurable to 10 MiB | Same | 10 MiB |

These results describe the tested paths. They do not promise that every
resource will be observable, that a stored body survives eviction or that
arbitrary Chrome protocol commands work. Requalify changed builds, flags
and hosting environments using the [test plan](ROADMAP.md).

## Decide before launch

1. Configure allowed executables with `executable` or set one `endpoint`.
   For ownership and process isolation, use an absolute path. A pin requires
   that specific engine. A bearer set on an owned Chrome launch is unsupported.
2. Add every mandatory requirement with `require`. Call `select` to inspect
   the plan without connecting. With both choices, the first preference is
   Obscura if its configured profile qualifies. Incompatible pins or missing
   capabilities fail before any page action.
3. Call `connect` once. It checks readiness, discovery, the WebSocket upgrade,
   `Browser.getVersion` and any required extension marker. It never switches
   to a different engine on failure. Inspect `Browser::selection` for the actual
   profile. `Engine::supports` describes only the stock reference profile.
4. Check outcomes even when the operation was acknowledged. For example,
   `set_timezone` checks the identifier actually reported in JavaScript.
   A time zone alias may be canonicalized to a different name.

Configure `obscura_body_limit(n)` to change the response cache of an **owned**
Obscura process. The entry count is limited to the smaller of 128 and
256 MiB divided by the entry size. This is an engine-side retention setting.
Set `Capture::body_limit`, `retained_bytes` and the expected number of
simultaneous reads separately. Larger buffers can multiply the memory used
by concurrent pages and listeners. Chrome is asked for 100 MiB total, 10 MiB
per resource and 1 MiB of inline request data on each newly attached target.
One byte over a qualified limit must be handled as missing or unsupported.

## Open a URL in Chrome

From the repository root, pass one absolute HTTP or HTTPS URL without
credentials. The browser feature is sufficient.

```sh
cargo run --locked --release --no-default-features --features browser --bin umbrarum-open -- 'https://example.com/'
```

The launcher opens a single tab in a fresh profile and prints the HTTP
status when available. Close the tab or press Ctrl+C to end the session.
A denial remains visible. The launcher sends no second navigation.
Closing a tab during navigation can interrupt a transfer. On a load error
the launcher waits up to two seconds for Chrome to confirm the close.
If confirmation never arrives it reports the original error and exits.
Avoid secrets in arguments because other programs can read the command line.

`Browser::builder().discover_chrome()?` uses a Chrome executable you
already supplied. Otherwise it checks `CHROME` before the standard Google
Chrome installation directories on Windows, Linux and macOS. Set `CHROME`
to a trusted absolute executable path. An invalid override returns an error.
Discovery never searches the current directory or downloads a browser.
It leaves engine selection to the builder. Use `pin(Engine::Chrome)` when
you supply both engines and need Chrome.

## Chrome windows and screenshots

Chrome launches headless by default. Use `chrome_headless(false)` to open a
visible window on a graphical desktop. A failed launch returns an error.
Umbrarum never changes the launch mode or engine to recover.

By default Chrome opens an initial blank tab. Set `chrome_startup_window(false)`
to let the first `Context::new_page` open the window. Chrome can exit when
you close the last tab. This option never closes an existing window.

`chrome_headless`, `chrome_startup_window`, `chrome_window_size` and nonempty `chrome_args` require
an owned Chrome process. They select Chrome when both engines are available.
A conflicting Obscura pin or an attached endpoint fails during `select`.
For an existing Chrome endpoint, use the page methods below.

Pass each trusted switch as one argument, such as `chrome_arg("--lang=en-US")`.
Use `chrome_args` for several switches. The combined limit is 64 switches
and 8,192 UTF-8 bytes. The launcher reserves the temporary profile, loopback
debugging endpoint, startup page, window size and headless mode. Use the
dedicated methods for size and mode. Chrome can ignore unknown switches.
Custom arguments can change network routing and security for **all** contexts
in the process. Keep credentials and untrusted input out of the command line.

`chrome_window_size(width, height)` requests initial outer dimensions in
device-independent pixels. Chrome and the desktop can constrain the size.
New tabs can share a window. Check the dimensions of the window containing
your page before relying on a particular layout.

| What to check | How to check it |
| --- | --- |
| Actual outer window | `page.window_size().await?` |
| Outer size just after a resize | `page.set_window_size(1024, 720).await?` |
| Page viewport in CSS pixels | `page.evaluate::<[u32; 2]>("[innerWidth, innerHeight]").await?` |
| Device scale | `page.evaluate::<f64>("devicePixelRatio").await?` |
| Visible page pixels | `page.screenshot().await?` |

Resizing affects every tab in that window. A hidden tab can keep its old
JavaScript dimensions until it becomes visible. Use `window_size()` for
the native bounds. If an action needs a particular layout, make the tab
visible and wait for the required viewport before capturing an image.
The PNG excludes the browser frame and offscreen content. The caller owns
the returned bytes. Protect screenshots as you would other page data.
The [desktop example](../examples/chrome_window.rs) uses a fresh profile
and a local page.

## Long-lived tabs

Open a separate context for each identity. Pages in the same context share
browser storage. When a workflow ends, await `page.close()` or
`context.close()` to release its resources. To keep the context and start
with a fresh document and navigation history, create a new page in that
context. Page listeners and filters belong to the original page.

If a measured workload retains memory across many navigations, Chrome
supports an explicit `page.collect_garbage().await?` between batches.
Require `Capability::GarbageCollection` before connecting if your workflow
depends on it. This asks the renderer to collect unreachable JavaScript
objects. The page stays open. Other work in that renderer can pause.
Chrome can retain memory after collection, so measure memory and tail
latency together. Umbrarum never triggers collection automatically.

Use [page and browser lifecycle signals](ARCHITECTURE.md#owned-processes)
to tell a detached session from a lost connection. See the
[minute-long browser run](STRESS.md#what-happened-after-30-seconds) for
an example of why short tests need a longer follow-up.

## How the profiles differ

**Cookies.** Stock Obscura exports a domain without the marker needed to
distinguish host-only from domain cookies. It also omits partition metadata.
Umbrarum refuses ambiguous domain exports and new or changed DNS-host or
Secure cookies on import. A non-Secure host-only cookie on an IP literal
can be imported. A standards-conforming partitioned cookie
[requires Secure](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Set-Cookie#partitioned).
Secure candidates are excluded on plain HTTP and ambiguous eligible imports
fail before any HTTP mutation. A transfer involving a possible parent-domain
cookie can also fail. The library never widens scope based on a guess.

The optional profile requires explicit opt-in plus revision 1 in the
handshake. It retains the host-only marker and rejects partitioned inputs.
A context that saw a rejected partitioned write cannot be synchronized.
Start a new isolated context. Obscura has one storage slot per name, domain
and path. A collision between host-only and domain variants is rejected.
Chrome supplies domain and partition metadata. Matching partitioned
cookies are also rejected there. No profile maps a partitioned cookie
into a plain HTTP header.

**Events.** On stock Obscura, a successful request event can arrive only
after the response. Intermediate document redirect hops can be absent.
Neither the custom request header nor the JSON body was available on the
tested passive fetch path. An active interception exposed the custom header.
Enabling interception changes the page's network behavior. Umbrarum never
enables it implicitly to repair a passive capture.

The extension adds early scripted fetch events, bounded request history
and main-document redirect metadata. A later POST lookup uses the engine's
current request ID and can fail after eviction. Prefer the inline bytes
for binary requests and redirect chains. An application-level header
snapshot may differ from headers added or changed by the transport.

**DOM.** Each locator resolves against the current document. Fill sets the
element value, dispatches bubbling input and change events and checks the
retained value. Click invokes the DOM method. These methods do not guarantee
native pointer hit testing or trusted keyboard events. On Obscura the XPath
helper accepts only expressions beginning with `//` and lowercase HTML tag
steps separated by `/` or `//`. For example, `//main/ul/li` is translated
to CSS. Predicates and unsupported forms return an error. Native page XPath,
popup capture, graphics fidelity and file downloads are outside this contract.

**Time zones and synchronous requests.** In this version of Obscura the
time zone is a process setting. Changing it cannot implement an independent
override for each page. Its XMLHttpRequest implementation uses asynchronous
fetch even when the caller requests synchronous behavior. The extension
leaves both paths unchanged. Require `TimeZone` or `SynchronousXhr` before
connecting when the application depends on either property.

## Local control endpoints

Owned Chrome uses a fresh user-data directory and an ephemeral loopback
debugging port. Owned Obscura uses a private temporary home, readiness file
and bearer credential. It receives a random credential by default. The
private-network option is off unless explicitly requested. Turning it on
for a loopback fixture also permits other private addresses in that process.

For an existing server use `endpoint(engine, origin)`. The origin must be an
HTTP loopback IP literal with no user information, non-root path, query or
fragment. Discovery reads `/json/version` without redirects or environment
proxies. Only a WebSocket on the same IP and port is accepted. A configured
bearer accompanies both discovery and upgrade. It is separate from page
traffic. Protect even loopback ports from untrusted local clients.

Closing an attachment disposes only contexts created by that connection and
disconnects. Existing targets and the borrowed process remain available.
Closing an owned browser also stops its process group or Windows job and
removes its temporary profile. Wait for the returned result and record any
cleanup errors. Keep application and engine output out of public logs.
