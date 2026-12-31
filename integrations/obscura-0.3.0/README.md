# Optional Obscura 0.3.0 extension

Use this source patch if an application needs Obscura to report exact cookie
scope, ordinary fetch POST data, early fetch starts or document redirect hops.
Umbrarum also works with the standard engine. Increasing the response-body
cache and querying nested HTML tag paths both work without this patch.

This is a downstream integration for one revision of Obscura. It is separate
from the Rust crate. No browser, V8 library or third-party executable is included.

## Build on Linux

Start in this directory in a clean working copy. The commands download the
upstream source and build the standard rendering configuration, using Rust,
Cargo, a native C/C++ toolchain, `curl`, `sha256sum`, `tar` and GNU `patch`.
Cargo needs access to its dependencies and the matching V8 archive. Use a
dedicated build directory with room for intermediate files. The qualification
build used Rust 1.101.0 on x86-64 Linux. The crate's minimum compiler applies
to Umbrarum separately.

```sh
set -eu
integration="$PWD"
work=$(mktemp -d)
cd "$work"
rev=3714d27a5fd620052bc95f129dd0ce218a858291
curl --fail --location --output source.tar.gz "https://codeload.github.com/h4ckf0r0day/obscura/tar.gz/$rev"
echo '7e1c3af29391313ab6238c4d88fe5bcf3ab9543a58e00a26ac7584b62f84a46f  source.tar.gz' | sha256sum --check
tar -xzf source.tar.gz
cd "obscura-$rev"
patch --batch --forward --fuzz=0 --dry-run -p1 < "$integration/umbrarum.patch"
patch --batch --forward --fuzz=0 -p1 < "$integration/umbrarum.patch"
CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 cargo build --locked --release -p obscura-cli --bins --features render
export OBSCURA_PATCHED="$PWD/target/release/obscura"
cd "$integration/../.."
cargo test --locked --all-features -- --ignored extension_ --test-threads=1
```

Keep the matching `obscura-worker` beside the executable. If the source digest
changes, inspect the archive before proceeding. A tag name alone cannot verify
the input. Start again with a clean source tree on a failed patch application.

The reviewed patch has SHA-256
`83f73ddbaace9e1ddd9f854770a4e523c3bc74c14226477043a0c177dcc883b6`.
Its 14 affected files were checked against a separate clean extraction.

## Select the profile

```rust
use umbrarum::{Browser, Capability, Engine, Result};

async fn connect(path: &std::path::Path) -> Result<Browser> {
    Browser::builder()
        .executable(Engine::Obscura, path)
        .obscura_extension()
        .require(Capability::ExactCookieScope)
        .require(Capability::PostData)
        .connect()
        .await
}
```

The builder sets `OBSCURA_UMBRARUM_V1=1` on an owned process only when
requested. For attachment, the operator must enable that variable before
starting the patched server. The initial `Browser.getVersion` reply must have
numeric `umbrarumProtocol` equal to 1. A missing or incompatible marker ends
startup before a context is created. Authentication and a trusted local
executable or endpoint are still necessary. The marker describes protocol
support and cannot authenticate the executable.

### Borrow an explicitly enabled process

A Windows client can use the qualified Linux build when the operator
provides authenticated loopback forwarding, as in the WSL2 check. Launch
a dedicated patched server with `OBSCURA_UMBRARUM_V1=1` and a freshly
generated `OBSCURA_CDP_TOKEN`. Bind it to `127.0.0.1`. Keep the same loopback
origin and port for discovery and the WebSocket. Supply the bearer through
an application secret channel, separate from the URL and logs. The server
must be able to reach the target service from its own network namespace.

```rust
use umbrarum::{Browser, Capability, Engine, Result};

async fn borrow(origin: &str, token: &str) -> Result<Browser> {
    Browser::builder()
        .endpoint(Engine::Obscura, origin)
        .bearer(token)
        .obscura_extension()
        .require(Capability::ExactCookieScope)
        .require(Capability::PostData)
        .connect()
        .await
}
```

Await `Browser::close` to dispose this connection's contexts and disconnect.
The server owner remains responsible for its process, credential and files.
Do not expose a browser control port on a public interface.

Opt-in enables capture of sensitive page data. Use disposable contexts, secure
the control endpoint, and keep the private-network option off for ordinary use.
The framework uses the same capture filters, budgets and loss accounting for
this profile as for stock browsers.

## What changes

- Cookie snapshots retain the engine's host-only bit, mark domain cookies
  with a leading dot, and supply explicit partition metadata. URL-scoped
  reads check the actual domain, path and transport. The jar cannot model
  partition keys. Partitioned server and script writes are rejected and
  mark the jar. Umbrarum refuses transfers from a marked snapshot. Use a
  fresh isolated context to recover. A CDP batch with partition information
  is rejected as a unit. Two scopes sharing a single Obscura storage slot
  cannot safely coexist. The client detects this before an export.
- Scripted fetch requests expose the method, application headers and original
  request bytes when available. The data describes the script request.
  Transport-added headers, credentials and any later rewrites can differ.
  Passive observation uses a wakeup separate from the interception resolver.
  A completed request can supply its start if the early-start queue was busy.
  Active intercepts include inline request data when retained.
- Each page runtime holds at most 64 request-history entries and 4 MiB of
  counted data including IDs, URL, method, serialized headers and POST bytes.
  The limits are 1 MiB of body, 64 KiB each of URL and serialized headers, and
  64 bytes of method. Allocator overhead, temporary serialization and upstream
  network buffers are separate. History eviction can make later text lookups
  fail. Use inline bytes for binary bodies. Missing data remains explicit.
- The standard rendering transport records up to 20 actual main-document
  redirects, with status and response headers. Response header data above
  64 KiB per hop is unavailable. The patch leaves redirect decisions and
  cookie handling with the engine. Browser-side input and response caches
  remain separate.

The patch does not implement partition storage, per-tab time zones, synchronous
XHR, arbitrary native XPath or complete visibility of every network operation.
Require Chrome when the workflow depends on those supported Chrome behaviors.
A page receiving bytes does not ensure the observer retained them.

## Verification and attribution

The Linux extension suite covers concurrent session isolation, loopback TLS,
domain and path handling, partition rejection, request capture, aborted and
delayed responses, interleaved tabs, redirects and cache limits. A native
Windows Umbrarum client also used an authenticated Linux process over local
WSL forwarding. A Windows-native build of this patch remains unqualified.
The separate upstream [obstacle course](https://github.com/h4ckf0r0day/obscura-benchmark/tree/2d08d9a8e860e423b47209434a9fba9c75e6eee6/obstacle-course)
passed 33 of 33 stages in the Linux build. It exercises a different interface
from Umbrarum's CDP tests.

The release-mode upstream regression suite ran with cargo-nextest on Linux
in a private network namespace with only loopback enabled. The same 3,390
tests passed on the final revision with the extension disabled and enabled.
Each run skipped 63 tests. The redirect test checks the committed loader,
status and body in both cases. It also checks the final URL alone by default
and the ordered document redirect chain when the extension is enabled.

Rust 1.101 reported a deprecated atomic operation in the original JavaScript
runtime and unused dependencies in two upstream manifests. The patch leaves
that code and those dependencies unchanged.

Earlier runs saw intermittent failures in upstream geometry observation and
script prefetch timing. Focused repetitions and the final serial runs passed
without relaxing either deadline. Use the upstream process-per-test runner
and report timing failures separately. The following commands assume an
isolated environment with loopback access, cached dependencies and nextest.
Run them in the patched Obscura source root.

```sh
env -u OBSCURA_UMBRARUM_V1 cargo nextest run --locked --offline --release --features render --test-threads 1 --no-fail-fast
OBSCURA_UMBRARUM_V1=1 cargo nextest run --locked --offline --release --features render --test-threads 1 --no-fail-fast
```

See [NOTICE.md](NOTICE.md) and the [upstream license](LICENSE-APACHE).
