//! The hub's runner for local services (contract §8.13, v1.39): each command starts apart from
//! the hub and every app's job through the supervisor's `spawn_apart` (no window, no inherited
//! handle, no `HIDEOUT_` variable), and is waited on by its process handle, never polled. Health
//! is one bounded loopback GET.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_contract::module::{LaunchAddress, LoopbackHost};
use hideout_services::local::{http_ok, LocalServices, Owner, Runner, Started, RECORD_FILE};
use hideout_supervisor::launch_button::spawn_out_of_jobs;
use hideout_supervisor::win::{booted, started_by_pid, Process};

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
        // The new process must not stay in any job: the hub's own included.
        let p = spawn_out_of_jobs(program, args).inspect_err(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied {
                // (wake diagnosis) The usual cause: this hub was started from inside another
                // program's job that keeps its children in (an agent's or a terminal's shell).
                log::warn!(
                    "local services: Hideout itself runs inside a job its programs can't leave; \
                     start Hideout from the Start menu or Explorer, not from another program's \
                     shell"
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
