//! Engine-specific launch and readiness. An attached browser never has an owner here.

use super::{Engine, Selection};
use crate::{Error, Result, Url};
#[cfg(not(target_os = "linux"))]
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use std::{path::Path, process::Stdio, time::Duration};
use tempfile::TempDir;
use tokio::{process::Command, time::sleep};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Child;
#[cfg(not(target_os = "linux"))]
type Child = Box<dyn ChildWrapper>;

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "http"))]
mod secure;

pub(super) struct Owned {
    child: Child,
    profile: Option<TempDir>,
}

#[cfg(not(windows))]
fn remove_profile(dir: TempDir) -> std::io::Result<()> {
    dir.close()
}

#[cfg(windows)]
fn remove_profile(dir: TempDir) -> std::io::Result<()> {
    // A terminated job can report zero active processes just before Windows
    // releases the last working-directory or file handle. Only retry removal
    // of our private profile, with a hard bound for a persistent lock.
    let path = dir.keep();
    let until = std::time::Instant::now() + Duration::from_millis(500);
    loop {
        match std::fs::remove_dir_all(&path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.try_exists()? => {
                return Ok(());
            }
            Err(e)
                if matches!(e.raw_os_error(), Some(5 | 32 | 33 | 145 | 303))
                    && std::time::Instant::now() < until =>
            {
                tracing::debug!(
                    code = e.raw_os_error(),
                    "waiting for browser profile release"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // The runtime can discard our asynchronous cleanup task during teardown.
        // On Windows the profile remains locked until the job actually exits.
        let Some(dir) = self.profile.take() else {
            return;
        };
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.start_kill();
            let end = std::time::Instant::now() + Duration::from_millis(500);
            while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Err(e) = remove_profile(dir) {
            tracing::warn!(kind=?e.kind(), "profile removal failed during drop");
        }
    }
}

impl Owned {
    pub fn start(
        selection: Selection,
        executable: &Path,
        token: Option<&str>,
        private: bool,
    ) -> Result<Self> {
        let (cmd, profile) = Self::prepare(selection, executable, token, private)?;
        Self::spawn(cmd, profile)
    }

    fn prepare(
        selection: Selection,
        executable: &Path,
        token: Option<&str>,
        private: bool,
    ) -> Result<(Command, TempDir)> {
        let mut directory = tempfile::Builder::new();
        directory.prefix("umbrarum-");
        #[cfg(target_os = "linux")]
        if selection.engine == Engine::Chrome {
            use std::os::unix::fs::PermissionsExt;
            directory.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let profile = directory.tempdir().map_err(Error::io("profile creation"))?;
        let path = profile.path();
        let mut cmd = Command::new(executable);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match selection.engine {
            Engine::Obscura => {
                cmd.args([
                    "serve",
                    "--host",
                    "127.0.0.1",
                    "--port",
                    "0",
                    "--quiet",
                    "--ready-file",
                ])
                .arg(path.join("ready.json"))
                .env(
                    "OBSCURA_CDP_TOKEN",
                    token.ok_or(Error::Invalid("Obscura token"))?,
                )
                .env_remove("OBSCURA_ALLOW_PRIVATE_NETWORK")
                .env_remove("OBSCURA_ALLOW_FILE_ACCESS")
                .env_remove("OBSCURA_UMBRARUM_V1")
                .env(
                    "OBSCURA_NETWORK_BODY_BUFFER_BYTES",
                    selection.response_limit.to_string(),
                )
                .env(
                    "OBSCURA_NETWORK_BODY_BUFFER_ENTRIES",
                    (128.min((256 << 20) / selection.response_limit)).to_string(),
                )
                .env("HOME", path)
                .env("USERPROFILE", path);
                if private {
                    cmd.arg("--allow-private-network");
                }
                if selection.obscura_extension {
                    cmd.env("OBSCURA_UMBRARUM_V1", "1");
                }
            }
            Engine::Chrome => {
                // Chrome puts its singleton socket in TMPDIR. A relative
                // socket name also avoids Linux's Unix socket path limit.
                #[cfg(target_os = "linux")]
                if executable.is_absolute() {
                    cmd.current_dir(path).env("TMPDIR", ".");
                } else {
                    // Preserve relative program and PATH lookup from the caller.
                    cmd.env("TMPDIR", path);
                }
                let mut profile_flag = std::ffi::OsString::from("--user-data-dir=");
                profile_flag.push(path);
                cmd.arg(profile_flag).args([
                    "--headless",
                    "--remote-debugging-port=0",
                    "--remote-debugging-address=127.0.0.1",
                    "--no-default-browser-check",
                    "--no-first-run",
                    "--disable-background-networking",
                    "--disable-component-update",
                    "--disable-default-apps",
                    "--disable-sync",
                    "--disable-extensions",
                    "--disable-breakpad",
                    "about:blank",
                ]);
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        Ok((cmd, profile))
    }

    fn spawn(cmd: Command, profile: TempDir) -> Result<Self> {
        #[cfg(target_os = "linux")]
        let child = Child::spawn(cmd).map_err(Error::io("browser launch"))?;
        #[cfg(not(target_os = "linux"))]
        let child = {
            let mut group = CommandWrap::from(cmd);
            group.wrap(KillOnDrop);
            #[cfg(unix)]
            group.wrap(process_wrap::tokio::ProcessGroup::leader());
            #[cfg(windows)]
            group.wrap(process_wrap::tokio::JobObject);
            group.spawn().map_err(Error::io("browser launch"))?
        };
        Ok(Self {
            child,
            profile: Some(profile),
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub async fn ready(&mut self, engine: Engine) -> Result<Url> {
        let dir = self
            .profile
            .as_ref()
            .ok_or(Error::Closed("profile"))?
            .path();
        let file = dir.join(match engine {
            Engine::Chrome => "DevToolsActivePort",
            Engine::Obscura => "ready.json",
        });
        loop {
            if self
                .child
                .try_wait()
                .map_err(Error::io("browser readiness"))?
                .is_some()
            {
                return Err(Error::Unexpected("browser exited during startup"));
            }
            match tokio::fs::read_to_string(&file).await {
                Ok(raw) if !raw.is_empty() => {
                    let port: Option<u16> = match engine {
                        Engine::Chrome => raw.lines().next().and_then(|p| p.trim().parse().ok()),
                        Engine::Obscura => {
                            let info: serde_json::Value = serde_json::from_str(&raw)
                                .map_err(|_| Error::Unexpected("Obscura readiness"))?;
                            if info["pid"].as_u64() != self.child.id().map(u64::from)
                                || info["host"] != "127.0.0.1"
                            {
                                return Err(Error::Unexpected("Obscura readiness identity"));
                            }
                            info["port"].as_u64().and_then(|n| u16::try_from(n).ok())
                        }
                    };
                    if let Some(port) = port.filter(|p| *p != 0) {
                        return Url::parse(&format!("http://127.0.0.1:{port}"))
                            .map_err(|_| Error::Unexpected("debug endpoint"));
                    }
                }
                Err(e)
                    if !matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    return Err(Error::io("browser readiness file")(e));
                }
                _ => {}
            }
            sleep(Duration::from_millis(20)).await;
        }
    }

    // Probe actual exit state through the shutdown deadline. A delayed exit
    // notification must neither strand a waiter nor prompt a second signal.
    async fn wait_for_exit(&mut self, limit: Duration) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            if self
                .child
                .try_wait()
                .map_err(Error::io("browser exit"))?
                .is_some()
            {
                return Ok(true);
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            sleep(remaining.min(Duration::from_millis(10))).await;
        }
    }

    pub async fn stop(mut self, graceful: bool) -> Result<()> {
        let grace = if graceful {
            Duration::from_secs(2)
        } else {
            Duration::ZERO
        };
        if !self.wait_for_exit(grace).await? {
            if let Err(e) = self.child.start_kill()
                && self
                    .child
                    .try_wait()
                    .map_err(Error::io("browser exit"))?
                    .is_none()
            {
                return Err(Error::io("browser termination")(e));
            }
            if !self.wait_for_exit(Duration::from_secs(5)).await? {
                return Err(Error::Timeout("browser exit"));
            }
        }
        if let Some(dir) = self.profile.take() {
            tokio::task::spawn_blocking(move || remove_profile(dir))
                .await
                .map_err(|_| Error::Unexpected("profile cleanup task"))?
                .map_err(Error::io("profile removal"))?;
        }
        Ok(())
    }
}
