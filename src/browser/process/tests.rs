use super::*;
use crate::{Browser, CancellationToken, browser::cdp::lock};
use std::{path::PathBuf, time::Instant};

fn binary(engine: Engine) -> PathBuf {
    std::env::var_os(if engine == Engine::Chrome {
        "CHROME"
    } else {
        "OBSCURA"
    })
    .unwrap()
    .into()
}

fn launch(engine: Engine) -> crate::BrowserBuilder {
    Browser::builder()
        .executable(engine, binary(engine))
        .pin(engine)
}

#[cfg(target_os = "linux")]
#[test]
fn chrome_scratch_stays_private_and_preserves_program_lookup() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let absolute = std::env::current_exe().unwrap();
    for program in [
        absolute.as_path(),
        Path::new("./chrome"),
        Path::new("chrome"),
    ] {
        let selection = Browser::builder()
            .executable(Engine::Chrome, program)
            .select()?;
        let (command, profile) = Owned::prepare(selection, program, None, false)?;
        let command = command.as_std();
        let temp = command
            .get_envs()
            .find(|(key, _)| *key == "TMPDIR")
            .and_then(|(_, value)| value)
            .unwrap();

        assert_eq!(command.get_program(), program);
        let cwd = command.get_current_dir();
        if program.is_absolute() {
            assert!(Path::new(temp).is_relative());
        } else {
            assert!(cwd.is_none());
        }
        assert_eq!(cwd.unwrap_or(Path::new("")).join(temp), profile.path());
        let mode = profile.path().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn running(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(windows)]
fn running(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    let list = std::process::Command::new("tasklist.exe")
        .creation_flags(0x08000000)
        .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {pid}")])
        .output()
        .unwrap();
    assert!(list.status.success());
    String::from_utf8_lossy(&list.stdout).contains(&format!(",\"{pid}\","))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn running(pid: u32) -> bool {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string()])
        .output()
        .unwrap()
        .status
        .success()
}

struct Identity {
    pid: u32,
    profile: PathBuf,
}

impl Identity {
    fn new(owner: &Owned) -> Self {
        let pid = owner.pid().unwrap();
        let profile = owner.profile.as_ref().unwrap().path().to_path_buf();
        assert!(profile.is_dir());
        assert!(
            running(pid),
            "the OS must see the pre-shutdown control process"
        );
        Self { pid, profile }
    }
    fn of(browser: &Browser) -> Self {
        Self::new(lock(&browser.0.owned).as_ref().unwrap())
    }
    fn assert_reaped(&self) {
        let limit = Instant::now() + Duration::from_secs(5);
        while self.profile.exists() || running(self.pid) {
            assert!(
                Instant::now() < limit,
                "teardown timed out (child present = {}, profile present = {})",
                running(self.pid),
                self.profile.exists()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn lifecycle(engine: Engine) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (drop_id, drop_browser) = rt.block_on(async {
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            launch(engine).cancellation(cancel).connect().await,
            Err(Error::Cancelled(_))
        ));
        assert!(matches!(
            launch(engine)
                .startup_timeout(Duration::from_nanos(1))
                .connect()
                .await,
            Err(Error::Timeout(_))
        ));
        let selection = Browser::builder()
            .executable(engine, binary(engine))
            .select()?;
        let child = Owned::start(
            selection,
            &binary(engine),
            Some("disposable-test-credential-93856"),
            false,
        )?;
        let starting = Identity::new(&child);
        child.stop(false).await?;
        starting.assert_reaped();

        let browser = launch(engine).connect().await?;
        let active = Identity::of(&browser);
        let ctx = browser.new_context().await?;
        let tab = ctx.new_page().await?;
        let sub = tab.subscribe(crate::Capture::default())?;
        tokio::select! {
            biased;
            result=browser.close()=>result?,
            _=tokio::task::yield_now()=>{}
        }
        // A cancelled waiter does not own the teardown task.
        browser.close().await?;
        assert!(sub.stop().await?.interrupted);
        assert!(tab.cancellation().is_cancelled());
        active.assert_reaped();
        let last = launch(engine).connect().await?;
        let last_id = Identity::of(&last);
        Ok::<_, Error>((last_id, last))
    })?;
    // Chrome's singleton socket can live outside the profile. A missing
    // profile alone does not prove that a forced shutdown removed it.
    #[cfg(target_os = "linux")]
    let socket_dir = (engine == Engine::Chrome).then(|| {
        use std::os::unix::fs::FileTypeExt;

        let link = drop_id.profile.join("SingletonSocket");
        let socket = drop_id.profile.join(link.read_link().unwrap());
        assert!(socket.metadata().unwrap().file_type().is_socket());
        socket.parent().unwrap().to_owned()
    });
    drop(rt);
    drop(drop_browser);
    drop_id.assert_reaped();
    #[cfg(target_os = "linux")]
    if let Some(dir) = socket_dir {
        assert!(
            !dir.try_exists().unwrap(),
            "Chrome socket directory survived forced shutdown"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires CHROME"]
fn chrome_process_lifecycle() -> Result<()> {
    lifecycle(Engine::Chrome)
}
#[test]
#[ignore = "requires OBSCURA"]
fn obscura_process_lifecycle() -> Result<()> {
    lifecycle(Engine::Obscura)
}

#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn a_dead_leader_does_not_leave_its_worker_running() -> Result<()> {
    // Invoke this fixture as a short-lived launcher and again as its worker.
    // No system browser or shell is necessary. Bound the worker even on failure.
    const ROLE: &str = "UMBRARUM_TEST_PROCESS_ROLE";
    fn fixture(role: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("a_dead_leader_does_not_leave_its_worker_running")
            .env(ROLE, role)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cmd
    }
    match std::env::var(ROLE).as_deref() {
        Ok("worker") => {
            sleep(Duration::from_secs(15)).await;
            return Ok(());
        }
        Ok("leader") => {
            use std::io::Write;
            let worker = fixture("worker").spawn().unwrap();
            let mut marker = std::fs::File::create_new("worker").unwrap();
            write!(marker, "{}", worker.id().unwrap()).unwrap();
            return Ok(());
        }
        _ => {}
    }
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("worker");
    let mut command = fixture("leader");
    command.current_dir(dir.path());
    let browser = Owned::spawn(command, dir)?;
    let leader = browser.pid().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        #[cfg(windows)]
        if !running(leader) {
            break;
        }
        #[cfg(target_os = "linux")]
        if std::fs::read_to_string(format!("/proc/{leader}/status"))
            .unwrap()
            .contains("State:\tZ")
        {
            break;
        }
        assert!(Instant::now() < deadline, "fixture leader did not exit");
        sleep(Duration::from_millis(10)).await;
    }
    let worker = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(running(worker));
    browser.stop(true).await?;
    assert!(!running(leader));
    assert!(!running(worker), "worker survived its owned process group");
    assert!(!marker.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_persistent_profile_lock_is_reported() {
    use std::os::windows::fs::OpenOptionsExt;
    let parent = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir_in(parent.path()).unwrap();
    let marker = profile.path().join("locked");
    let file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(&marker)
        .unwrap();
    let start = Instant::now();
    let result = remove_profile(profile);
    let elapsed = start.elapsed();
    drop(file);
    assert!(result.is_err(), "persistent lock reported as clean");
    assert!(elapsed < Duration::from_secs(3), "unbounded removal");
    assert!(marker.exists());
    parent.close().unwrap();
}
