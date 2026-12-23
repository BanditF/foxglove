//! The hub's runner for local services (contract §8.13, v1.39): each command starts apart from
//! the hub and every app's job through the supervisor's `spawn_out_of_jobs` (no window, no inherited
//! handle, no `HIDEOUT_` variable), and is waited on by its process handle, never polled. Health
//! is one bounded loopback GET.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_contract::module::{LaunchAddress, LoopbackHost};
use hideout_services::local::{http_ok, End, LocalServices, Owner, Runner, Started, RECORD_FILE};
use hideout_supervisor::launch_button::spawn_out_of_jobs;
use hideout_supervisor::win::{
    booted, image_of_pid_to_check, parent_pids, started_by_pid, Process,
};

struct Run(Process);

impl Started for Run {
    fn wait(&mut self, limit: Duration) -> Option<i64> {
        let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
        if self.0.ended_within(ms) {
            self.0.wait().ok()
        } else {
            None
        }
    }

    fn identity(&self) -> Option<Owner> {
        let created = self.0.started().ok()?;
        Some(Owner {
            pid: self.0.pid(),
            created,
        })
    }
}

struct Real;

impl Runner for Real {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn exists(&self, program: &Path) -> bool {
        program.is_file()
    }

    fn spawn(&self, program: &Path, args: &[String]) -> io::Result<Box<dyn Started>> {
        // The new process must not stay in a job that would end it with the hub (job_rule).
        let p = spawn_out_of_jobs(program, args).inspect_err(|e| {
            if hideout_supervisor::job_rule::is_job_refusal(e) {
                // (#1825) The cause: this hub was started inside a group of programs that
                // would end the service with the hub, or whose limits Windows wouldn't say
                // (the line above names the limit). Not for an access denied on the program.
                log::warn!(
                    "local services: not started because of the group Hideout was started in \
                     (the line above says which limit); start Hideout from its Start menu \
                     shortcut, not from another program's shell"
                );
            }
        })?;
        log::info!(
            "local services: started {} (pid {})",
            program.display(),
            p.pid()
        );
        Ok(Box::new(Run(p)))
    }

    fn healthy(&self, address: &LaunchAddress, limit: Duration) -> bool {
        http_ok(address, limit)
    }

    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn boot(&self) -> u64 {
        booted()
    }

    fn port_owner(&self, address: &LaunchAddress) -> Option<Owner> {
        let v6 = matches!(address.host(), LoopbackHost::Ipv6);
        let pid = listener_pid(address.port(), v6)?;
        let created = started_by_pid(pid).ok()?;
        Some(Owner { pid, created })
    }

    fn descends_from(&self, pid: u32, root: &Owner) -> bool {
        let Ok(parents) = parent_pids() else {
            return false;
        };
        let mut at = pid;
        // A short walk: a chain of parents is never long, and a loop (a pid used again) ends.
        for _ in 0..32 {
            if at == root.pid {
                // The root itself, started when the hub started it (not a pid used again).
                return started_by_pid(at).is_ok_and(|created| created == root.created);
            }
            match parents.get(&at) {
                Some(&parent) if parent != 0 && parent != at => at = parent,
                _ => return false,
            }
        }
        false
    }

    fn image_of(&self, pid: u32) -> Option<String> {
        image_of_pid_to_check(pid)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn end(&self, owner: &Owner, image: &str, wait: Duration) -> End {
        // One handle for the checks and the end: the pid cannot be handed to another program
        // between them. Ending a process that is gone, or one that is not the one the record
        // names, is never tried.
        let p = match Process::open_to_end(owner.pid) {
            Ok(p) => p,
            // ERROR_INVALID_PARAMETER: no process has this pid.
            Err(e) if e.raw_os_error() == Some(87) => return End::Gone,
            Err(e) => return End::Failed(format!("pid {} can't be opened: {e}", owner.pid)),
        };
        if !p.running() {
            return End::Gone;
        }
        match p.started() {
            Ok(created) if created == owner.created => {}
            Ok(_) => return End::NotThat,
            Err(e) => return End::Failed(format!("its start time can't be read: {e}")),
        }
        match p.image() {
            Ok(now) if now.to_string_lossy().eq_ignore_ascii_case(image) => {}
            Ok(_) => return End::NotThat,
            Err(e) => return End::Failed(format!("its program can't be read: {e}")),
        }
        p.kill(1);
        let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1);
        if p.ended_within(ms) {
            End::Ended
        } else {
            End::Failed("it didn't end in time".into())
        }
    }
}

/// The pid of the process listening on TCP `port` on this PC (any local address of that
/// family), from the listener table (`GetExtendedTcpTable`, `TCP_TABLE_OWNER_PID_LISTENER`).
fn listener_pid(port: u16, v6: bool) -> Option<u32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER,
    };
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const INSUFFICIENT_BUFFER: u32 = 122;
    let af = if v6 { AF_INET6 } else { AF_INET };
    let mut size: u32 = 0;
    let mut buf: Vec<u8> = Vec::new();
    for _ in 0..4 {
        buf.resize(size as usize, 0);
        let ptr = if buf.is_empty() {
            std::ptr::null_mut()
        } else {
            buf.as_mut_ptr().cast()
        };
        // SAFETY: `ptr` is null (asking the size) or `size` writable bytes; `size` is ours.
        let rc =
            unsafe { GetExtendedTcpTable(ptr, &mut size, 0, af, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        match rc {
            0 if !buf.is_empty() => break,
            0 | INSUFFICIENT_BUFFER => continue,
            _ => return None,
        }
    }
    let word = |at: usize| -> Option<u32> {
        buf.get(at..at + 4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
    };
    let rows = word(0)? as usize;
    // MIB_TCPROW_OWNER_PID: state, local address, local port, remote address, remote port, pid.
    // MIB_TCP6ROW_OWNER_PID: local address (16), scope, local port, remote address (16), scope,
    // remote port, state, pid.
    let (row, port_at, pid_at) = if v6 { (56, 20, 52) } else { (24, 8, 20) };
    (0..rows.min(100_000)).find_map(|i| {
        let base = 4 + i * row;
        let local = word(base + port_at)?;
        let local = u16::from_be((local & 0xffff) as u16);
        (local == port).then(|| word(base + pid_at)).flatten()
    })
}

/// The hub's local services, with their record in the hub folder `home`.
pub fn local_services(home: &Path) -> LocalServices {
    LocalServices::new(Arc::new(Real), home.join(RECORD_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test's own child, ended and reaped even when an assert fails first.
    struct Own(std::process::Child);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// (v1.47, #1864) The real end's success path, on a child this test spawns itself (hidden,
    /// no console window; it would exit by itself after half a minute). The `Child` handle is
    /// held throughout, so its pid can be no other program's.
    #[test]
    fn the_real_end_ends_the_process_it_is_given() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system = std::env::var("SystemRoot").unwrap();
        let mut child = Own(Command::new(Path::new(&system).join(r"System32\ping.exe"))
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap());
        let pid = child.0.id();
        let owner = Owner {
            pid,
            created: started_by_pid(pid).unwrap(),
        };
        let image = Real.image_of(pid).unwrap();
        assert!(child.0.try_wait().unwrap().is_none(), "it runs");
        let wait = Duration::from_secs(10);
        // The record's path is compared without regard to case.
        assert_eq!(Real.end(&owner, &image.to_uppercase(), wait), End::Ended);
        assert_eq!(child.0.wait().unwrap().code(), Some(1));
        assert_eq!(Real.end(&owner, &image, wait), End::Gone);
    }

    /// (v1.47) The real end checks the open handle before it ends anything. Every case here is
    /// one where it must refuse, so no process is ended: the pid used is this test's own, with a
    /// creation time or a program that is not its own.
    #[test]
    fn the_real_end_refuses_another_start_time_or_program_and_a_free_pid() {
        let me = std::process::id();
        let created = started_by_pid(me).unwrap();
        let image = image_of_pid_to_check(me)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let wait = Duration::from_millis(50);
        let other_time = Owner {
            pid: me,
            created: created + 1,
        };
        assert_eq!(Real.end(&other_time, &image, wait), End::NotThat);
        let own = Owner { pid: me, created };
        assert_eq!(Real.end(&own, r"C:\nowhere\other.exe", wait), End::NotThat);
        // The pids that are not running at all: nothing to end.
        let free = Owner {
            pid: 0xFFFF_FFF0,
            created,
        };
        assert_eq!(Real.end(&free, &image, wait), End::Gone);
        // The real descent check: this process is itself, and a child of its parent; never of a
        // pid that is not running or has another start time.
        let this = Owner { pid: me, created };
        assert!(Real.descends_from(me, &this));
        assert!(!Real.descends_from(
            me,
            &Owner {
                pid: me,
                created: created + 1
            }
        ));
        assert!(!Real.descends_from(me, &free));
        let parent = parent_pids().unwrap()[&me];
        if let Ok(parent_created) = started_by_pid(parent) {
            let parent = Owner {
                pid: parent,
                created: parent_created,
            };
            assert!(Real.descends_from(me, &parent));
            assert!(
                !Real.descends_from(parent.pid, &this),
                "a parent is not its child's child"
            );
        }
        // The real runner reads this process's program the way the record keeps it.
        assert_eq!(Real.image_of(me).as_deref(), Some(image.as_str()));
    }
}
