# Measuring checked local flows

The claim under test is limited to the number of verified flows per second,
latency distribution, CPU time and memory required by this package on this
fixture, for each configuration as shipped. The experiment cannot select an
engine for an arbitrary site. First check that the selected engine can supply
the required data.

## Plan

Build the `measure` example with the locked dependencies in release mode.
Use a separate loopback server process. Each flow uses a unique ticket,
a fresh session or context, and exactly four validated exchanges. The server
sets a host-only HttpOnly cookie, checks it on a document, verifies a POST
body and cookie, returns 65,536 known bytes and a second HttpOnly cookie,
then checks both cookies on a final read. The client must check status and
content on every step. A server rejection, count mismatch, invalid data,
missed capture, exception, deadline or failed cleanup invalidates the run.

- HTTP uses a shared direct pool and a new jar for each flow.
- Browser uses one owned process with a fresh context and tab per flow. It
  navigates twice, triggers the POST from the page, verifies its DOM result
  and independently checks the captured body before the last browser fetch.
- Hybrid uses HTTP for the first and last exchanges. It exports and imports
  cookies around the same document and POST as the browser workload.
- Pressure repeats hybrid with a second unread metadata queue of size one.
  Two requests match. Exactly one record must be retained and one drop
  reported per flow. The primary capture must still be complete.

Compare browsers only within a mode, concurrency and platform. Measure cold
startup through the first checked result separately. Warm the pool and
browser for two additional rounds, then run fixed amounts of work. Include
context creation, request/response validation and session teardown in
per-flow time. Keep process startup and final process shutdown outside
steady-state throughput. Rotate the starting engine for five replicates, record the
median and min–max range, and use a separate diagnostic run for attribution.
Use one and two concurrent sessions. Check independent server counters across
each measurement boundary. The server checks that the ticket range is
contiguous and that each ticket advances through the four steps once, in
order. Different tickets may progress independently. Include a repeated-use
cleanup check.

## Resource accounting

Sample the controller and all visible descendants from an external observer.
Keep the fixture outside this tree. Report controller RSS, browser-tree RSS,
Linux browser-tree proportional set size where readable, process counts,
descriptors or handles, and OS group peaks separately. A sampled peak is a
lower bound. A sum of resident sets can count shared pages more than once.
Use Linux cgroup v2 counters or Windows job accounting for aggregate CPU and
peak memory where available. Windows peak job memory, Linux cgroup memory and
resident sets are different measures. Never substitute one for another.

On Linux the sampler runs each controller in a temporary user scope and
points its session bus at a non-socket. This isolates both headless engines
from desktop integration. Otherwise Chrome may move into a separate desktop
scope during a run. The sampler verifies the actual browser PID belongs to
the measured group after warm-up and again after the measured work.

## Reproduce

Use an otherwise idle host, Python 3.12, psutil, Cargo and the trusted
executable paths in `OBSCURA` and `CHROME`. The optional third profile uses
`OBSCURA_PATCHED`. Keep the chosen toolchain and browser builds fixed.
Run one platform at a time. The driver refuses to overwrite a previous CSV.
Use a fresh filename after diagnosing any incomplete run.

Build once in the project root on each platform.

```sh
cargo build --release --locked --all-features --example measure
```

On Linux, the current user must have a systemd user bus and readable
cgroup v2 CPU and memory counters. Use a diagnostic pilot to identify
expensive steps before collecting the full run.

```sh
python3 -B benchmarks/measure.py target/release/examples/measure pilot-linux.csv --diagnostic --runs 1 --flows 12 --http-flows 1024 --engines obscura chrome patched
python3 -B benchmarks/measure.py target/release/examples/measure linux.csv --engines obscura chrome patched
```

Omit `patched` from both commands for a stock comparison. On Windows the
observer needs permission to put the controller in a new job object.

```powershell
python -B benchmarks/measure.py target/release/examples/measure.exe pilot-windows.csv --diagnostic --runs 1 --flows 12 --http-flows 1024
python -B benchmarks/measure.py target/release/examples/measure.exe windows.csv
```

If `CARGO_TARGET_DIR` is set, substitute its location for `target`. The
defaults use 4,096 HTTP flows or 64 browser-dependent flows per batch.
The controller and fixture each use a two-thread Tokio runtime. Five
replicates produce 50 rows with two stock engines or 70 with the additional
extension profile. Keep pilot files separate. Recheck the completed files
with the standard library alone.

```sh
python -X utf8 -B benchmarks/summarize.py windows.csv linux.csv --combine combined.csv
python -X utf8 -B benchmarks/summarize.py docs/performance.csv
```

The summaries use the median of each batch statistic. Brackets show the
minimum and maximum across repetitions. Flow percentiles use nearest rank
within each batch. Stage means include validation and may overlap across
concurrent flows. `peak_reserved` covers the primary listener's logical
payload reservations. The sampler records actual process resources separately.

Memory columns in the CSV are bytes. Controller RSS peaks come from the
operating system. Group peaks cover startup through shutdown. Browser RSS,
PSS and process/handle peaks are sampled during setup, measured work and
shutdown at approximately 50 ms intervals plus sampling time. A PSS sample
requires every browser member in that snapshot to be readable. Missing PSS
values are left blank. Races with exiting processes and access denials are
counted. An idle snapshot is taken about 250 ms after the measured browser work.
Linux reports file descriptors and Windows reports handles.

Group CPU covers timed work by the controller and browser descendants.
Fixture and observer CPU are separate. Windows job time can read zero
for batches with measurable CPU work. Windows process cycles are recorded for the controller,
fixture and observed children. Processes born and gone between samples may
be absent from the observed cycle sum. Cycle counts are never converted
into time. The driver uses the Windows
[job accounting](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information),
[peak job memory](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_extended_limit_information)
and [process cycle](https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-queryprocesscycletime)
APIs, or the Linux [cgroup v2 interface](https://docs.kernel.org/admin-guide/cgroup-v2.html).
See the [measurement report](../docs/PERFORMANCE.md) for the
environment, uncertainties and interpretation.

## Repeated use of one browser

Use a separate run to check what remains allocated between batches. The
following commands use the same executable and OS accounting requirements
as the performance measurement. Use a fresh file for each run.

```sh
python3 -B benchmarks/soak.py target/release/examples/measure soak-linux.csv --engines none obscura chrome patched
```

```powershell
python -B benchmarks/soak.py target/release/examples/measure.exe soak-windows.csv
```

Validate and summarize the completed checkpoint series separately from
throughput measurements.

```sh
python -X utf8 -B benchmarks/summarize.py --soak soak-windows.csv soak-linux.csv --combine checkpoints.csv
python -X utf8 -B benchmarks/summarize.py --soak docs/soak.csv
```

Each profile runs in a fresh controller. It keeps the same pool and,
when applicable, one browser process for 16 blocks at concurrency two.
Each HTTP block completes 2,048 flows. Each browser block completes 32
hybrid flows under secondary-queue pressure. Tickets increase across
block boundaries. After every block both controller and server counts
are checked before taking an idle sample after 250 ms. The five cold
and warmup flows are checked separately and excluded from the counts.
The `stopped` row follows explicit shutdown and an independent check
that the OS group contains only the controller. Its counters repeat the
final block totals. All flow counters are cumulative within a profile.
Interpret `group_peak_to_date` as a high-water mark, never as live memory.
The [checkpoint data](../docs/soak.csv) allow inspection of plateaus,
trends and sampling limitations. This finite check cannot rule out a
leak on an untested path or a longer workload.

For a focused diagnostic, keep a single browser alive for longer and
observe it again after a quiet interval. The following command checks
1,536 flows. Use the Windows executable path on Windows.

```sh
python3 -B benchmarks/soak.py target/release/examples/measure chrome-long.csv --engines chrome --blocks 48 --settle 30
```

A positive `--settle` interval prints each checkpoint as JSON and adds one
`settled` observation to standard output after that many idle seconds
following the final block. The browser stays open during this wait. The
server must still report the same work before shutdown. The extra reading
is diagnostic and stays outside the CSV. Keep these single-profile results
separate from the matched multi-engine report. Partial logs without a
complete CSV and a successful exit do not qualify.

## Does sampling affect throughput?

The [paired observer check](../docs/observer.csv) uses the same hybrid
workload, 64 verified flows and two concurrent sessions per batch. Run it
on each platform independently. Choose only locally available profiles.

```sh
python3 -B benchmarks/observer.py target/release/examples/measure observer-linux.csv --engines obscura chrome patched
```

```powershell
python -B benchmarks/observer.py target/release/examples/measure.exe observer-windows.csv
```

There are five pairs per engine. Rotate the starting engine and alternate
which condition runs first within each profile. Each half gets a fresh
server and controller, with the usual startup, warmup and shutdown.
The control suppresses periodic process sampling only during the timed
interval. OS counters, server checks, browser capture, group membership
and shutdown checks remain active in both halves. The recorded change is
100 × (sampled throughput / control throughput − 1). Report the median
and range of those paired changes. This check can reveal instrumentation
cost. Do not apply a correction factor to the primary results.

Retain the original record order. The validator checks the alternating
order, both outcomes in each pair, the rate arithmetic, the two stock
profiles and all five repetitions.

```sh
python -X utf8 -B benchmarks/summarize.py --observer observer-windows.csv observer-linux.csv --combine pairs.csv
python -X utf8 -B benchmarks/summarize.py --observer docs/observer.csv
```

## Verify the distributed report

Run the following from the project root using Python's standard library.
The tests check the exact batch order and sizes, repeated-use checkpoints,
engine coverage and agreement between the three datasets and the tables in
[the report](../docs/PERFORMANCE.md). They also check rejection of 52
inconsistent or partial inputs using temporary copies.

```sh
python -X utf8 -B benchmarks/test_report.py
```

With psutil available, also exercise the repeated-use command line,
delayed idle observation and failure checks without launching a browser.

```sh
python -X utf8 -B benchmarks/test_soak.py
```
