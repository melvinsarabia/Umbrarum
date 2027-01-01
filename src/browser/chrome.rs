//! Chrome-only launch settings and the bounds shared by launch and resize.

use crate::{Error, Result};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use tokio::process::Command;

/// Width and height of a browser window in device-independent pixels.
///
/// Each dimension must be in `1..=131_072`. The maximum area is
/// 268,435,456 square pixels. These dimensions include the browser frame.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub struct WindowSize {
    /// Window width.
    pub width: u32,
    /// Window height.
    pub height: u32,
}

impl WindowSize {
    pub(super) fn validate(self) -> Result<Self> {
        const MAX_DIMENSION: u32 = 131_072;
        const MAX_AREA: u64 = 268_435_456;
        if !(1..=MAX_DIMENSION).contains(&self.width)
            || !(1..=MAX_DIMENSION).contains(&self.height)
            || u64::from(self.width) * u64::from(self.height) > MAX_AREA
        {
            return Err(Error::Invalid("browser window size"));
        }
        Ok(self)
    }
}

// These switches are supplied exactly once by the process owner.
const MANAGED_SWITCHES: &[&str] = &[
    "--no-default-browser-check",
    "--no-first-run",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-sync",
    "--disable-extensions",
    "--disable-breakpad",
];

const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 8 * 1024;

#[derive(Default)]
pub(super) struct ChromeLaunch {
    pub headless: Option<bool>,
    pub startup_window: Option<bool>,
    pub window_size: Option<WindowSize>,
    args: Vec<String>,
    arg_bytes: usize,
    arg_error: Option<&'static str>,
}

impl ChromeLaunch {
    pub fn is_configured(&self) -> bool {
        self.headless.is_some()
            || self.startup_window.is_some()
            || self.window_size.is_some()
            || !self.args.is_empty()
    }

    pub fn extend(&mut self, args: impl IntoIterator<Item = impl AsRef<str>>) {
        if self.arg_error.is_some() {
            return;
        }
        for arg in args {
            if self.args.len() == MAX_ARGS {
                self.arg_error = Some("Chrome argument limit");
                break;
            }
            let arg = arg.as_ref();
            if arg.len() > MAX_ARG_BYTES - self.arg_bytes {
                self.arg_error = Some("Chrome argument limit");
                break;
            }
            if let Err(reason) = chrome_switch(arg) {
                self.arg_error = Some(reason);
                break;
            }
            self.arg_bytes += arg.len();
            self.args.push(arg.to_owned());
        }
    }

    pub fn validate(&self, _executable: Option<&Path>) -> Result<()> {
        if let Some(reason) = self.arg_error {
            return Err(Error::Invalid(reason));
        }
        if let Some(size) = self.window_size {
            size.validate()?;
        }
        // Windows can invoke a command interpreter for a batch-file path.
        #[cfg(windows)]
        if !self.args.is_empty() && _executable.is_some_and(|p| !native_chrome_executable(p)) {
            return Err(Error::Invalid("Chrome executable for custom switches"));
        }
        Ok(())
    }

    pub fn apply(&self, cmd: &mut Command, profile: &Path) {
        let mut profile_flag = OsString::from("--user-data-dir=");
        profile_flag.push(profile);
        cmd.arg(profile_flag);
        if self.headless.unwrap_or(true) {
            cmd.arg("--headless");
        }
        cmd.args([
            "--remote-debugging-port=0",
            "--remote-debugging-address=127.0.0.1",
        ])
        .args(MANAGED_SWITCHES);
        if let Some(size) = self.window_size {
            cmd.arg(format!("--window-size={},{}", size.width, size.height));
        }
        cmd.args(&self.args);
        if self.startup_window.unwrap_or(true) {
            cmd.arg("about:blank");
        } else {
            cmd.arg("--no-startup-window");
        }
    }
}

pub(super) fn discover() -> Result<PathBuf> {
    #[cfg(windows)]
    let paths = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|root| PathBuf::from(root).join("Google/Chrome/Application/chrome.exe"));
    #[cfg(target_os = "linux")]
    let paths = [
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/opt/google/chrome/chrome",
    ]
    .into_iter()
    .map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let paths = std::iter::once(PathBuf::from(
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    ));
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let paths = std::iter::empty();
    resolve(std::env::var_os("CHROME").map(PathBuf::from), paths)
}

fn resolve(
    override_path: Option<PathBuf>,
    mut installed: impl Iterator<Item = PathBuf>,
) -> Result<PathBuf> {
    let usable = |path: &PathBuf| {
        if !path.is_absolute() {
            return false;
        }
        let Ok(metadata) = path.metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
        #[cfg(windows)]
        if !native_chrome_executable(path) || path.extension().is_none() {
            return false;
        }
        metadata.is_file()
    };
    if let Some(path) = override_path {
        return usable(&path)
            .then_some(path)
            .ok_or(Error::Invalid("CHROME executable"));
    }
    installed
        .find(usable)
        .ok_or(Error::Invalid("Chrome installation"))
}

fn chrome_switch(arg: &str) -> std::result::Result<(), &'static str> {
    let Some(switch) = arg.strip_prefix("--") else {
        return Err("Chrome switch syntax");
    };
    let name = switch.split_once('=').map_or(switch, |(name, _)| name);
    if !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || arg.contains(|c: char| c == '"' || c.is_control())
    {
        return Err("Chrome switch syntax");
    }
    // Chromium has special parsing and launch paths for these switches.
    // Keep the managed endpoint, startup target and process ownership in one place.
    const RESERVED_PREFIXES: &[&str] = &[
        "app-",
        "apps-",
        "devtools-",
        "flag-switches-",
        "headless-",
        "launch-",
        "no-sandbox-",
        "profile-",
        "remote-",
        "startup-",
        "user-data-dir-",
    ];
    if MANAGED_SWITCHES
        .iter()
        .any(|&flag| flag.strip_prefix("--") == Some(name))
        || RESERVED_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || name.ends_with("-cmd-prefix")
        || name.ends_with("-launcher")
        || name.ends_with("-sandbox")
        || name.ends_with("-startup-dialog")
        || matches!(
            name,
            "app"
                | "ash-host-window-bounds"
                | "auto-open-devtools-for-tabs"
                | "browser-subprocess-path"
                | "custom-devtools-frontend"
                | "data-path"
                | "disable-extensions-except"
                | "disk-cache-dir"
                | "dump-dom"
                | "enable-extensions"
                | "force-app-mode"
                | "guest"
                | "headless"
                | "help"
                | "homepage"
                | "in-process-gpu"
                | "incognito"
                | "kiosk"
                | "load-extension"
                | "make-default-browser"
                | "media-cache-dir"
                | "new-tab"
                | "new-window"
                | "no-startup-window"
                | "no-zygote"
                | "open-url"
                | "pack-extension"
                | "print-to-pdf"
                | "process-type"
                | "product-version"
                | "restore-last-session"
                | "screen-info"
                | "screenshot"
                | "single-argument"
                | "single-process"
                | "start-fullscreen"
                | "start-maximized"
                | "type"
                | "uninstall"
                | "url"
                | "user-data-dir"
                | "version"
                | "wait-for-debugger"
                | "wait-for-debugger-children"
                | "window-size"
        )
    {
        return Err("reserved Chrome switch");
    }
    Ok(())
}

#[cfg(windows)]
fn native_chrome_executable(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        let name = name.trim_end_matches([' ', '.']);
        !name.is_empty()
            && !name.contains(':')
            && name
                .rsplit_once('.')
                .is_none_or(|(_, extension)| extension.eq_ignore_ascii_case("exe"))
    })
}

#[cfg(test)]
mod discovery_tests {
    use super::*;

    #[test]
    fn override_is_authoritative_and_no_file_is_executed() -> Result<()> {
        let executable = std::env::current_exe().unwrap();
        let missing = executable.join("unavailable");
        let candidates = || [missing.clone(), executable.clone()].into_iter();
        assert_eq!(resolve(None, candidates())?, executable);
        assert_eq!(
            resolve(Some(executable.clone()), std::iter::empty())?,
            executable
        );
        for path in [
            PathBuf::new(),
            "chrome.exe".into(),
            missing.clone(),
            executable.parent().unwrap().to_path_buf(),
        ] {
            assert!(matches!(
                resolve(Some(path), candidates()),
                Err(Error::Invalid("CHROME executable"))
            ));
        }
        assert!(matches!(
            resolve(None, std::iter::empty()),
            Err(Error::Invalid("Chrome installation"))
        ));
        Ok(())
    }

    #[test]
    fn discovery_skips_non_executable_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chrome.cmd");
        std::fs::write(&path, b"").unwrap();
        assert!(resolve(None, std::iter::once(path)).is_err());
    }
}
