use super::*;

fn chrome() -> BrowserBuilder {
    BrowserBuilder::default().executable(Engine::Chrome, "chrome.exe")
}

fn available_engines() -> BrowserBuilder {
    chrome().executable(Engine::Obscura, "obscura.exe")
}

#[test]
fn chrome_launch_options_select_chrome_before_startup() -> Result<()> {
    assert_eq!(available_engines().select()?.engine, Engine::Obscura);
    chrome().chrome_arg("--window-position=20,30").select()?;
    assert_eq!(
        available_engines()
            .chrome_args([] as [&str; 0])
            .select()?
            .engine,
        Engine::Obscura
    );
    for builder in [
        available_engines().chrome_headless(true),
        available_engines().chrome_headless(false),
        available_engines().chrome_startup_window(false),
        available_engines().chrome_arg("--lang=en-US"),
        available_engines().chrome_window_size(800, 600),
    ] {
        assert_eq!(builder.select()?.engine, Engine::Chrome);
    }
    Ok(())
}

#[test]
fn attached_endpoints_reject_chrome_launch_options() -> Result<()> {
    for engine in [Engine::Chrome, Engine::Obscura] {
        let attached = || BrowserBuilder::default().endpoint(engine, "http://127.0.0.1:9222");
        assert_eq!(attached().select()?.engine, engine);
        for builder in [
            attached().chrome_headless(true),
            attached().chrome_startup_window(false),
            attached().chrome_arg("--lang=en-US"),
            attached().chrome_window_size(800, 600),
        ] {
            assert!(matches!(builder.select(), Err(Error::Invalid(_))));
        }
    }
    Ok(())
}

#[test]
fn chrome_launch_options_respect_pins_and_available_engines() -> Result<()> {
    assert!(matches!(
        available_engines()
            .pin(Engine::Obscura)
            .chrome_headless(false)
            .select(),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        BrowserBuilder::default()
            .executable(Engine::Obscura, "obscura.exe")
            .chrome_window_size(800, 600)
            .select(),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        BrowserBuilder::default()
            .chrome_arg("--lang=en-US")
            .select(),
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        available_engines()
            .pin(Engine::Chrome)
            .chrome_headless(false)
            .select()?
            .engine,
        Engine::Chrome
    );
    Ok(())
}

#[test]
fn discovery_respects_explicit_settings_and_attachment() -> Result<()> {
    let plan = available_engines().discover_chrome()?;
    assert_eq!(plan.path(Engine::Chrome), Some(Path::new("chrome.exe")));
    assert_eq!(plan.select()?.engine, Engine::Obscura);
    assert!(matches!(
        BrowserBuilder::default()
            .endpoint(Engine::Chrome, "http://127.0.0.1:9222")
            .discover_chrome(),
        Err(Error::Invalid("mixed attach and launch settings"))
    ));
    Ok(())
}

#[test]
fn window_size_checks_both_dimensions_and_area() -> Result<()> {
    for (width, height) in [
        (0, 600),
        (800, 0),
        (131_073, 1),
        (1, 131_073),
        (131_072, 2049),
        (u32::MAX, u32::MAX),
    ] {
        assert!(matches!(
            chrome().chrome_window_size(width, height).select(),
            Err(Error::Invalid(_))
        ));
    }
    for (width, height) in [(1, 1), (131_072, 2048), (2048, 131_072), (16_384, 16_384)] {
        chrome().chrome_window_size(width, height).select()?;
    }
    Ok(())
}

#[test]
fn chrome_switches_reject_ambiguous_or_managed_arguments() {
    for argument in [
        "",
        "--",
        "https://127.0.0.1/",
        "--disable-gpu --lang=en-US",
        "--lang=secret\0",
        "--lang=secret\r\n",
        "--lang=\"secret\"",
        "--lang\t=en",
        "--=secret",
        "--Üser-data-dir=secret",
        "--User-Data-Dir=secret",
        "/user-data-dir=secret",
        "-user-data-dir=secret",
        "--user-data-dir=secret",
        "--profile-directory=secret",
        "--remote-debugging-port=12345",
        "--remote-debugging-address=0.0.0.0",
        "--remote-debugging-pipe",
        "--remote-allow-origins=*",
        "--headless=new",
        "--window-size=1024,768",
        "--start-maximized",
        "--start-fullscreen",
        "--disable-extensions",
        "--app=https://127.0.0.1/",
        "--new-window",
        "--restore-last-session",
        "--single-argument=secret",
        "--type=renderer",
        "--no-sandbox",
        "--browser-subprocess-path=secret",
        "--renderer-cmd-prefix=secret",
    ] {
        let error = chrome().chrome_arg(argument).select().unwrap_err();
        assert!(matches!(error, Error::Invalid(_)), "{argument:?}");
        assert!(!error.to_string().contains("secret"));
    }
}

#[test]
fn chrome_args_bound_storage_across_calls_and_stop_at_invalid_input() -> Result<()> {
    const MAX_CHROME_ARGS: usize = 64;
    const MAX_CHROME_ARG_BYTES: usize = 8192;
    let builder = chrome().chrome_args(std::iter::repeat_n("--disable-gpu", MAX_CHROME_ARGS));
    builder.select()?;
    assert!(matches!(
        builder.chrome_arg("--lang=en-US").select(),
        Err(Error::Invalid("Chrome argument limit"))
    ));

    let prefix = "--lang=";
    let at_limit = format!(
        "{prefix}{}",
        "x".repeat(MAX_CHROME_ARG_BYTES - prefix.len())
    );
    let builder = chrome().chrome_arg(at_limit);
    builder.select()?;
    assert!(matches!(
        builder.chrome_arg("--disable-gpu").select(),
        Err(Error::Invalid("Chrome argument limit"))
    ));

    let oversized = format!("{prefix}{}", "é".repeat(MAX_CHROME_ARG_BYTES / 2));
    assert!(matches!(
        chrome().chrome_arg(oversized).select(),
        Err(Error::Invalid("Chrome argument limit"))
    ));

    let mut pulls = 0;
    let builder = chrome().chrome_args(std::iter::from_fn(|| {
        pulls += 1;
        Some("--disable-gpu")
    }));
    assert_eq!(pulls, MAX_CHROME_ARGS + 1);
    assert!(matches!(
        builder.select(),
        Err(Error::Invalid("Chrome argument limit"))
    ));

    let builder = chrome().chrome_args(std::iter::once("--remote-debugging-pipe").chain(
        std::iter::from_fn(|| panic!("invalid argument must stop the iterator")),
    ));
    assert!(matches!(
        builder.chrome_arg("--disable-gpu").select(),
        Err(Error::Invalid("reserved Chrome switch"))
    ));
    Ok(())
}

#[cfg(windows)]
#[test]
fn custom_chrome_switches_require_a_native_executable_on_windows() -> Result<()> {
    for path in [
        "chrome.CMD",
        "chrome.bat",
        "chrome.cmd ",
        ".cmd",
        "chrome.cmd::$DATA",
    ] {
        assert!(matches!(
            chrome()
                .executable(Engine::Chrome, path)
                .chrome_arg("--lang=en-US")
                .select(),
            Err(Error::Invalid(_))
        ));
    }
    chrome()
        .executable(Engine::Chrome, "chrome")
        .chrome_arg("--lang=en-US")
        .select()?;
    Ok(())
}
