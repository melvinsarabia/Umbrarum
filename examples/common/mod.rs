//! Explicit executable selection for the local browser examples.
use umbrarum::{Browser, Engine, Error, Result};

pub async fn launch() -> Result<Browser> {
    let (engine, key) = match std::env::args().nth(1).as_deref() {
        None | Some("obscura") => (Engine::Obscura, "OBSCURA"),
        Some("chrome") => (Engine::Chrome, "CHROME"),
        Some("patched") => (Engine::Obscura, "OBSCURA_PATCHED"),
        _ => return Err(Error::Invalid("engine (use obscura, chrome or patched)")),
    };
    let executable = std::env::var_os(key).ok_or(Error::Invalid(key))?;
    // Only these disposable examples need access to a private loopback fixture.
    let mut builder = Browser::builder()
        .executable(engine, executable)
        .allow_private_network(true);
    if key == "OBSCURA_PATCHED" {
        builder = builder.obscura_extension();
    }
    builder.connect().await
}
