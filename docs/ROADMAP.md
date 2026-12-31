# Umbrarum v1 acceptance plan

A Rust application can use a pooled HTTP session, an isolated browser context,
or an explicit handoff between them. Each operation reports what the transport
observed. The application decides whether the result is sufficient.

## Architecture

One publishable package in a Cargo workspace. The additive `http` and `browser`
features work independently. Both enable hybrid sessions together. Engine selection
happens at runtime. External executables remain outside the package.

| Boundary | Contract | Failure that blocks release |
| --- | --- | --- |
| HTTP client → session → response | Share transport pools, isolate cookies, expose repeated headers, history, returned statuses and bounded decoded chunks | Implicit route changes, credentials on the wrong origin, a duplicate write or indefinite read |
| Browser configuration → selection | Match a declared requirement against the available engine builds before opening a page | A pinned engine silently changes or accepts an unsupported requirement |
| Browser → context → page | Own only resources created here. Check discovery and WebSocket authentication. Re-resolve locators per action. | Cross-session traffic, stale actions, attaching to the wrong endpoint or closing an unrelated page |
| Page → subscription | Arm before the action. Correlate target, session, network ID and redirect hop separately from command IDs. | Missing records appear complete, queue pressure stalls control messages, or a paused request goes unresolved |
| Hybrid session → transfer | Scope by destination and direction, compare both stores to a known baseline, preserve attributes, verify writes and report conflicts | Widened scope, resurrected deletion, hidden partial transfer or navigation during handoff |
| Operation → close | Share one deadline across nested waits, propagate cancellation, distinguish unknown side effects and await cleanup | Orphaned process, leaked listener, or cancellation that terminates a sibling |

## Implementation and evidence gates

1. Re-score the synthetic recordings, inspect the host and compare an existing
   Rust implementation on the same fixture. Prefer reuse if it preserves the contract.
2. Exercise the transport without a browser. Test query, JSON, form, binary,
   repeated headers, compression, redirects, refusal, early drop, cancellation,
   decoded size limits, TLS trust, explicit proxy routing and connection reuse.
3. Launch and attach to each browser independently. Verify bad authentication,
   event routing, navigation status, document readiness, reload, CSS locators,
   fill, click, wheel, evaluation with data arguments, predicates and multiple tabs.
4. Recover matched request, response and terminal outcomes, including empty,
   skipped, failed, unsupported and missing bodies. Exercise out-of-order completion,
   redirect hops, exact byte bounds, lag, aborted loads and slow readers. Test
   active filtering with a server-side control. Recheck observable engine settings.
5. Prove HTTP → browser → HTTP concurrently for two different cookie values.
   Exercise two hosts, HTTPS, path and domain rules, same names, expiry, deletion,
   HttpOnly, Secure, SameSite, conflicting writes and rejected partitions.
6. Inject cancellation, disconnect and startup failures. Count actual writes.
   Recheck cleanup after repeated use. Verify borrowed targets survive and owned
   processes exit. Run Windows and Linux independently.
7. Benchmark release builds with the same checked data, warmup, concurrency and
   flow counts. Rotate at least five runs per side. Report verified throughput,
   first result, latency distribution, errors, CPU, memory and resource counts.
   Separate controller and browser memory and identify sampling limitations.
8. Build standalone and combined consumers from the archive on the declared
   minimum Rust toolchain. Verify docs, examples, license texts, attributions,
   dependency terms, feature trees and the public file list. Record any gaps.

## Scope boundaries

Core support covers the tested capabilities of Obscura and Chrome. It does not
imply browser parity, arbitrary XPath coverage, synchronous XHR support across
engines, visual fidelity, transport impersonation, embedded V8, popup workflows,
file downloads, browser storage migration, language bindings or automatic retries.
Credential selection, authorization policy, routing policy, persistence and
workload-specific completion rules remain with the application.

## Running the acceptance suite

Use Rust 1.88 or a current stable toolchain with rustfmt and Clippy. Use
the release lockfile. The ordinary suite includes the HTTP fixture,
protocol fault injection and unit tests. It requires no browser executable.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo test --locked --no-default-features
cargo test --locked --no-default-features --features http
cargo test --locked --no-default-features --features browser
cargo test --locked --all-features
cargo doc --locked --all-features --no-deps
```

Run these checks independently on Windows and Linux. For each feature
combination, also check Clippy on all targets and rustdoc with warnings
denied. The browser fixtures need the environment variables `OBSCURA` and
`CHROME` set to the corresponding trusted executable paths. The optional
extension suite additionally needs `OBSCURA_PATCHED`. All tests start their
own disposable processes and ephemeral loopback servers. Browser tests
marked ignored in the ordinary suite count only when actually executed.
The TLS tests generate a fresh key for a loopback server. The HTTP client and
the disposable Obscura process receive that certificate as a trust root.
The Chrome fixture allows that key's public-key fingerprint only in the
test process. The normal launch path receives no such exception and the
tests do not change the system certificate store.

On Linux, use an absolute path for `CHROME` to keep the browser's Unix
socket name short even under a deep temporary directory. With a relative
executable path or a bare command, Chrome uses the full temporary profile
path for the socket. If Chrome exits during startup in that configuration,
use an absolute executable path or a short, writable `TMPDIR` such as `/tmp`.

```sh
cargo test --locked --all-features -- --include-ignored --skip extension_ --test-threads=1
cargo test --locked --all-features -- --ignored extension_ --test-threads=1
```

Check [the example programs](../README.md#quick-start) against each
qualified engine. The [benchmark protocol](../benchmarks/README.md)
describes the separate release-build workload and accounting rules.
Review [the capability matrix](ENGINES.md) when a browser version changes.
See [the qualification record](VERIFICATION.md) for tested configurations
and [the measurement report](PERFORMANCE.md) for results and limitations.
Preserve a failing case until it can be explained or fixed. A rerun alone
does not justify expanding a capability.

## Packaging checks

Run `cargo package --locked --list` and inspect the allowlist. Run
`cargo package --locked` and verify the resulting crate from a fresh
directory. Use an external consumer with only its declared dependencies,
each feature combination and the minimum compiler. Verify the archive
contains documentation, examples, tests, fixtures, manifests and both
licenses. Exclude private data, local settings, binaries and the optional
Obscura patch. Check [dependency terms](DEPENDENCIES.md) and current
advisories against the actual lockfile. Release ownership and publication
remain separate from these local checks.
