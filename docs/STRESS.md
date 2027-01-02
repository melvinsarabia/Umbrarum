# Concurrent tabs and HTTP requests

Each client ran once per concurrency level for 30 seconds in a fresh
process. The Linux machine had nine logical CPUs and 9.7 GiB of memory.
The server listened on loopback and waited 25 ms before each response.

These measurements predate the current changes. The test report did not
identify the source revision or include raw samples. The results describe
one machine and one workload. They cannot establish a speedup between
releases.

## Comparing clients at the same load

The charts compare all clients at 16 browser tabs and 64 HTTP workers.
Umbrarum recorded its highest average rates at those settings. Other
clients may peak at different loads. Each chart starts at zero and uses
its own scale.

<p align="center">
  <picture>
    <source media="(max-width: 672px)" srcset="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/throughput-narrow.png">
    <img width="816" src="https://raw.githubusercontent.com/melvinsarabia/Umbrarum/main/assets/throughput.png" alt="In 30 seconds, Umbrarum averaged 115.4 verified pages per second at 16 tabs and 2,463.8 verified requests per second at 64 workers. The tables below list all clients and failures.">
  </picture>
</p>

| Browser client (16 tabs) | Pages per second | Engine | Failed attempts |
| --- | ---: | --- | ---: |
| Umbrarum | 115.4 | Chrome Headless Shell 145 | 0 of 3,478 |
| DrissionPage | 111.7 | Chrome Headless Shell 145 | 0 of 3,368 |
| Patchright | 55.2 | Chrome Headless Shell 145 | 2 of 1,673 |
| Camoucat | 14.6 | Firefox 159 | 0 of 454 |

In the separate [one-minute check](#what-happened-after-30-seconds),
DrissionPage averaged 63.40 pages per second and Umbrarum averaged
60.52. All three Chrome clients had at least one ten-second interval
without a verified page. The short runs do not establish a sustained lead.

| HTTP client (64 workers) | Requests per second | Failed attempts |
| --- | ---: | ---: |
| Umbrarum | 2,463.8 | 0 of 73,977 |
| curl_cffi | 2,314.5 | 0 of 69,499 |
| rnet | 2,238.8 | 0 of 67,229 |
| SessionPage | 844.2 | 0 of 25,390 |

These HTTP clients fetched the same 4 KiB response over unencrypted
HTTP/1.1. This comparison measures the whole client on a local connection.
It does not measure HTTPS or HTTP/2 performance.

## Browser

Each Chrome Headless Shell 145 tab loaded a local HTML page. JavaScript
created 500 elements. The client checked the page ID and the calculated sum.

| Tabs | Pages per second | Slowest 10 seconds | p95 latency | Peak memory | Failed attempts |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 16 | 115.4 | 103.5 | 204.7 ms | 7,832 MiB | 0 of 3,478 |
| 32 | 107.0 | 90.2 | 518.9 ms | 6,897 MiB | 0 of 3,243 |
| 64 | 98.5 | 91.4 | 949.8 ms | 6,199 MiB | 0 of 3,020 |

Increasing the tab count reduced throughput and increased latency.
The 16-tab run had the highest mean and the highest minimum interval rate.

### What happened after 30 seconds

A separate run restarted the browser with 16 tabs. It averaged **60.52
pages per second** over a minute. Peak process-tree memory reached 7.80 GiB.
Of 3,663 attempts, 16 failed. No page finished in the final interval.

| Interval end | 10 s | 20 s | 30 s | 40 s | 50 s | 60 s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Verified pages per second | 101.8 | 87.5 | 91.1 | 80.2 | 2.5 | 0.0 |

The report does not establish what caused the stall or how much memory
the controller used on its own. For a long-running job, measure the
controller and browser processes separately. Check each interval for
progress. See [managing long-lived tabs](ENGINES.md#long-lived-tabs).

## HTTP client

Each worker fetched a 4 KiB response over unencrypted HTTP/1.1. The client
required status 200 and checked every byte.

| Workers | Requests per second | Slowest 10 seconds | p95 latency | Peak memory | Failed attempts |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 16 | 622.7 | 619.3 | 26.4 ms | 5.6 MiB | 0 of 18,697 |
| 32 | 1,244.9 | 1,241.1 | 26.6 ms | 6.5 MiB | 0 of 37,378 |
| 64 | 2,463.8 | 2,454.8 | 27.1 ms | 7.8 MiB | 0 of 73,977 |

With one outstanding request per worker, the delay alone limits 64 workers
to 2,560 requests per second. The measured mean reached about 96% of that
limit. This test leaves little room to distinguish client overhead. HTTPS,
HTTP/2 and sustained HTTP throughput need separate measurements.

## How to read the results

- Mean rates count work verified within the load window. Only the mean
  determines the bar length, with the highest mean at full width.
- The slowest interval shows the lowest verified rate per second in a
  ten-second interval. Latency and failure counts include requests that
  finished after the cutoff. Dividing all attempts by the duration gives a
  different rate.
- Memory samples cover the client process tree about once per second.
  They exclude the server and monitor. A sampled peak can miss a brief spike.

The [four-request benchmark](PERFORMANCE.md) measures a different task.
It includes cookies, a POST and session setup. Follow its
[reproduction instructions](../benchmarks/README.md) to compare revisions.
