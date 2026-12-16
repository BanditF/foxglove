//! The route's [`Machine`] on this PC: the loopback list read, the tool by its path from the
//! route's data, DXGI for free graphics memory, and Thicket's lock and reservation files.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::{expand, http, lock, tool, vram, Held, LocalSpec, Machine, Ran};

/// The real machine for one route.
pub struct RealMachine {
    address: String,
    list_path: String,
    tool: PathBuf,
    gpu_lock: PathBuf,
    reservation: PathBuf,
    /// The hub's `hub.gaming` as last told.
    gaming: AtomicBool,
}

impl RealMachine {
    /// For `spec`, the tool's `%NAME%` expanded from this process's environment.
    pub fn new(spec: &LocalSpec) -> RealMachine {
        RealMachine::with_env(spec, &|n| std::env::var(n).ok())
    }

    /// For `spec`, `%NAME%` expanded with `parent`.
    pub fn with_env(spec: &LocalSpec, parent: &dyn Fn(&str) -> Option<String>) -> RealMachine {
        RealMachine {
            address: spec.address.clone(),
            list_path: spec.list.path.clone(),
            tool: PathBuf::from(expand(&spec.lms, parent)),
            gpu_lock: spec.gpu_lock.clone(),
            reservation: spec.reservation.clone(),
            gaming: AtomicBool::new(false),
        }
    }

    /// The GPU lock file this machine locks: the spec's, which is the arbiter's data (#1874).
    pub fn gpu_lock(&self) -> &std::path::Path {
        &self.gpu_lock
    }

    /// The tool's path, expanded.
    pub fn tool(&self) -> &std::path::Path {
        &self.tool
    }
}

impl Machine for RealMachine {
    fn list(&self, limit: Duration) -> Option<Value> {
        http::get_json(&self.address, &self.list_path, limit)
    }

    fn tool_present(&self) -> bool {
        self.tool.is_absolute() && self.tool.is_file()
    }

    fn run_tool(&self, args: &[String], limit: Duration) -> Ran {
        if !self.tool_present() {
            return Ran::NotStarted;
        }
        tool::run(&self.tool, args, limit)
    }

    fn free_vram_mib(&self) -> Option<u64> {
        vram::free_mib()
    }

    fn reserved_file(&self) -> bool {
        self.reservation.exists()
    }

    fn gaming(&self) -> bool {
        self.gaming.load(Ordering::SeqCst)
    }

    fn set_gaming(&self, on: bool) {
        self.gaming.store(on, Ordering::SeqCst);
    }

    fn process(&self, pid: u32) -> super::Proc {
        super::proc::state(pid)
    }

    fn boot_secs(&self) -> Option<u64> {
        super::proc::boot_secs()
    }

    fn lock(&self, purpose: &str, wait: Duration, waiting: &mut dyn FnMut()) -> Option<Held> {
        lock::acquire(&self.gpu_lock, purpose, wait, waiting).map(Held::new)
    }
}
