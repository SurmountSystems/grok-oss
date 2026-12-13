//! SIGTERM and SIGKILL fetch descendants that left the leader process group.
//!
//! A session-leader shell can put a background job (`cmd &`) in its own process
//! group. `killpg` on the fetch leader does not reach that job. Snapshot the
//! descendant tree while the leader is still alive, then signal those pids and
//! their process groups. PID reuse is rejected by matching `/proc/pid/stat`
//! starttime.

use std::collections::HashSet;

use xai_tty_utils::ProcessGroupId;

const MAX_DESCENDANTS: usize = 4096;

pub(super) struct DescendantKillSet {
    pids: Vec<TrackedPid>,
}

struct TrackedPid {
    pid: u32,
    starttime: u64,
}

impl DescendantKillSet {
    pub(super) fn snapshot(leader: u32) -> Self {
        let mut seen = HashSet::new();
        let mut stack = vec![leader];
        let mut pids = Vec::new();
        seen.insert(leader);
        while let Some(pid) = stack.pop() {
            if pids.len() >= MAX_DESCENDANTS {
                break;
            }
            for child in child_pids(pid) {
                if !seen.insert(child) {
                    continue;
                }
                if child <= 1 || child == std::process::id() {
                    continue;
                }
                if let Some(starttime) = proc_starttime(child) {
                    pids.push(TrackedPid {
                        pid: child,
                        starttime,
                    });
                }
                stack.push(child);
            }
        }
        Self { pids }
    }

    pub(super) fn merge(&mut self, other: Self) {
        for tracked in other.pids {
            if !self
                .pids
                .iter()
                .any(|have| have.pid == tracked.pid && have.starttime == tracked.starttime)
            {
                self.pids.push(tracked);
            }
        }
    }

    pub(super) fn signal(&self, sig: libc::c_int) {
        let self_pid = std::process::id();
        for tracked in &self.pids {
            if tracked.pid <= 1 || tracked.pid == self_pid {
                continue;
            }
            if proc_starttime(tracked.pid) != Some(tracked.starttime) {
                continue;
            }
            if let Some(pgid) = proc_pgid(tracked.pid)
                && let Ok(group) = ProcessGroupId::new(pgid)
            {
                // SAFETY: `ProcessGroupId` rejects 0, 1, and the caller's group.
                let _ = unsafe { libc::killpg(group.get() as libc::pid_t, sig) };
            }
            let Ok(raw) = i32::try_from(tracked.pid) else {
                continue;
            };
            // SAFETY: `raw` is a former descendant of the fetch leader, still the
            // same process (starttime match), and is not 0, 1, or this process.
            let _ = unsafe { libc::kill(raw, sig) };
        }
    }

    pub(super) fn any_live(&self) -> bool {
        self.pids.iter().any(tracked_live)
    }
}

fn tracked_live(tracked: &TrackedPid) -> bool {
    let pid = tracked.pid;
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    if proc_starttime_from_stat(&stat) != Some(tracked.starttime) {
        return false;
    }
    let Some((_, after_comm)) = stat.rsplit_once(')') else {
        return false;
    };
    !after_comm.trim_start().starts_with('Z')
}

fn proc_starttime(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    proc_starttime_from_stat(&stat)
}

fn proc_starttime_from_stat(stat: &str) -> Option<u64> {
    let rest = stat.rsplit_once(')')?.1.trim_start();
    rest.split_whitespace().nth(19)?.parse().ok()
}

fn proc_pgid(pid: u32) -> Option<u32> {
    let raw = i32::try_from(pid).ok()?;
    // SAFETY: `getpgid` reads the process group of `raw`; it does not signal.
    let pgid = unsafe { libc::getpgid(raw) };
    u32::try_from(pgid).ok().filter(|pgid| *pgid > 1)
}

fn child_pids(parent: u32) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        children_from_proc_tasks(parent).unwrap_or_else(|| children_from_proc_scan(parent))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = parent;
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
fn children_from_proc_tasks(parent: u32) -> Option<Vec<u32>> {
    let task_dir = std::fs::read_dir(format!("/proc/{parent}/task")).ok()?;
    let mut kids = Vec::new();
    let mut saw_children_file = false;
    for task in task_dir.flatten() {
        let path = task.path().join("children");
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        saw_children_file = true;
        for tok in text.split_whitespace() {
            if let Ok(pid) = tok.parse() {
                kids.push(pid);
            }
        }
    }
    saw_children_file.then_some(kids)
}

#[cfg(target_os = "linux")]
fn children_from_proc_scan(parent: u32) -> Vec<u32> {
    let Ok(proc_dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut kids = Vec::new();
    for ent in proc_dir.flatten() {
        let Some(pid) = ent.file_name().to_str().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(ent.path().join("stat")) else {
            continue;
        };
        if parse_stat_ppid(&stat) == Some(parent) {
            kids.push(pid);
        }
    }
    kids
}

#[cfg(target_os = "linux")]
fn parse_stat_ppid(stat: &str) -> Option<u32> {
    let rest = stat.rsplit_once(')')?.1;
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}
