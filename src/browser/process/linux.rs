//! Supervise an owned Linux process group, including a worker outliving its leader.

use nix::{
    errno::Errno,
    sys::{
        signal::{Signal, killpg},
        wait::{Id, WaitPidFlag, WaitStatus, waitid, waitpid},
    },
    unistd::Pid,
};
use std::{io, process::ExitStatus};
use tokio::process::Command;

pub(super) struct Child {
    leader: tokio::process::Child,
    group: Pid,
    terminating: bool,
}

impl Child {
    pub(super) fn spawn(mut cmd: Command) -> io::Result<Self> {
        let leader = cmd.process_group(0).spawn()?;
        let id = leader
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|&id| id > 1)
            .ok_or_else(|| io::Error::other("invalid child process ID"))?;
        Ok(Self {
            leader,
            group: Pid::from_raw(id),
            terminating: false,
        })
    }

    pub(super) fn id(&self) -> Option<u32> {
        self.leader.id()
    }

    // WNOWAIT leaves the leader unreaped. Its PID cannot be recycled while
    // we still need the original group ID for a termination signal.
    fn leader_running(&self) -> io::Result<bool> {
        let flags = WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT;
        loop {
            match waitid(Id::Pid(self.group), flags) {
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(e.into()),
                Ok(state) => return Ok(matches!(state, WaitStatus::StillAlive)),
            }
        }
    }

    pub(super) fn start_kill(&mut self) -> io::Result<()> {
        if !self.terminating {
            // Check that the leader is still our child, even for forced
            // shutdown. An external reaper must never lead to a stale kill.
            self.leader_running()?;
            match killpg(self.group, Signal::SIGKILL) {
                Ok(()) | Err(Errno::ESRCH) => self.terminating = true,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if !self.terminating {
            if self.leader_running()? {
                return Ok(None);
            }
            // The leader may have crashed before its workers exited.
            self.start_kill()?;
        }
        let Some(status) = self.leader.try_wait()? else {
            return Ok(None);
        };

        // When the application is a child subreaper it can inherit orphans.
        // Only reap children in this group. Otherwise their new parent owns
        // that job and signal zero lets us observe when the group disappears.
        let group = Pid::from_raw(-self.group.as_raw());
        loop {
            match waitpid(group, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) => return Ok(None),
                Ok(_) | Err(Errno::EINTR) => continue,
                Err(Errno::ECHILD) => break,
                Err(e) => return Err(e.into()),
            }
        }
        match killpg(self.group, None) {
            Err(Errno::ESRCH) => Ok(Some(status)),
            Ok(()) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
