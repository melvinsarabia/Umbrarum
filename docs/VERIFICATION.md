# Umbrarum 1.0.0 qualification

This record describes the original 1.0.0 build. Test counts and the lockfile
digest below apply to that build. Follow the [acceptance plan](ROADMAP.md)
to check a later revision.

The checks below used disposable local services, generated test credentials
and fresh browser profiles. They cover the behavior in the
[acceptance plan](ROADMAP.md) and [engine matrix](ENGINES.md).
The [performance report](PERFORMANCE.md) describes a separate release build.

## Platforms and tools

| Platform | Rust target | Stock Obscura | Chrome | Optional extension |
| --- | --- | --- | --- | --- |
| Windows 11 Pro, build 22631 | `x86_64-pc-windows-gnu` | 0.3.0 | Google Chrome 159.0.8154.113 | Authenticated client to a Linux process |
| Ubuntu 24.04.1, glibc 2.39, WSL2 kernel 6.6.87.1 | `x86_64-unknown-linux-gnu` | 0.3.0 | Chrome for Testing 159.0.8154.112 | Local patched 0.3.0, protocol revision 1 |

Both platforms ran Rust 1.101.0 and the minimum compiler, Rust 1.88.0.
The Windows build used GCC 16.2 with MSVCRT. There is no qualification
here for Windows MSVC, Linux on bare metal, ARM, another engine build
or a native Windows binary of the extension.

In a separate check the Windows client ran five workflows against an
already-running, authenticated Linux Obscura process with the extension
enabled. The loopback origin and port matched across discovery and upgrade.
After the client disconnected, the process owner verified that the browser
was still running and answered another authenticated discovery request.
The owner then shut down both browser and fixture.

## Feature matrix

Numbers are successful cases for each independent configuration. Suites
overlap. Doctests are included and filtered or ignored cases are excluded.
The common-types configuration has no tests. It must still build, lint
and generate documentation without warnings.

| Compiler and suite | Common types | HTTP | Browser | Both |
| --- | ---: | ---: | ---: | ---: |
| Windows 1.88, no external executables | 0 | 21 | 24 | 53 |
| Linux 1.88, no external executables | 0 | 21 | 23 | 52 |
| Windows 1.101, both stock engines | 0 | 21 | 41 | 77 |
| Linux 1.101, stock engines and extension | 0 | 21 | 44 | 85 |

The Linux browser-only suite includes four extension cases. The combined
Linux suite includes nine. These cases require a local patched executable
and were filtered on Windows. Windows has one extra file-lock regression.
Each 1.101 configuration was checked with Clippy on all targets and rustdoc
with warnings denied. The workspace passed rustfmt. The HTTP, browser
and hybrid examples start their own loopback fixture. The last two were
exercised on each local browser profile in the table.

## What was checked

- The [HTTP fixture](../tests/http.rs) checked request methods, encoding, repeated
  headers, redirect handling and the actual cookies sent. Tests cover
  proxy routing, local certificate trust and rejection, response status,
  retry information, cancellation and bounded streaming. In the
  [socket test](../tests/stream_lifecycle.rs) sixteen dropped or cancelled
  stalled responses had to release their peer sockets while
  the client remained available. A timed-out write reached the server once.
  Empty and invalid root inputs were rejected. The local TLS service trusted
  by the second certificate in a bundle passed. A Linux application also
  enabled native roots on the same reqwest dependency and supplied a private
  root through its child environment. Only the native-trust control and the
  explicitly configured Umbrarum client reached the service. Umbrarum's
  default client rejected it both before and after the explicit trust check.
- Each browser was [launched and separately attached](../tests/browser.rs).
  The tests exercise
  discovery, WebSocket upgrade, context and tab isolation, navigation,
  status, JavaScript, CSS, input, scrolling, waits and supported settings.
  An independently owned tab and the borrowed browser survived disconnect.
  Obscura was also tested with invalid credentials at both protocol stages.
- Two [simultaneous hybrid workflows](../tests/hybrid.rs) used distinct values
  under the same cookie names. Tests include a
  [generated loopback TLS identity](../src/browser/process/secure.rs), two hosts,
  path scope, host-only and domain variants, deletion in both directions,
  conflicts, expiry, Secure, HttpOnly, SameSite and partition rejection.
  See [handoff semantics](ARCHITECTURE.md) before sharing mutable state.
- [Capture checks](../tests/network.rs) cover out-of-order completion, redirect hops, repeated
  response events, empty and missing bodies, compressed and binary data,
  deliberate cancellation, [exact and one-byte-over limits](../tests/bounds.rs), queue pressure,
  incomplete reads and independent active filtering. Seventeen scripted
  [protocol tests](../tests/protocol.rs) inject additional failures without
  a browser executable.
  Malformed body and POST replies previously caused panics. The regression
  checks require an explicit invalid body alongside the observed status, a
  protocol failure on the POST lookup and no replay of an ambiguous action.
- Repeated-use tests opened 16 pairs of contexts in a single process per
  profile. After each pair, the engine context list and the connector's
  subscriptions, pending calls and byte budgets had to return to their
  original state. [Lifecycle tests](../src/browser/process/tests.rs) verify
  process and profile removal after partial startup, a cancelled close
  waiter and final-owner drop.
- [Diagnostics checks](../tests/diagnostics.rs) look for operational events
  and test that sensitive request and browser inputs stay out of Umbrarum's
  own logs and debug output.

## Checking the release archive

The archive check uses a fresh extraction and a separate Rust 1.88 application.
Its only direct dependencies are the extracted package with default features
disabled and Tokio with `macros` and `rt`. This catches features that the
library's own test dependencies could otherwise enable. Each build checks
the resolved graph and runs the resulting binary.

| Enabled features | Required observation |
| --- | --- |
| Neither | Use errors, status codes and cancellation with neither transport linked. |
| HTTP | Three server-verified exchanges with a fresh cookie jar, without a WebSocket client or process manager. |
| Browser | Open a disposable context and verify a navigation and DOM read without the HTTP cookie jar. |
| Both | Transfer two independent cookie values in both directions, verify captured response bodies, read streamed bytes and check all six requests at the server. |

Repeat the browser and combined checks with every local profile. Verify
the example programs and run the full combined suite from the extraction
as well. The optional engine patch belongs only in the source distribution.
The [acceptance plan](ROADMAP.md) lists the toolchain and package commands.

## Shutdown under load

An early Linux teardown check missed a worker whose launcher exited first.
The regression now launches a separate process which spawns a worker and
exits. It checks for the worker before shutdown and requires that both
processes and the temporary directory disappear. A Windows run also exposed
transient locks on the worker's current directory. All eight subsequent
monitored Windows repetitions passed. A distinct persistent-lock test
requires an error from cleanup.

Two Linux Chrome runs timed out during exit while builds were competing
for storage. One preceded the process-group change. Neither left a running
browser or profile on inspection. In monitored attachment repetitions
Chrome threads were observed waiting for filesystem journal commits.
Eighteen consecutive checks passed under load, as did ten more pairs
alternating disk-backed and memory-backed profiles. These observations
do not establish the precise cause of the two timeouts. The isolated
suite used the normal disk-backed location and unchanged deadlines.
A shutdown timeout must be handled as unconfirmed cleanup. Keep adequate
I/O capacity available for temporary browser profiles.

## Dependency review

The source lockfile has SHA-256
`5f605e87cc18a4ec41bc936499ff489778d0148010008188a97a7dc0b952ab8f`.
The [inventory](DEPENDENCIES.md) records the 234 external package versions
and their declared terms. Cargo audit 0.23.0 found zero vulnerabilities
and issued no warnings for this lockfile with the 1,711-advisory
[RustSec](https://rustsec.org/) snapshot at
[revision 55fbfd2](https://github.com/RustSec/advisory-db/tree/55fbfd28e673c42dbf029e5ad0271f8b8c68d22f).
The audit ran on 2026-12-30 UTC.
That result is specific to the snapshot and dependency set. Repeat the
check before publishing or when changing dependency resolution. External
browser executables and the optional engine build are outside that graph.
See [the distribution notices](../NOTICE.md).
