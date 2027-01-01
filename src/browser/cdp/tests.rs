use super::*;
use crate::{Browser, Capture, Engine, Page};

fn idle(browser: &Browser) -> bool {
    let state = &browser.0.conn.0.state;
    lock(&browser.0.contexts).is_empty()
        && lock(&state.pending).is_empty()
        // Listener queues are owned by their session.
        && lock(&state.sessions).is_empty()
        && state.slots.available_permits() == MAX_PENDING
        && state.bytes.available_permits() == COMMAND_BUDGET
        && state.replies.available_permits() == REPLY_BUDGET
}

async fn contexts(browser: &Browser) -> Result<Vec<String>> {
    let snapshot = browser
        .0
        .conn
        .cleanup("Target.getBrowserContexts", json!({}))
        .await?;
    let mut ids: Vec<String> = serde_json::from_value(snapshot["browserContextIds"].clone())
        .map_err(|_| Error::Unexpected("context IDs"))?;
    ids.sort();
    Ok(ids)
}

async fn check_session(page: &Page, value: usize) -> Result<()> {
    let data: usize = page
        .evaluate_with("n => globalThis.marker = n", &value)
        .await?;
    assert_eq!(data, value);
    Ok(())
}

async fn churn(engine: Engine, executable: &str, patched: bool) -> Result<()> {
    let mut plan = Browser::builder().executable(engine, std::env::var_os(executable).unwrap());
    if patched {
        plan = plan.obscura_extension();
    }
    let browser = plan.connect().await?;
    let initial = contexts(&browser).await?;
    assert!(idle(&browser));
    for pair in 0..16 {
        {
            let (a, b) = tokio::try_join!(browser.new_context(), browser.new_context())?;
            let (first, second) = tokio::try_join!(a.new_page(), b.new_page())?;
            assert_eq!(contexts(&browser).await?.len(), initial.len() + 2);
            let mut events = first.network_events(8, 64 << 10)?;
            let cancelled = first.subscribe(Capture::default().expected(0))?;
            let stopped = second.subscribe(Capture::default().expected(0))?;
            // Interrupt another observer by dropping its owner without a stop waiter.
            drop(second.subscribe(Capture::default())?);
            tokio::try_join!(
                check_session(&first, pair),
                check_session(&second, 100 + pair)
            )?;
            first.cancellation().cancel();
            assert!(matches!(events.next().await, Err(Error::Cancelled(_))));
            assert!(cancelled.stop().await?.interrupted);
            a.close().await?;
            assert_eq!(
                second.evaluate::<usize>("globalThis.marker").await?,
                100 + pair
            );
            assert!(stopped.stop().await?.is_complete());
            second.close().await?;
            b.close().await?;
        }
        // Dropped subscriptions release their tasks asynchronously. Give them
        // a bounded interval to relinquish the last session and byte permits.
        tokio::time::timeout(Duration::from_secs(3), async {
            while !idle(&browser) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("connection did not return to its idle resource counts");
        assert_eq!(contexts(&browser).await?, initial);
    }
    browser.close().await?;
    assert!(idle(&browser));
    assert!(lock(&browser.0.conn.0.tasks).is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "requires CHROME and a desktop display"]
async fn chrome_headed_first_tab_is_the_only_page_and_siblings_survive() -> Result<()> {
    async fn targets(browser: &Browser) -> Result<Vec<String>> {
        let snapshot = browser
            .0
            .conn
            .cleanup("Target.getTargets", json!({}))
            .await?;
        snapshot["targetInfos"]
            .as_array()
            .ok_or(Error::Unexpected("target list"))?
            .iter()
            .filter(|t| t["type"] == "page")
            .map(|t| super::super::id(t, "targetId"))
            .collect()
    }
    // Never let this test silently discover the user's ordinary Chrome.
    let explicit = std::env::var_os("CHROME").expect("set CHROME");
    assert!(std::path::Path::new(&explicit).is_absolute());
    let browser = Browser::builder()
        .discover_chrome()?
        .chrome_headless(false)
        .chrome_startup_window(false)
        .connect()
        .await?;
    let check = async {
        assert!(targets(&browser).await?.is_empty());
        let ctx = browser.new_context().await?;
        let first = ctx.new_page().await?;
        assert_eq!(targets(&browser).await?, [first.target()]);
        let second = ctx.new_page().await?;
        let both = targets(&browser).await?;
        assert_eq!(both.len(), 2);
        assert!(both.iter().any(|id| id == first.target()));
        assert!(both.iter().any(|id| id == second.target()));
        first.close().await?;
        tokio::time::timeout(Duration::from_secs(2), first.wait_closed())
            .await
            .unwrap()?;
        // Chrome may acknowledge close before getTargets drops the entry.
        // Only that specific retiring target may linger beside the sibling.
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                check_session(&second, 37).await?;
                let live = targets(&browser).await?;
                if live == [second.target()] {
                    return Ok(());
                }
                if live.len() != 2 || !both.iter().all(|id| live.contains(id)) {
                    return Err(Error::Unexpected("sibling or extra page during close"));
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .map_err(|_| Error::Unexpected("closed target still listed"))??;
        check_session(&second, 38).await?;
        assert!(
            tokio::time::timeout(Duration::from_millis(40), browser.wait_disconnected())
                .await
                .is_err()
        );
        browser.close().await
    }
    .await;
    browser.close().await?;
    tokio::time::timeout(Duration::from_secs(2), browser.wait_disconnected())
        .await
        .unwrap();
    assert_eq!(browser.process_id(), None);
    check
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CHROME"]
async fn chrome_repeated_cleanup() -> Result<()> {
    churn(Engine::Chrome, "CHROME", false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires OBSCURA"]
async fn obscura_repeated_cleanup() -> Result<()> {
    churn(Engine::Obscura, "OBSCURA", false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires OBSCURA_PATCHED"]
async fn extension_repeated_cleanup() -> Result<()> {
    churn(Engine::Obscura, "OBSCURA_PATCHED", true).await
}
