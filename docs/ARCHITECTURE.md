# Using Umbrarum in a service

The package exposes concrete Rust types over Tokio. Enable `http` to build
requests, `browser` for browser automation, or both for explicit cookie
transfers. The two transports work independently. The browser feature uses
an HTTP client internally for DevTools discovery. No browser engine links
into the library.

## Ownership and concurrency

| Create once per | Handle | Cloning and lifetime |
| --- | --- | --- |
| Compatible trust and route configuration | `Client` | Clones share connections. Drop the last client and session to release the pool. |
| HTTP identity | `HttpSession` | Clones share cookies and cancellation. `Client::session` creates a fresh identity. |
| Browser process or attachment | `Browser` | Clones use one control connection. Await `close` on the owner to finish shutdown. |
| Browser identity | `Context` | Pages in a context share its browser state. Closing a context cancels its pages. |
| Tab | `Page` | Clones and locators address the same target. Navigation operations on a tab are serialized. |
| Paired workflow | `HybridSession` | Includes an HTTP session, a new context, a page and a private synchronization history. |
| Observation | `Subscription`, `EventStream` | Each has its own filters and/or queue. Stop a subscription for final counts. |
| Active filter | `ResourceFilter` | One per page. Await `stop` to confirm removal and obtain the decision counts. |

Open separate sessions or contexts for independent identities. Share clients
only where proxy, trust and connection-bound authentication policies agree.
A browser context isolates state inside an engine. It cannot contain a
compromised process. Run untrusted content with suitable OS and network
isolation. Keep the engine sandbox enabled.

Use one coordinating task per mutable page workflow. The library can route
commands concurrently. It cannot infer an intended order between competing
clicks, navigation, cookie writes or page JavaScript. Use a semaphore in the
application to limit simultaneous high-level jobs when demand is unbounded.

### Owned processes

An owned browser gets a new temporary directory and a dedicated Linux
process group or Windows job. On shutdown, Chrome gets an opportunity to
exit cleanly. If workers remain after the launcher exits, the owner also
terminates them. Linux keeps the leader unreaped until the final group
signal. Windows can need a short interval to unlock profile files after a
job exits. Profile removal allows up to 500 ms for transient Windows locks.
An unresolved shutdown or cleanup error is returned by `Browser::close`.

Keep the runtime alive until close finishes. An abrupt controller exit
or machine restart can leave a profile on disk. Set a private temporary
directory for the controller if the environment needs an independent
retention policy. Verify ownership and process exit before deleting
anything left by a terminated job.

Do not have another component reap children owned by Umbrarum. In a Linux
container, run an init process that reaps adopted children. Descendants
that deliberately escape a process group require OS containment. When
attaching to a browser, the application that launched it remains responsible
for its process and profile. Umbrarum disposes its own contexts only.

`Page::wait_closed` waits for a DevTools session to detach or for the engine
to acknowledge closure of the page or its context. A previous close also
satisfies the wait. Cancelling an operation does not confirm closure.
Detaching a session can leave the tab alive.

`Browser::wait_disconnected` observes the control connection. If that
connection ends first, `Page::wait_closed` returns a disconnection error.
Dropping either wait leaves the browser alone. Always await `Browser::close`
to finish cleanup, even after a disconnect.

## HTTP

The default connection timeout is 10 seconds. A 30-second total deadline
covers the redirect chain, headers and subsequent body reads. Each origin
can keep eight idle connections for 90 seconds. The client verifies TLS with
WebPKI roots, even when another dependency enables a different TLS backend
or system roots on the same version of reqwest. Add private roots explicitly
on a separate client. Each PEM input must contain at least one certificate.
The default route is direct, independent of environment proxy settings. A configured
proxy applies to all HTTP requests from that client. It has no effect on
browser routing.

`Request::send` returns statuses including 403, 404 and 429 as data.
`Response::version` reports the HTTP version of the final response. You can
still read it after the last chunk. It does not identify the TLS version.
`Response::retry_after` parses seconds and HTTP dates. The library never
schedules a retry. Bodyless GET and HEAD requests can follow 301, 302, 307
and 308 responses. A 303 discards the payload and uses GET, preserving HEAD.
Other writes return their redirect to the caller. Cross-origin redirects
clear caller-supplied headers. HTTPS to HTTP downgrades are returned without
following. The default maximum is ten redirects. Use `redirect_limit(0)` to
inspect the first response.

Read decoded data with `chunk`, or use `bytes`, strict UTF-8 `text`, or
`json` to collect the unread remainder. The default decoded budget is 16 MiB
across all reads combined. An error terminates the stream and subsequent
reads repeat the error. Drop the response to stop early. A connection with
an unread body may be discarded. The limit bounds delivered bytes. The
transport, decoder and deserialized application values also consume memory.

Collection reuses an empty or single-chunk result without a second buffer.
When the first two chunks total at least 32 KiB, the collector can reserve
up to 1 MiB more for a known remaining length within the byte budget.
The collector checks each delivered chunk even when the length is known.
Use `chunk` to process large responses without retaining the whole body.

## Cookie transfers

The default session store holds 1,024 live identities. Capacity pressure
appears in `Response::cookie_issues`. Check that list before treating a
response as a successful session update. Scope checks include the scheme,
public suffix, host-only bit, domain, path, expiry, Secure, HttpOnly, protected
prefixes and SameSite. Cookies with no SameSite value use Lax eligibility.
An explicit `SiteContext` tells the HTTP store about an initiating page.
Cross-site redirects preserve the fact that the chain left its original site.
A direct request assumes a first-party destination. Set the appropriate
context when making subresource or cross-site requests.

A transfer is scoped to one destination URL, including its path. Use
`to_browser` and `to_http` for direct GET contexts. Use `transfer` for other
directions, methods and initiating sites. A handoff issues browser control
commands only. No page navigation or HTTP probe is needed.

For each eligible identity, compare the source and destination with the
last synchronized value. Absence is meaningful.

| Observed values | Result |
| --- | --- |
| Both sides agree | Record agreement, including a shared deletion. |
| Only the source changed | Copy the new value or propagate a known deletion. |
| Only the destination changed | Preserve it for a possible reverse transfer. |
| Both changed differently | Return `CookieConflict` before the planned writes. |
| An attribute cannot be represented safely | Reject the affected transfer. |
| A known value is ineligible for the destination or site | Count the exclusion and leave the stores alone. |

Transfers are serialized per pair. The HTTP store is locked only for
in-memory operations. A transfer checks for conflicting HTTP changes before
applying the plan. Browser writes are read back, including checks for lost
identities. The synchronization history shares the session's entry limit.
Exceeding it returns a limit error so that an old deletion is never forgotten
to make space. Partitioned cookies have no HTTP representation in v1.
See [engine-specific limits](ENGINES.md) for browser imports.

Quiesce both stores during transfers, including other tabs and application
writes through clones. Browser cookie commands do not provide an atomic
transaction. Several deletions and a set operation can succeed only in part.
An uncertain update requires inspection or a new isolated session. The
library has no automatic rollback. Closing a hybrid session cancels the
underlying HTTP identity, including clones supplied via `from_http`.

## Browser control and network observation

A browser connection has a single reader and writer. Command replies use
command IDs plus a session check. Network events use a target session,
request ID and a redirect step. A small per-page identity prevents a request
from one connection being queried on another with coincidentally equal IDs.
Navigation tracks the main document independently of subframe failures.
The default startup deadline is 20 seconds and operation deadlines default
to 15 seconds. A deadline includes nested waits for the operation.

| Budget | Default |
| --- | ---: |
| Discovery document | 64 KiB |
| CDP frame and complete incoming message | 24 MiB each |
| One outgoing command | 2 MiB |
| In-flight commands | 64 |
| Queued command payload | 8 MiB |
| Queued reply payload | 48 MiB |
| Subscription event queue | 4 MiB and 256 events |
| Pending requests and concurrent body reads | 64 and 4 |
| Completed exchange queue | 64 |
| One decoded response body | 2 MiB |
| Pending metadata, read reservations and queued records | 16 MiB per subscription |
| Time to finish pending reads after stop | 3 seconds |

Screenshots use the same CDP reply path. The 24 MiB message limit includes
the base64 image and JSON envelope. An oversized message closes the control
connection. Budget for the decoded PNG and for images the application keeps.
The [Chrome window guide](ENGINES.md#chrome-windows-and-screenshots) covers
window ownership, viewport measurements and device scale.

A subscription starts synchronously. Create it before the triggering action.
Filter by request URL substring, method or resource type. A response for a
request that started before registration cannot be paired by that listener.
`network_events` exposes individual milestones, including responses whose
starts predate registration. A capture correlation failure or queue overflow
can invalidate the result even while the page succeeds.

The reader never waits for a slow subscriber. It counts dropped events
outside the data queue. A body read reserves the configured per-body limit
before starting. Charges shrink to the actual decoded length on completion.
The event and metadata charges use serialized protocol sizes. They exclude
allocator overhead, JSON expansion, engine-side buffers, transient I/O and
records already handed to the caller. Multiple subscriptions have independent
budgets. Size them together. The OS measurements in [the performance
report](PERFORMANCE.md) include more than the logical payload counters.

`Subscription::next` returns completed records, possibly out of request order.
`stop` unregisters, processes queued messages, reports unfinished requests
and drains existing reads up to its deadline. Check `is_complete()`, counters
and `remaining`. Set `expected(n)` when the number of exchanges is known.
An empty body, metadata-only capture, a failed request, a redirect and a
missing response body have distinct representations. Request headers and
POST data are optional unless explicitly required. Treat bodies as decoded
CDP data. Text may have been transcoded and header information can differ
from the bytes sent on the wire.

Active filtering enables the Fetch domain. Its worker makes each decision
independently of passive listeners. It disables interception on exit. If that
cannot be confirmed, it attempts to close the owned tab. Inspect the stop
result. Stopping an observer does not stop a filter.

## Failure and recovery

- Use a request token for one HTTP operation. A session, context or page
  cancellation token stays cancelled. Cancelling one child leaves its
  siblings usable. Closing a parent cancels its descendants.
- An interrupted operation can have already changed the destination. An
  `Error::Uncertain` preserves the underlying cause. Dropping a future gives
  the caller no result at all. A script can also change state before throwing.
  Verify the outcome with independent evidence before deciding what to do.
- Stop listeners and filters before closing the page when their final results
  matter. Await `close` to obtain teardown errors. Repeated close calls share
  the outcome of one teardown. A dropped handle can only request best-effort
  cleanup. Keep Tokio running until explicit cleanup finishes.
- Configure a `tracing` subscriber in the application. Umbrarum reports
  operation phases, durations, engine profiles, counts and failure classes.
  Its own diagnostics omit page content, header values and URL details.
  Third-party logs and data you explicitly inspect may contain secrets.
