use super::*;
use crate::{Browser, Engine, NetworkEvent};
use std::time::Duration;

#[path = "../../../tests/support/mod.rs"]
mod support;

// Deliberately hold one protocol request. Disabling a different tab's filter
// must not cause it to reach the fixture before its own decision.
async fn cross_tab_pause(engine: Engine) -> Result<()> {
    let key = if engine == Engine::Chrome {
        "CHROME"
    } else {
        "OBSCURA"
    };
    let browser = Browser::builder()
        .executable(engine, std::env::var_os(key).unwrap())
        .allow_private_network(true)
        .timeout(Duration::from_secs(6))
        .connect()
        .await?;
    let site = support::Site::start().await;
    let context = browser.new_context().await?;
    let sibling = browser.new_context().await?;
    let one = context.new_page().await?;
    let two = sibling.new_page().await?;
    one.navigate(site.url("/catalog")).await?;
    let mut tap = one.interception_events(32, 65536)?;
    one.call(
        "Fetch.enable",
        json!({"patterns":[{"urlPattern":"*/blocked*","requestStage":"Request"}]}),
        one.deadline()?,
    )
    .await?;
    let other = two.filter_resources(&[Resource::Image]).await?;
    let action = one.evaluate::<u16>("fetch('/blocked').then(r=>r.status).catch(()=>0)");
    let control = async {
        let id = loop {
            if let NetworkEvent::Paused(p) = tap.next().await?
                && p.url.path() == "/blocked"
            {
                break p.id;
            }
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(site.counts.blocked.load(Ordering::SeqCst), 0);
        other.stop().await?;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(site.counts.blocked.load(Ordering::SeqCst), 0);
        one.call(
            "Fetch.failRequest",
            json!({"requestId":id,"errorReason":"BlockedByClient"}),
            one.deadline()?,
        )
        .await?;
        disable(&one).await
    };
    let (status, ()) = tokio::try_join!(action, control)?;
    assert_eq!(status, 0);
    assert_eq!(site.counts.blocked.load(Ordering::SeqCst), 0);
    assert_eq!(
        one.evaluate::<u16>("fetch('/blocked').then(r=>r.status)")
            .await?,
        200
    );
    assert_eq!(site.counts.blocked.load(Ordering::SeqCst), 1);
    browser.close().await
}

#[tokio::test]
#[ignore = "requires CHROME"]
async fn chrome_cross_tab_pause() -> Result<()> {
    cross_tab_pause(Engine::Chrome).await
}
#[tokio::test]
#[ignore = "requires OBSCURA"]
async fn obscura_cross_tab_pause() -> Result<()> {
    cross_tab_pause(Engine::Obscura).await
}
