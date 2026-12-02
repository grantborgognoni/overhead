//! The real machine, read through sysinfo with a platform module for memory
//! and ports. sysinfo has no honest memory figure on macOS or Linux, so
//! those come from libproc and `/proc`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysinfo::{ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, Uid, UpdateKind};

use crate::process::{Detail, Markers, MemoryMetric, Pid, ProcessInfo, ProcessSource};
use crate::reclaim::{ProcessControl, Signal, SignalError};
#[cfg(feature = "sim")]
use crate::room::Budget;
use crate::room::{Pressure, Room};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

/// Reads and signals the processes of this machine.
pub struct SystemSource {
    system: System,
    me: Option<Uid>,
    #[cfg(target_os = "linux")]
    boot: Option<u64>,
    /// Set in budget mode: memory of the counted processes is scaled up.
    #[cfg(feature = "sim")]
    budget: Option<Budget>,
}

impl SystemSource {
    /// Reads the machine. With the `sim` feature, in budget mode when the
    /// environment asks for it.
    pub fn new() -> io::Result<Self> {
        let mut system = System::new().map_err(io::Error::other)?;
        let me = sysinfo::get_current_pid().ok().and_then(|pid| {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                true,
                ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
            );
            system.process(pid)?.user_id().cloned()
        });
        Ok(SystemSource {
            system,
            me,
            #[cfg(target_os = "linux")]
            boot: linux::boot_time(),
            #[cfg(feature = "sim")]
            budget: Budget::from_env(),
        })
    }

    /// Reads the machine as the pretend one `budget` describes.
    #[cfg(feature = "sim")]
    pub fn with_budget(budget: Budget) -> io::Result<Self> {
        let mut source = Self::new()?;
        source.budget = Some(budget);
        Ok(source)
    }

    fn refresh(&mut self, pid: Pid) -> Option<&sysinfo::Process> {
        let pid = sysinfo::Pid::from_u32(pid);
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
        );
        self.system
            .process(pid)
            .filter(|p| p.status() != ProcessStatus::Zombie)
    }

    /// A process's start time, derived the same way on every read.
    fn started(&self, p: &sysinfo::Process) -> u64 {
        #[cfg(target_os = "linux")]
        if let Some(start) = self
            .boot
            .and_then(|boot| linux::start_time(p.pid().as_u32(), boot))
        {
            return start;
        }
        p.start_time()
    }

    /// In budget mode, the scale for a process the budget counts.
    #[cfg(feature = "sim")]
    fn counted(&self, p: &sysinfo::Process) -> Option<u64> {
        let budget = self.budget.as_ref()?;
        let exe = p.exe()?;
        exe.starts_with(&budget.exe_dir).then_some(budget.scale)
    }

    #[cfg(not(feature = "sim"))]
    fn counted(&self, _: &sysinfo::Process) -> Option<u64> {
        None
    }

    fn scaled(&self, pid: Pid, mut detail: Detail) -> Detail {
        let scale = self
            .system
            .process(sysinfo::Pid::from_u32(pid))
            .and_then(|p| self.counted(p));
        if let Some(scale) = scale {
            detail.memory = detail.memory.map(|m| m * scale);
        }
        detail
    }
}

impl ProcessSource for SystemSource {
    fn processes(&mut self) -> Vec<ProcessInfo> {
        // Read every time: a shell that execs its command keeps its pid, and
        // the whole table takes about 10 ms to read.
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_user(UpdateKind::OnlyIfNotSet)
            .without_tasks();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let me = self.me.as_ref();
        self.system
            .processes()
            .values()
            .filter(|p| p.status() != ProcessStatus::Zombie && p.thread_kind().is_none())
            .map(|p| {
                let pid = p.pid().as_u32();
                ProcessInfo {
                    pid,
                    parent: p
                        .parent()
                        .map(|pid| pid.as_u32())
                        .filter(|parent| *parent != pid),
                    start_time: self.started(p),
                    name: p.name().to_string_lossy().into_owned(),
                    cmd: p
                        .cmd()
                        .iter()
                        .map(|arg| arg.to_string_lossy().into_owned())
                        .collect(),
                    exe: p.exe().map(Path::to_path_buf),
                    cwd: p.cwd().map(live_path),
                    markers: Markers::from_environ(p.environ().iter().map(|v| v.as_os_str())),
                    memory: self
                        .counted(p)
                        .map_or(p.memory(), |scale| p.memory() * scale),
                    cpu_percent: p.cpu_usage(),
                    unreadable: p.cmd().is_empty()
                        && p.cwd().is_none()
                        && me.is_some_and(|me| p.user_id() == Some(me)),
                }
            })
            .collect()
    }

    fn detail(&mut self, pids: &[Pid]) -> HashMap<Pid, Detail> {
        #[cfg(target_os = "linux")]
        let sockets = linux::listening_sockets();
        pids.iter()
            .map(|&pid| {
                #[cfg(target_os = "macos")]
                let detail = Detail {
                    memory: macos::footprint(pid),
                    ports: macos::listening_ports(pid),
                };
                #[cfg(target_os = "linux")]
                let detail = Detail {
                    memory: linux::pss(pid),
                    ports: linux::listening_ports(pid, &sockets),
                };
                (pid, self.scaled(pid, detail))
            })
            .collect()
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn memory_metric(&self) -> MemoryMetric {
        if cfg!(target_os = "macos") {
            MemoryMetric::PhysFootprint
        } else {
            MemoryMetric::Pss
        }
    }

    /// The machine's room, or in budget mode the pretend machine's, from
    /// the counted processes as of the last [`ProcessSource::processes`].
    fn room(&mut self) -> Option<Room> {
        #[cfg(feature = "sim")]
        if let Some(budget) = &self.budget {
            let used = self
                .system
                .processes()
                .values()
                .filter_map(|p| Some(p.memory() * self.counted(p)?))
                .sum();
            return Some(budget.room(used));
        }
        room().ok()
    }
}

impl ProcessControl for SystemSource {
    fn start_time(&mut self, pid: Pid) -> Option<u64> {
        self.refresh(pid)?;
        let process = self.system.process(sysinfo::Pid::from_u32(pid))?;
        Some(self.started(process))
    }

    fn signal(&mut self, pid: Pid, start: u64, signal: Signal) -> Result<(), SignalError> {
        let me = self.me.clone();
        self.refresh(pid).ok_or(SignalError::Gone)?;
        let process = self
            .system
            .process(sysinfo::Pid::from_u32(pid))
            .ok_or(SignalError::Gone)?;
        // Checked again after this refresh, so the pid can't have been
        // reused since the caller looked.
        if self.started(process) != start {
            return Err(SignalError::Gone);
        }
        if me.is_none() || process.user_id() != me.as_ref() {
            return Err(SignalError::NotPermitted);
        }
        let signal = match signal {
            Signal::Terminate => sysinfo::Signal::Term,
            Signal::Kill => sysinfo::Signal::Kill,
            Signal::Pause => sysinfo::Signal::Stop,
            Signal::Resume => sysinfo::Signal::Continue,
        };
        match process.kill_with(signal) {
            Some(true) => Ok(()),
            _ => Err(SignalError::Failed),
        }
    }

    fn available_memory(&mut self) -> u64 {
        self.system.refresh_memory();
        self.system.available_memory()
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Linux reports the working directory of a deleted directory with a
/// ` (deleted)` suffix. Dropping it lets the existence check see the truth.
fn live_path(path: &Path) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path.to_path_buf(),
    }
}

/// How much room the machine has right now. It doesn't walk the process
/// table, so it's cheap enough to read before every command.
pub fn room() -> io::Result<Room> {
    let mut system = System::new().map_err(io::Error::other)?;
    system.refresh_memory();
    let total = system.total_memory();
    #[allow(unused_mut)]
    let mut room = Room {
        total,
        available: system.available_memory(),
        swap_used: system.used_swap(),
        pressure: Pressure::Normal,
    };
    #[cfg(target_os = "macos")]
    if let Some((pressure, percent_free)) = macos::memory_status() {
        room.pressure = pressure;
        // The kernel's own figure, the one Activity Monitor's pressure graph
        // is drawn from. It counts compressible memory that sysinfo misses.
        room.available = total / 100 * percent_free;
    }
    #[cfg(target_os = "linux")]
    if let Some(stall) = linux::memory_stall() {
        room.pressure = stall.pressure();
    }
    Ok(room)
}
