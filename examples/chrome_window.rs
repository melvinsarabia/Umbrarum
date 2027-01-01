//! Open a local fixture in headed Chrome and save a viewport PNG to a new file.
#[path = "../tests/support/mod.rs"]
mod support;

use std::{env, error::Error, path::PathBuf, sync::atomic::Ordering};
use tokio::io::AsyncWriteExt;
use umbrarum::{Browser, Bytes, Capability, Engine, Result};

async fn capture(browser: &Browser, site: &support::Site) -> Result<Bytes> {
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    page.set_timezone("Asia/Kuala_Lumpur").await?;
    let nav = page.navigate(site.url("/catalog")).await?;
    assert_eq!(nav.status, Some(200));
    assert!(site.counts.visits.load(Ordering::SeqCst) > 0);
    page.locator("#term").fill("rust").await?;
    page.locator("#apply").click().await?;
    page.wait_for("document.querySelector('#result').textContent === 'rust'")
        .await?;

    let window = page.window_size().await?;
    let [width, height] = page
        .evaluate::<[u32; 2]>("[innerWidth, innerHeight]")
        .await?;
    let scale = page.evaluate::<f64>("devicePixelRatio").await?;
    println!(
        "Window {} x {}, viewport {width} x {height} CSS pixels, scale {scale}",
        window.width, window.height
    );
    page.screenshot().await
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::result::Result<(), Box<dyn Error>> {
    let chrome = env::var_os("CHROME").ok_or("set CHROME to the executable path")?;
    let output = PathBuf::from(env::args_os().nth(1).ok_or("supply a new PNG path")?);
    let site = support::Site::start().await;
    let browser = Browser::builder()
        .executable(Engine::Chrome, chrome)
        .chrome_headless(false)
        .chrome_startup_window(false)
        .chrome_window_size(1366, 768)
        .chrome_args(["--lang=en-US", "--force-device-scale-factor=1.5"])
        .require(Capability::TimeZone)
        .require(Capability::Screenshot)
        .require(Capability::WindowBounds)
        .connect()
        .await?;
    let result = capture(&browser, &site).await;
    browser.close().await?;
    let png = result?;
    let mut file = tokio::fs::File::create_new(&output).await?;
    file.write_all(&png).await?;
    file.flush().await?;
    println!("Saved {} bytes to {}", png.len(), output.display());
    Ok(())
}
