//! Open one HTTP(S) URL in a fresh, visible Chrome session.
use std::{env, error::Error, ffi::OsString, process::ExitCode, time::Duration};
use umbrarum::{Browser, CancellationToken, Page, Url};

const USAGE: &str = "Usage: umbrarum-open <http(s)://URL>\n\
    Open a temporary Chrome window. Set CHROME to override the installed executable.\n\
    Close the tab or press Ctrl+C to end this session.";
const INVALID: &str = "Expected an absolute HTTP or HTTPS URL without credentials.";

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Url>, &'static str> {
    let arg = args.next().ok_or(USAGE)?;
    if args.next().is_some() {
        return Err(USAGE);
    }
    let text = arg.to_str().ok_or(INVALID)?;
    if matches!(text, "-h" | "--help") {
        return Ok(None);
    }
    let (scheme, rest) = text.split_once("://").ok_or(INVALID)?;
    let url = Url::parse(text).map_err(|_| INVALID)?;
    if !matches!(url.scheme(), "http" | "https")
        || !scheme.eq_ignore_ascii_case(url.scheme())
        || rest.starts_with(['/', '\\'])
        || text.chars().any(char::is_control)
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(INVALID);
    }
    Ok(Some(url))
}

async fn visit(page: &Page, url: &Url) -> umbrarum::Result<()> {
    let result = tokio::select! {
        biased;
        closed = page.wait_closed() => return closed,
        result = page.navigate(url) => result,
    };
    match result {
        Ok(navigation) => {
            if let Some(status) = navigation.status {
                println!("HTTP {status}");
            }
            page.wait_closed().await
        }
        Err(error) => resolve_load_error(error, page.wait_closed()).await,
    }
}

// Closing a tab can abort its transfer more than half a second before
// DevTools reports the detach. A disconnect alone cannot confirm closure.
async fn resolve_load_error(
    error: umbrarum::Error,
    closed: impl Future<Output = umbrarum::Result<()>>,
) -> umbrarum::Result<()> {
    match tokio::time::timeout(Duration::from_secs(2), closed).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(error),
    }
}

async fn open(browser: &Browser, url: &Url) -> umbrarum::Result<()> {
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    println!("Close the tab or press Ctrl+C to exit.");
    visit(&page, url).await
}

#[tokio::main(flavor = "current_thread")]
async fn run() -> Result<(), Box<dyn Error>> {
    let Some(url) = parse(env::args_os().skip(1))? else {
        println!("{USAGE}");
        return Ok(());
    };
    let cancel = CancellationToken::new();
    let launch = Browser::builder()
        .discover_chrome()?
        .chrome_headless(false)
        .chrome_startup_window(false)
        .cancellation(cancel.clone())
        .connect();
    tokio::pin!(launch);
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    let browser = tokio::select! {
        biased;
        signal = &mut interrupt => {
            cancel.cancel();
            match launch.await {
                Ok(started) => started.close().await?,
                Err(umbrarum::Error::Cancelled(_)) => (),
                Err(error) => return Err(error.into()),
            }
            return Ok(signal?);
        }
        result = &mut launch => result?,
    };
    let result: Result<(), Box<dyn Error>> = tokio::select! {
        signal = interrupt => signal.map_err(Into::into),
        result = open(&browser, &url) => result.map_err(Into::into),
    };
    browser.close().await?;
    result
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn only_a_confirmed_close_can_supersede_a_load_error() {
        use umbrarum::Error as LoadError;

        let failure = LoadError::Timeout("document load");
        let delayed_close = async {
            tokio::time::sleep(Duration::from_millis(700)).await;
            Ok(())
        };
        assert!(
            resolve_load_error(failure.clone(), delayed_close)
                .await
                .is_ok()
        );
        let disconnected = async { Err(LoadError::Closed("connection")) };
        assert!(matches!(
            resolve_load_error(failure.clone(), disconnected).await,
            Err(LoadError::Timeout("document load"))
        ));
        let start = tokio::time::Instant::now();
        assert!(matches!(
            resolve_load_error(failure, std::future::pending()).await,
            Err(LoadError::Timeout("document load"))
        ));
        assert_eq!(start.elapsed(), Duration::from_secs(2));
    }

    fn read(input: &[&str]) -> Result<Option<Url>, &'static str> {
        parse(input.iter().map(OsString::from))
    }
    #[test]
    fn help_and_url_preserve_input_boundaries() {
        assert_eq!(read(&["--help"]), Ok(None));
        assert_eq!(
            read(&["HTTP://example.org/a%20b?a=1&b=2#last"])
                .unwrap()
                .unwrap()
                .as_str(),
            "http://example.org/a%20b?a=1&b=2#last"
        );
        assert_eq!(read(&[]), Err(USAGE));
        assert_eq!(read(&["https://example.org", "--other"]), Err(USAGE));
    }
    #[test]
    fn invalid_input_fails_before_discovery_without_echoing_secrets() {
        for bad in [
            "file:///tmp/local",
            "--flag",
            "example.org",
            "http:example.org",
            "http:///host",
            "https://user:secret@127.0.0.1/",
            "https://a.\norg",
            "javascript:alert(1)",
        ] {
            assert_eq!(read(&[bad]), Err(INVALID));
        }
    }
}
