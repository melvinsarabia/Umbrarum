# Umbrarum 1.0.0 performance on the loopback workload

For individual requests and concurrent tabs, see the
[separate stress test](STRESS.md). The rates below count whole workflows.

One **verified workflow** opens a fresh session, completes four requests,
checks every byte of a 64 KiB POST response and closes the session. A
separate server verifies the requests and cookies in order. The
[benchmark protocol](../benchmarks/README.md) gives reproduction commands.

The four requests send zero, one, one and two cookies respectively. The
default capacity of 1,024 applies to the whole HTTP session. Only cookies
eligible for the current request belong in its header.

The [primary batches](performance.csv), [repeated-use samples](soak.csv)
and [paired sampling checks](observer.csv) answer different questions.
Workflow totals exclude pilots, cold starts and warmups.

## What the fixture measured

All 120 primary batches completed. The server confirmed **88,320 workflows
and 353,280 exchanges**. The clients checked 5,520 MiB of POST response data.
The primary listeners lost no required captures. Under pressure the deliberately
unread secondary listeners reported exactly 1,600 dropped records. Each controller
confirmed that no browser processes remained in its group after shutdown.

At concurrency two, HTTP delivered 159.9 MiB/s of checked POST response data
on Windows and 105.1 MiB/s under WSL2. Those are payload rates on loopback.
They exclude headers and the other three responses. They do not estimate
internet throughput.

For the same concurrency in hybrid mode, the most expensive stage for Chrome
was opening the isolated context and tab. Its median batch mean was 182.4 ms
on Windows and 176.5 ms under WSL2. For stock Obscura, the largest stage was
loading and checking the document, at 17.1 ms and 14.6 ms respectively.
Reusing an existing page would change this comparison. Choose a profile
that supplies the required cookie, DOM and network information before
considering these timings.

The independent wall clock enclosed every timed batch. Its median margin
was 0.26 ms on Windows and 0.42 ms on Linux. The largest margins were
55.12 ms and 38.80 ms. In the two-session Linux hybrid workload, the
controller and browser group used a median of 1.28 CPU seconds per second
for stock Obscura, 1.31 for the extension and 4.98 for Chrome. The observer
used about 0.55 of a core during those Chrome batches. The fixture used
about 0.01 of a core. Timing the observer separately matters.

Treat these numbers as observations on one host. Linux reported elevated
I/O pressure during the fourth repetition. The fifth stock Obscura
browser-only batch ran at 13.37 flows/s against a median of 48.54.
All five observations are retained. The Windows host also experienced
system crashes during the wider test campaign. Only complete, independently
checked batches and complete repeated-use profiles are included. The
cause of the crashes and their effect on timing are unknown. Replicate
on a stable deployment host before setting capacity targets.

## Repeated use and cleanup

Seven controllers ran 16 blocks each, for another **68,096 workflows**.
Each held one pool and, for browser profiles, one browser across all
blocks. All 2,560 expected secondary queue drops were reported. At the
last checkpoint after explicit shutdown, every controller's OS group
had zero browser processes and zero browser handles or descriptors.

Controller resources and browser resources tell different stories. In
the Chrome runs the controller held 122 Windows handles or 13 Linux
descriptors after every block. Its resident set stayed below 10.3 MiB
on Windows and 8.9 MiB on Linux. On Linux the browser tree's proportional
set size fluctuated from 763.8 MiB after 32 workflows to 981.5 MiB after
512, even as the process count fell from 14 to 12. These observations
cannot distinguish caching, delayed reclamation and sustained growth.
The finite test verifies cleanup at shutdown. It does not establish a
memory ceiling for a long-lived browser. Monitor the browser separately
and close owned sessions and processes explicitly at safe boundaries.

## Impact of measurement

An additional **3,200 workflows** compared periodic process sampling
with a control that kept all workload and shutdown checks. Each engine
on each system had five matched pairs. On Linux, stock Obscura showed
a median change of −20.64% with sampling, with individual differences
from −38.70% to +19.50%. Every profile's range crossed zero. The data
allow a substantial observer effect, and do not support applying one
correction factor. The primary results include the cost of sampling.

In total, the three datasets cover **159,616 verified workflows and
638,464 exchanges**. The matched experiments use the same checked
payload and request sequence. Their lifetimes and measurement conditions
differ, so throughput is reported separately.

## Reading the results

- Check the [capability matrix](ENGINES.md) first. The browser-dependent
  workloads use a fresh context and tab for every workflow. This puts
  considerable weight on context creation, navigation and disposal.
  Long-lived tabs and remote servers may give different results.
- HTTP reuses one pool with a fresh cookie jar. Browser runs all four
  exchanges in the browser. Hybrid uses HTTP for the first and last
  exchanges, with a new context and explicit cookie transfers in both
  directions. Pressure adds a second, deliberately unread one-slot
  metadata queue. Two records match it. The driver requires one retained
  record and exactly one reported drop while the primary capture stays
  complete.
- Compare a given mode and concurrency **within a platform**. Each result
  uses five batches with a rotating starting engine. Each batch launches
  a new controller and, where needed, a browser. After the first checked
  result and two warmup rounds, it measures 4,096 HTTP or 64 browser-dependent
  workflows. The server checks ticket order, request counts and cookies at
  each boundary. All workload requests target loopback.
- C is the number of concurrent workflows. Each primary table shows the
  median batch statistic. Brackets give the minimum and maximum across the
  five batches. Percentiles use nearest rank per batch. Five observations
  cannot establish small differences with confidence.
- First includes client or browser startup and the first completed flow.
  Steady-state throughput and per-flow latency include opening and closing
  each session. Controller and fixture startup, final process shutdown
  and independent counter checks are outside that interval. Stage columns
  are medians of per-batch means and can overlap across sessions. Capture
  includes the POST, response and content checks, with a separate passive
  body check in browser-dependent modes.
- Extension means a locally built Obscura 0.3.0 with revision 1 enabled.
  The stock executable came from the upstream release. Differences between
  these profiles also include build differences. The results do not
  isolate the cost of any one patch.

## Choosing a calling pattern

- If only some jobs need a browser, start with an HTTP session. Call
  `HybridSession::from_http` when the job reaches its first browser step.
  It opens a fresh context and keeps the HTTP jar. Choose the browser
  and transfer cookies explicitly.
- To read a list, wait for the rows you need and call `Locator::texts`
  once. It returns the current matches in document order. An empty list
  means nothing matched at the time of the call.
- If you can process a large body incrementally, call `Response::chunk`
  until it returns `None` and release each chunk as you go. The decoded
  byte limit still applies across the full response.
- For repeated HTTP/1.1 bursts to the same host, count new connections
  after warmup before tuning `ClientBuilder::idle_pool`. Keeping more
  connections idle can reduce reconnects at the cost of open sockets.

## Host and accounting

The measurements used one Ryzen 5 PRO 4650G machine with six cores,
12 hardware threads and 16 GiB of installed memory. Windows and Ubuntu
runs were sequential. Ubuntu ran in WSL2 with about 7.4 GiB visible to
the guest. See [qualification](VERIFICATION.md) for targets and engine
versions. The measurement executable used Cargo's release profile,
Rust 1.101.0 and the locked dependencies. The controller and loopback
service each used two Tokio worker threads. The observer used Python 3.12
with psutil 6.1.1 on Windows and 5.9.8 on Linux.

Group CPU is accumulated user and kernel time per verified flow, including
the controller and browser descendants that exit between observations.
Multiple cores can work in parallel. CPU time can exceed wall time.
The server and observer run outside the measured group. Their CPU usage
is reported separately. Windows job CPU time can read zero in batches
with substantial activity. Use the dedicated Windows cycle table
to assess CPU work on this host. It includes the controller and observed
browser processes. The job times are included as diagnostics only.
Do not convert cycles to seconds or assume all short-lived workers
were visible.

Windows group peak is `PeakJobMemoryUsed`. Linux group peak is cgroup v2
memory charged to the scope. These include setup and teardown. They
differ from each other and from resident memory. Shared pages may be
charged to another Linux cgroup. Controller peak RSS comes from the OS.
Summed browser RSS can count shared pages repeatedly. Linux PSS apportions
shared pages. A PSS sample is included only when all members of that snapshot
were readable. Browser-tree peaks are sampled at roughly 50 ms plus the
cost of each read. Process exits, denied reads and short peaks can cause
undercounts. The handle columns count Windows handles or Linux file
descriptors. Maxima for child and handle counts are the largest across
all repetitions.

Six of 50 Windows batches reported zero job CPU time despite nonzero
cycle counts. Process reads encountered 1,103 races in 4,710 Windows
samples, and 250 races and 2,035 access denials in 6,052 Linux samples.
All Linux denials occurred on Chrome. The Linux browser PSS values use
3,830 complete samples across browser profiles. These counts concern OS
measurement only. The client and fixture verified network activity
independently.

## Windows

### End-to-end results

| Profile | C | Flows/s | First ms | p50 ms | p95 ms | Group CPU ms/flow |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 1435.02 [1024.91–1772.48] | 5.07 | 0.60 | 1.07 [0.72–1.75] | 0.008 [0.004–0.191] |
| HTTP | 2 | 2558.90 [2020.45–3061.05] | 4.30 | 0.72 | 1.07 [0.82–1.56] | 0.004 [0.000–0.019] |
| Obscura browser | 2 | 49.10 [42.84–49.67] | 168.22 | 40.10 | 43.17 [41.93–54.78] | 0.732 [0.000–3.174] |
| Chrome browser | 2 | 5.38 [4.75–5.54] | 757.70 | 362.22 | 408.68 [395.38–474.76] | 93.994 [78.857–235.596] |
| Obscura hybrid | 1 | 65.52 [48.37–67.60] | 93.99 | 14.95 | 16.78 [16.12–25.44] | 0.488 [0.000–3.174] |
| Chrome hybrid | 1 | 6.28 [5.22–6.45] | 782.28 | 157.23 | 186.13 [172.93–253.38] | 62.500 [57.617–90.332] |
| Obscura hybrid | 2 | 74.72 [51.93–81.45] | 103.60 | 25.64 | 36.02 [31.24–41.56] | 0.977 [0.000–1.465] |
| Chrome hybrid | 2 | 6.29 [5.89–6.45] | 804.04 | 313.20 | 390.98 [351.40–394.06] | 106.934 [61.768–154.053] |
| Obscura pressure | 2 | 74.17 [59.10–82.47] | 112.71 | 26.42 | 31.12 [26.08–48.03] | 1.221 [0.244–3.174] |
| Chrome pressure | 2 | 6.03 [5.83–6.10] | 820.46 | 319.80 | 396.50 [374.30–413.17] | 125.000 [81.299–239.746] |

### Windows CPU cycles

Millions of cycles per verified flow. Job CPU time can report zero even for a nonempty batch. Use these counts to inspect CPU work on this host. Short-lived child processes can escape sampling.

| Profile | C | Controller | Observed children | Controller + observed children | Fixture |
| --- | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 1.97 [1.55–2.74] | 0.00 [0.00–0.00] | 1.97 [1.55–2.74] | 1.19 [1.01–1.61] |
| HTTP | 2 | 1.70 [1.46–2.15] | 0.00 [0.00–0.00] | 1.70 [1.46–2.15] | 1.08 [0.94–1.37] |
| Obscura browser | 2 | 11.33 [11.12–12.08] | 77.62 [76.61–89.69] | 88.74 [87.94–101.77] | 3.29 [2.64–3.56] |
| Chrome browser | 2 | 34.51 [33.98–36.69] | 3271.62 [3228.49–3531.17] | 3306.13 [3262.59–3567.86] | 6.66 [6.38–7.08] |
| Obscura hybrid | 1 | 12.14 [11.96–18.04] | 48.86 [47.46–67.38] | 61.00 [59.42–85.42] | 3.60 [2.98–4.46] |
| Chrome hybrid | 1 | 29.16 [28.86–31.99] | 2362.45 [2332.51–2535.61] | 2392.77 [2361.36–2567.59] | 5.39 [5.35–6.08] |
| Obscura hybrid | 2 | 11.75 [10.93–17.57] | 50.82 [45.15–75.08] | 62.15 [56.91–92.66] | 3.18 [3.00–4.64] |
| Chrome hybrid | 2 | 31.78 [30.27–31.94] | 2913.22 [2689.03–3011.24] | 2945.16 [2719.31–3043.16] | 6.09 [5.83–6.26] |
| Obscura pressure | 2 | 12.94 [10.94–15.98] | 51.53 [46.23–65.98] | 64.47 [57.17–81.92] | 3.36 [3.03–4.11] |
| Chrome pressure | 2 | 32.86 [32.21–33.96] | 2940.69 [2913.32–2970.76] | 2973.55 [2946.32–3003.52] | 6.10 [5.94–6.66] |

### Memory and processes

| Profile | C | Group peak MiB | Controller RSS MiB | Browser RSS MiB | Max children | Max controller / browser handles |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 2.2 [2.2–2.4] | 9.0 | 0.0 | 0 | 111 / 0 |
| HTTP | 2 | 3.1 [3.1–3.2] | 9.8 | 0.0 | 0 | 112 / 0 |
| Obscura browser | 2 | 30.9 [30.6–31.0] | 10.0 | 40.2 | 1 | 117 / 135 |
| Chrome browser | 2 | 743.1 [729.7–751.6] | 10.0 | 867.3 | 20 | 127 / 7353 |
| Obscura hybrid | 1 | 24.0 [23.8–24.5] | 10.2 | 33.8 | 1 | 118 / 132 |
| Chrome hybrid | 1 | 594.8 [575.9–609.8] | 10.3 | 686.6 | 15 | 129 / 5786 |
| Obscura hybrid | 2 | 31.1 [30.9–31.3] | 10.5 | 40.1 | 1 | 119 / 135 |
| Chrome hybrid | 2 | 704.9 [695.3–745.5] | 10.5 | 836.2 | 19 | 129 / 6923 |
| Obscura pressure | 2 | 30.9 [30.8–31.2] | 10.5 | 40.0 | 1 | 119 / 135 |
| Chrome pressure | 2 | 717.8 [674.0–770.3] | 10.5 | 835.7 | 26 | 130 / 7213 |

### Time by operation

| Profile | C | Open ms | Seed ms | Export ms | View ms | Capture ms | Import ms | Done ms | Close ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 0.002 | 0.131 | 0.000 | 0.102 | 0.291 | 0.000 | 0.137 | 0.003 |
| HTTP | 2 | 0.001 | 0.170 | 0.000 | 0.123 | 0.315 | 0.000 | 0.142 | 0.002 |
| Obscura browser | 2 | 2.246 | 16.170 | 0.000 | 15.671 | 4.175 | 0.000 | 1.660 | 1.010 |
| Chrome browser | 2 | 183.351 | 66.708 | 0.000 | 41.339 | 61.407 | 0.000 | 5.592 | 12.685 |
| Obscura hybrid | 1 | 1.009 | 0.265 | 0.502 | 9.121 | 2.839 | 0.272 | 0.291 | 0.899 |
| Chrome hybrid | 1 | 109.105 | 0.468 | 4.495 | 29.129 | 7.392 | 0.589 | 0.331 | 7.708 |
| Obscura hybrid | 2 | 2.166 | 0.284 | 1.710 | 17.126 | 6.376 | 0.365 | 0.303 | 1.130 |
| Chrome hybrid | 2 | 182.358 | 0.506 | 11.405 | 45.548 | 63.371 | 2.580 | 0.472 | 10.216 |
| Obscura pressure | 2 | 1.511 | 0.281 | 1.747 | 16.312 | 4.661 | 0.428 | 0.330 | 1.109 |
| Chrome pressure | 2 | 190.467 | 0.500 | 10.906 | 46.716 | 66.326 | 2.760 | 0.482 | 11.975 |

### Accounting checks

| Profile | C | Controller CPU ms/flow | Fixture CPU ms/flow | Observer CPU ms/flow | Controller MiB warm → stopped | Handles warm → stopped | Browser MiB warm → idle |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 0.008 | 0.011 | 0.000 | 8.4 → 8.7 | 110 → 108 | 0.0 → 0.0 |
| HTTP | 2 | 0.004 | 0.000 | 0.000 | 8.6 → 9.0 | 112 → 108 | 0.0 → 0.0 |
| Obscura browser | 2 | 0.244 | 0.000 | 0.000 | 9.7 → 9.9 | 117 → 111 | 32.2 → 32.9 |
| Chrome browser | 2 | 1.221 | 0.244 | 2.686 | 9.8 → 10.0 | 120 → 115 | 558.9 → 530.0 |
| Obscura hybrid | 1 | 0.000 | 0.000 | 0.000 | 9.9 → 9.9 | 118 → 111 | 29.3 → 30.0 |
| Chrome hybrid | 1 | 0.732 | 0.000 | 1.465 | 10.0 → 10.0 | 121 → 115 | 483.1 → 511.1 |
| Obscura hybrid | 2 | 0.000 | 0.244 | 0.000 | 10.1 → 10.1 | 119 → 111 | 32.0 → 32.8 |
| Chrome hybrid | 2 | 0.977 | 0.000 | 2.197 | 10.2 → 10.1 | 122 → 115 | 490.1 → 533.1 |
| Obscura pressure | 2 | 0.244 | 0.244 | 0.000 | 10.1 → 10.1 | 119 → 111 | 32.0 → 32.7 |
| Chrome pressure | 2 | 1.465 | 0.244 | 5.127 | 10.1 → 10.1 | 121 → 115 | 494.5 → 517.6 |

50 batches, 43,520 verified flows, 174,080 checked exchanges and 640 intentional secondary-queue drops. No failed flows or remaining browser children at the shutdown checks.

4,710 group samples, 1,103 process-read races and 0 sampling permission denials.
0 missed process cycle queries.
6 batches with zero recorded job CPU time.

## Linux under WSL2

### End-to-end results

| Profile | C | Flows/s | First ms | p50 ms | p95 ms | Group CPU ms/flow |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 777.56 [724.65–860.13] | 3.16 | 1.05 | 1.64 [1.44–2.27] | 0.948 [0.839–1.009] |
| HTTP | 2 | 1680.90 [1523.96–1787.97] | 3.11 | 1.07 | 1.40 [1.36–1.77] | 0.637 [0.593–0.695] |
| Obscura browser | 2 | 48.54 [13.37–52.72] | 104.30 | 40.50 | 46.09 [40.22–782.14] | 24.742 [22.737–53.452] |
| Chrome browser | 2 | 4.27 [3.84–4.76] | 544.06 | 441.58 | 602.62 [528.04–859.84] | 1153.570 [1047.687–1250.586] |
| Extension browser | 2 | 46.68 [39.22–47.33] | 104.75 | 41.70 | 54.50 [48.59–64.52] | 26.152 [25.802–31.304] |
| Obscura hybrid | 1 | 49.13 [37.34–61.36] | 328.17 | 19.49 | 25.34 [18.59–45.16] | 21.591 [16.856–28.306] |
| Chrome hybrid | 1 | 5.01 [4.03–5.71] | 726.76 | 191.49 | 263.18 [249.77–410.64] | 876.188 [760.171–1072.297] |
| Extension hybrid | 1 | 52.44 [38.05–60.68] | 71.90 | 18.35 | 22.90 [20.27–51.78] | 20.418 [17.532–27.918] |
| Obscura hybrid | 2 | 69.40 [65.23–81.36] | 84.45 | 25.84 | 37.16 [26.33–46.09] | 18.609 [15.736–19.671] |
| Chrome hybrid | 2 | 4.97 [3.74–5.85] | 582.37 | 382.66 | 529.09 [381.25–900.08] | 1003.327 [800.473–1349.553] |
| Extension hybrid | 2 | 58.94 [54.75–73.49] | 102.28 | 30.49 | 41.71 [29.85–57.74] | 22.413 [17.598–24.297] |
| Obscura pressure | 2 | 73.68 [33.10–75.63] | 71.31 | 25.95 | 36.20 [30.63–89.09] | 17.655 [16.901–36.806] |
| Chrome pressure | 2 | 5.75 [3.11–6.21] | 580.46 | 341.95 | 425.53 [387.40–915.29] | 878.319 [771.707–1691.853] |
| Extension pressure | 2 | 72.34 [64.64–77.75] | 94.47 | 26.93 | 30.01 [27.06–64.76] | 18.308 [16.613–20.480] |

### Memory and processes

| Profile | C | Group peak MiB | Controller RSS MiB | Browser RSS MiB | Browser PSS MiB | Max children | Max controller / browser handles |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 2.6 [2.3–2.7] | 8.6 | 0.0 | — | 0 | 11 / 0 |
| HTTP | 2 | 3.6 [3.3–3.8] | 9.2 | 0.0 | — | 0 | 13 / 0 |
| Obscura browser | 2 | 20.1 [19.9–20.6] | 8.8 | 43.6 | 39.5 | 1 | 11 / 26 |
| Chrome browser | 2 | 588.4 [534.6–632.6] | 8.4 | 1963.6 | 808.9 | 20 | 12 / 885 |
| Extension browser | 2 | 20.4 [20.3–20.5] | 8.8 | 48.6 | 44.6 | 1 | 11 / 26 |
| Obscura hybrid | 1 | 15.1 [14.9–15.2] | 8.5 | 37.7 | 35.3 | 1 | 12 / 25 |
| Chrome hybrid | 1 | 500.6 [484.1–544.6] | 8.1 | 1679.5 | 710.9 | 17 | 13 / 775 |
| Extension hybrid | 1 | 15.4 [15.1–15.7] | 8.4 | 42.7 | 40.4 | 1 | 12 / 25 |
| Obscura hybrid | 2 | 19.8 [19.6–20.0] | 8.9 | 43.4 | 39.5 | 1 | 13 / 25 |
| Chrome hybrid | 2 | 560.4 [541.0–688.9] | 8.1 | 1910.5 | 766.4 | 20 | 13 / 964 |
| Extension hybrid | 2 | 20.2 [20.1–20.6] | 8.9 | 48.3 | 44.3 | 1 | 13 / 25 |
| Obscura pressure | 2 | 19.9 [19.3–20.0] | 9.0 | 43.3 | 39.5 | 1 | 13 / 25 |
| Chrome pressure | 2 | 624.7 [544.0–673.5] | 8.5 | 1925.0 | 836.1 | 21 | 13 / 951 |
| Extension pressure | 2 | 19.9 [19.8–20.0] | 9.0 | 48.3 | 44.3 | 1 | 13 / 25 |

### Time by operation

| Profile | C | Open ms | Seed ms | Export ms | View ms | Capture ms | Import ms | Done ms | Close ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 0.001 | 0.243 | 0.000 | 0.187 | 0.459 | 0.000 | 0.251 | 0.002 |
| HTTP | 2 | 0.001 | 0.251 | 0.000 | 0.218 | 0.394 | 0.000 | 0.231 | 0.002 |
| Obscura browser | 2 | 2.686 | 15.196 | 0.000 | 15.414 | 4.946 | 0.000 | 1.916 | 1.092 |
| Chrome browser | 2 | 204.698 | 112.256 | 0.000 | 69.319 | 43.822 | 0.000 | 16.155 | 17.455 |
| Extension browser | 2 | 2.661 | 15.840 | 0.000 | 15.775 | 5.208 | 0.000 | 2.198 | 1.205 |
| Obscura hybrid | 1 | 2.231 | 0.363 | 1.231 | 10.122 | 4.228 | 0.496 | 0.370 | 1.161 |
| Chrome hybrid | 1 | 120.432 | 0.495 | 6.408 | 47.061 | 14.275 | 1.038 | 0.473 | 9.056 |
| Extension hybrid | 1 | 2.138 | 0.331 | 1.147 | 9.373 | 4.074 | 0.461 | 0.340 | 1.107 |
| Obscura hybrid | 2 | 2.518 | 0.331 | 3.109 | 14.627 | 5.510 | 0.540 | 0.338 | 1.078 |
| Chrome hybrid | 2 | 176.504 | 0.600 | 44.088 | 74.155 | 71.582 | 5.394 | 0.521 | 12.229 |
| Extension hybrid | 2 | 2.939 | 0.361 | 4.317 | 16.495 | 7.035 | 0.707 | 0.403 | 1.329 |
| Obscura pressure | 2 | 2.333 | 0.322 | 3.773 | 13.757 | 5.117 | 0.545 | 0.339 | 1.035 |
| Chrome pressure | 2 | 163.789 | 0.529 | 37.866 | 67.665 | 60.925 | 6.722 | 0.512 | 10.878 |
| Extension pressure | 2 | 2.317 | 0.322 | 3.357 | 13.892 | 5.646 | 0.532 | 0.330 | 1.100 |

### Accounting checks

| Profile | C | Controller CPU ms/flow | Fixture CPU ms/flow | Observer CPU ms/flow | Controller MiB warm → stopped | Handles warm → stopped | Browser MiB warm → idle |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTP | 1 | 0.947 | 0.464 | 0.012 | 8.0 → 8.2 | 10 → 9 | 0.0 → 0.0 |
| HTTP | 2 | 0.637 | 0.396 | 0.005 | 8.1 → 8.8 | 11 → 9 | 0.0 → 0.0 |
| Obscura browser | 2 | 3.750 | 0.781 | 0.684 | 8.4 → 8.3 | 11 → 9 | 38.5 → 38.9 |
| Chrome browser | 2 | 10.625 | 1.719 | 124.187 | 8.1 → 8.2 | 11 → 9 | 1194.8 → 1413.5 |
| Extension browser | 2 | 3.906 | 0.781 | 0.840 | 8.4 → 8.3 | 11 → 9 | 43.5 → 44.0 |
| Obscura hybrid | 1 | 5.312 | 0.781 | 0.697 | 8.2 → 8.3 | 12 → 9 | 34.8 → 35.2 |
| Chrome hybrid | 1 | 9.844 | 1.406 | 103.951 | 8.0 → 7.9 | 12 → 9 | 1037.9 → 1359.8 |
| Extension hybrid | 1 | 4.688 | 0.781 | 0.671 | 8.2 → 8.2 | 12 → 9 | 39.8 → 40.1 |
| Obscura hybrid | 2 | 4.062 | 0.781 | 0.529 | 8.4 → 8.4 | 13 → 9 | 38.0 → 38.9 |
| Chrome hybrid | 2 | 9.531 | 1.719 | 109.850 | 8.1 → 8.0 | 13 → 9 | 1189.1 → 1410.3 |
| Extension hybrid | 2 | 4.844 | 0.938 | 0.782 | 8.4 → 8.4 | 13 → 9 | 43.0 → 43.7 |
| Obscura pressure | 2 | 4.219 | 0.781 | 0.490 | 8.5 → 8.6 | 13 → 9 | 38.1 → 38.7 |
| Chrome pressure | 2 | 9.219 | 1.406 | 88.948 | 8.2 → 8.3 | 13 → 9 | 1190.6 → 1401.9 |
| Extension pressure | 2 | 4.375 | 0.781 | 0.517 | 8.6 → 8.7 | 13 → 9 | 43.1 → 43.8 |

70 batches, 44,800 verified flows, 179,200 checked exchanges and 960 intentional secondary-queue drops. No failed flows or remaining browser children at the shutdown checks.

6,052 group samples, 250 process-read races and 2,035 sampling permission denials.
3,830 complete browser PSS samples.

## Repeated-use checkpoints

Each cell shows warmup, block 8, block 16 and shutdown, in that order. Flow totals exclude warmup. RSS is sampled at idle checkpoints. Handles are file descriptors on Linux.

### Windows repeated use

| Profile | Flows | Controller MiB | Controller handles | Browser MiB | Browser handles | Children |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Direct | 32768 | 8.0 → 9.1 → 8.8 → 8.5 | 112 → 113 → 113 → 108 | 0.0 → 0.0 → 0.0 → 0.0 | 0 → 0 → 0 → 0 | 0 → 0 → 0 → 0 |
| Obscura | 512 | 9.6 → 9.9 → 10.0 → 9.7 | 119 → 119 → 119 → 111 | 43.0 → 46.2 → 46.5 → 0.0 | 128 → 128 → 128 → 0 | 1 → 1 → 1 → 0 |
| Chrome | 512 | 9.8 → 10.0 → 10.2 → 9.9 | 122 → 122 → 122 → 114 | 486.3 → 433.6 → 441.5 → 0.0 | 3978 → 3740 → 3752 → 0 | 10 → 7 → 7 → 0 |

### Linux under WSL2 repeated use

| Profile | Flows | Controller MiB | Controller handles | Browser MiB | Browser handles | Children |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Direct | 32768 | 7.9 → 9.4 → 9.4 → 9.4 | 11 → 13 → 13 → 9 | 0.0 → 0.0 → 0.0 → 0.0 | 0 → 0 → 0 → 0 | 0 → 0 → 0 → 0 |
| Obscura | 512 | 8.5 → 9.2 → 9.1 → 8.6 | 12 → 13 → 13 → 9 | 37.7 → 38.0 → 38.2 → 0.0 | 23 → 23 → 23 → 0 | 1 → 1 → 1 → 0 |
| Chrome | 512 | 8.4 → 8.5 → 8.8 → 8.6 | 12 → 13 → 13 → 9 | 1171.9 → 1352.6 → 1520.8 → 0.0 | 511 → 451 → 600 → 0 | 14 → 12 → 12 → 0 |
| Extension | 512 | 8.4 → 9.0 → 9.4 → 8.8 | 13 → 13 → 13 → 9 | 42.8 → 43.4 → 43.5 → 0.0 | 23 → 23 → 23 → 0 | 1 → 1 → 1 → 0 |

## Sensitivity to sampling

Five two-session hybrid pairs per profile, with 64 flows per side. The percentage is the median of paired rate changes, with the minimum and maximum in brackets. Observer CPU is CPU seconds per second of measured work. Windows CPU times can be underreported.

| Platform | Engine | Sampled flows/s | Control flows/s | Change % | Observer CPU sampled / control |
| --- | --- | ---: | ---: | ---: | ---: |
| Windows | Obscura | 81.73 | 79.36 | +1.18 [-2.59 to +10.73] | 0.000 / 0.000 |
| Windows | Chrome | 6.42 | 6.64 | -0.44 [-11.05 to +7.14] | 0.010 / 0.000 |
| Linux under WSL2 | Obscura | 55.18 | 67.08 | -20.64 [-38.70 to +19.50] | 0.040 / 0.003 |
| Linux under WSL2 | Chrome | 3.73 | 4.03 | +0.63 [-8.98 to +15.48] | 0.530 / 0.003 |
| Linux under WSL2 | Extension | 64.86 | 62.72 | +3.41 [-6.97 to +7.57] | 0.041 / 0.002 |
