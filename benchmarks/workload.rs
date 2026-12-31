//! A checked workload for the external process-tree sampler. See benchmarks/README.md.

mod site;
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines, Stdin},
    task::JoinSet,
};
use umbrarum::{
    Browser, Capture, Client, Context, Engine, HttpSession, HybridSession, Method, Page, Result,
    Url,
};

const SIZE: usize = 65536;
const FETCH: &str = r#"async id=>{
    const r=await fetch('/data/ticket-'+id,{method:'POST',body:id});
    const match=r.status===200 && (await r.text())===id.padEnd(65535,'a')+'z';
    document.querySelector('output').textContent=match?'verified':'invalid';
    return match;
}"#;
type Commands = Lines<BufReader<Stdin>>;

fn document(id: &str) -> String {
    format!("<!doctype html><meta charset=utf-8><main>{id}</main><output></output>")
}
fn payload(id: &str) -> String {
    let mut body = String::with_capacity(SIZE);
    body.push_str(id);
    body.extend(std::iter::repeat_n('a', SIZE - id.len() - 1));
    body.push('z');
    body
}
fn valid(data: &[u8], id: &str) -> bool {
    data.len() == SIZE
        && data.starts_with(id.as_bytes())
        && data[SIZE - 1] == b'z'
        && data[id.len()..SIZE - 1].iter().all(|c| *c == b'a')
}
fn emit(item: Value) {
    println!("{item}");
    std::io::stdout().flush().unwrap();
}

async fn wait(commands: &mut Commands, name: &str) {
    assert_eq!(commands.next_line().await.unwrap().as_deref(), Some(name));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Http,
    Browser,
    Hybrid,
    Pressure,
}

struct Run {
    origin: String,
    client: Option<Client>,
    browser: Option<Browser>,
    mode: Mode,
}

enum Session {
    Http(HttpSession),
    Browser(Context, Page),
    Hybrid(HybridSession),
}

impl Session {
    fn http(&self) -> Option<&HttpSession> {
        match self {
            Self::Http(h) => Some(h),
            Self::Hybrid(h) => Some(h.http()),
            Self::Browser(..) => None,
        }
    }
    fn page(&self) -> Option<&Page> {
        match self {
            Self::Http(_) => None,
            Self::Hybrid(h) => Some(h.page()),
            Self::Browser(_, p) => Some(p),
        }
    }
    async fn close(self) -> Result<()> {
        match self {
            Self::Http(h) => {
                h.close();
                Ok(())
            }
            Self::Browser(ctx, _) => ctx.close().await,
            Self::Hybrid(h) => h.close().await,
        }
    }
}

struct Sample {
    micros: u64,
    stages: [u64; 8],
    drops: u64,
    reserved: usize,
}

impl Run {
    async fn open(&self) -> Result<Session> {
        match (&self.client, &self.browser) {
            (Some(c), None) => Ok(Session::Http(c.session())),
            (None, Some(b)) => {
                let ctx = b.new_context().await?;
                let tab = ctx.new_page().await?;
                Ok(Session::Browser(ctx, tab))
            }
            (Some(c), Some(b)) => Ok(Session::Hybrid(HybridSession::new(c, b).await?)),
            _ => unreachable!(),
        }
    }

    async fn flow(&self, ticket: usize) -> Result<Sample> {
        let begin = Instant::now();
        let mut stages = [0; 8];
        let mut previous = begin;
        let mut mark = |n: usize| {
            let stamp = Instant::now();
            stages[n] = stamp.duration_since(previous).as_nanos() as u64;
            previous = stamp;
        };
        let id = ticket.to_string();
        let endpoint = |name: &str| format!("{}/{name}/ticket-{id}", self.origin);
        let session = self.open().await?;
        mark(0);
        if let Some(h) = session.http() {
            let r = h.get(endpoint("seed")).send().await?;
            assert_eq!(r.status(), 200);
            assert!(r.cookie_issues().is_empty());
            assert_eq!(r.text().await?, document(&id));
        } else {
            let p = session.page().unwrap();
            assert_eq!(p.navigate(endpoint("seed")).await?.status, Some(200));
            assert_eq!(p.locator("main").text().await?, id);
        }
        mark(1);
        if let Session::Hybrid(h) = &session {
            assert_eq!(h.to_browser(endpoint("view")).await?.copied, 1);
        }
        mark(2);
        let mut drops = 0;
        let mut reserved = 0;
        if let Some(p) = session.page() {
            let slow = if self.mode == Mode::Pressure {
                Some(
                    p.subscribe(
                        Capture::default()
                            .url_contains(format!("/ticket-{id}"))
                            .metadata_only()
                            .capacity(1)
                            .expected(2)
                            .retained_bytes(65536),
                    )?,
                )
            } else {
                None
            };
            assert_eq!(p.navigate(endpoint("view")).await?.status, Some(200));
            assert_eq!(p.locator("main").text().await?, id);
            mark(3);
            let mut cap = p.subscribe(
                Capture::default()
                    .method(Method::POST)
                    .url_contains(endpoint("data"))
                    .body_limit(SIZE)
                    .retained_bytes(2 * SIZE)
                    .capacity(2)
                    .expected(1),
            )?;
            assert!(p.evaluate_with::<bool>(FETCH, &id).await?);
            let record = cap.next().await?;
            assert_eq!(record.response.as_ref().unwrap().status, 200);
            assert!(valid(record.body.value().unwrap(), &id));
            assert_eq!(p.locator("output").text().await?, "verified");
            let result = cap.stop().await?;
            assert!(result.is_complete());
            reserved = result.stats.peak_retained_bytes;
            assert!(reserved <= 2 * SIZE);
            if let Some(sub) = slow {
                let r = sub.stop().await?;
                assert!(!r.is_complete());
                assert_eq!(
                    (r.stats.matched, r.stats.recorded, r.stats.lost_records),
                    (2, 1, 1)
                );
                assert_eq!(
                    (
                        r.stats.lost_events,
                        r.stats.pending_reads,
                        r.stats.unfinished
                    ),
                    (0, 0, 0)
                );
                assert!(r.stats.peak_retained_bytes <= 65536);
                drops = r.stats.lost_records;
            }
        } else {
            let h = session.http().unwrap();
            let r = h.get(endpoint("view")).send().await?;
            assert_eq!(r.status(), 200);
            assert_eq!(r.text().await?, document(&id));
            mark(3);
            let r = h.post(endpoint("data")).body(id.clone()).send().await?;
            assert_eq!(r.status(), 200);
            assert!(r.cookie_issues().is_empty());
            assert!(valid(&r.bytes().await?, &id));
        }
        mark(4);
        if let Session::Hybrid(h) = &session {
            let r = h.to_http(endpoint("done")).await?;
            assert_eq!((r.copied, r.unchanged), (1, 1));
        }
        mark(5);
        let output = if let Some(h) = session.http() {
            let r = h.get(endpoint("done")).send().await?;
            assert_eq!(r.status(), 200);
            r.text().await?
        } else {
            session.page().unwrap().evaluate_with::<String>(
                "async id=>{const r=await fetch('/done/ticket-'+id);return r.status===200?await r.text():'failed'}",&id).await?
        };
        assert_eq!(output, format!("checked:{id}"));
        mark(6);
        session.close().await?;
        mark(7);
        Ok(Sample {
            micros: begin.elapsed().as_micros() as u64,
            stages,
            drops,
            reserved,
        })
    }

    async fn batch(self: &Arc<Self>, first: usize, n: usize, concurrency: usize) -> Result<Value> {
        let mut set = JoinSet::new();
        let mut latency = Vec::with_capacity(n);
        let mut stages = [0u64; 8];
        let mut drops = 0;
        let mut peak = 0;
        let mut started = 0;
        let begin = Instant::now();
        while latency.len() < n {
            while set.len() < concurrency && started < n {
                let task = self.clone();
                let id = first + started;
                set.spawn(async move { task.flow(id).await });
                started += 1;
            }
            let sample = set
                .join_next()
                .await
                .unwrap()
                .expect("checked workload panicked")?;
            latency.push(sample.micros);
            for (sum, ns) in stages.iter_mut().zip(sample.stages) {
                *sum += ns;
            }
            drops += sample.drops;
            peak = peak.max(sample.reserved);
        }
        let nanos = begin.elapsed().as_nanos() as u64;
        assert_eq!(latency.len(), n);
        assert!(set.is_empty());
        assert_eq!(
            drops,
            if self.mode == Mode::Pressure {
                n as u64
            } else {
                0
            }
        );
        latency.sort_unstable();
        let q = |pct: usize| latency[(pct * n).div_ceil(100) - 1];
        Ok(
            json!({"phase":"measured","results":n,"errors":0,"p50_us":q(50),"p95_us":q(95),"max_us":q(100),
            "elapsed_ns":nanos,"stages_ns":stages,"reported_drops":drops,"peak_reserved":peak,
            "checked_bytes":n*SIZE}),
        )
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let mut commands = BufReader::new(tokio::io::stdin()).lines();
    let args = std::env::args().collect::<Vec<_>>();
    if args.len() == 2 && args[1] == "site" {
        site::run(commands).await;
        return Ok(());
    }
    assert!(matches!(args.len(), 6 | 7), "use a benchmark driver");
    let origin = Url::parse(&args[1]).unwrap();
    assert_eq!(origin.scheme(), "http");
    assert_eq!(origin.host_str(), Some("127.0.0.1"));
    assert!(origin.port().is_some());
    let mode = match args[2].as_str() {
        "http" => Mode::Http,
        "browser" => Mode::Browser,
        "hybrid" => Mode::Hybrid,
        "pressure" => Mode::Pressure,
        _ => panic!("invalid mode"),
    };
    let c = args[4].parse::<usize>().unwrap();
    let n = args[5].parse::<usize>().unwrap();
    assert!((1..=16).contains(&c) && (c..=1_000_000).contains(&n));
    let blocks = args.get(6).map_or(1, |s| s.parse::<usize>().unwrap());
    assert!((1..=1_000_000 / n).contains(&blocks));
    emit(json!({"phase":"ready","pid":std::process::id()}));
    wait(&mut commands, "start").await;
    let start = Instant::now();
    let client = if mode != Mode::Browser {
        Some(Client::new()?)
    } else {
        None
    };
    let browser = if mode != Mode::Http {
        let (engine, key) = match args[3].as_str() {
            "obscura" => (Engine::Obscura, "OBSCURA"),
            "patched" => (Engine::Obscura, "OBSCURA_PATCHED"),
            "chrome" => (Engine::Chrome, "CHROME"),
            _ => panic!("invalid browser"),
        };
        let plan = Browser::builder()
            .executable(engine, std::env::var_os(key).expect("engine path"))
            .pin(engine)
            .allow_private_network(true)
            .timeout(Duration::from_secs(15));
        let plan = if args[3] == "patched" {
            plan.obscura_extension()
        } else {
            plan
        };
        Some(plan.connect().await?)
    } else {
        None
    };
    let run = Arc::new(Run {
        origin: origin.origin().ascii_serialization(),
        client,
        browser,
        mode,
    });
    run.flow(1).await?;
    let cold = start.elapsed().as_micros() as u64;
    let _warm = run.batch(2, 2 * c, c).await?;
    emit(
        json!({"phase":"warm","first_us":cold,"count":1+2*c,"browser_pid":run.browser.as_ref().and_then(Browser::process_id)}),
    );
    for block in 0..blocks {
        wait(&mut commands, "run").await;
        let result = run.batch(2 + 2 * c + block * n, n, c).await?;
        emit(result);
    }
    wait(&mut commands, "stop").await;
    if let Some(b) = &run.browser {
        b.close().await?;
    }
    drop(run);
    emit(json!({"phase":"stopped"}));
    wait(&mut commands, "exit").await;
    Ok(())
}
