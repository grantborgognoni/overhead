//! Physical footprint and listening ports through libproc.

use libproc::libproc::bsd_info::BSDInfo;
use libproc::libproc::file_info::{ListFDs, ProcFDType, pidfdinfo};
use libproc::libproc::net_info::{SocketFDInfo, SocketInfoKind, TcpSIState};
use libproc::libproc::pid_rusage::{RUsageInfoV2, pidrusage};
use libproc::libproc::proc_pid::{listpidinfo, pidinfo};

use std::ffi::CStr;

use crate::process::Pid;
use crate::room::Pressure;

/// The kernel's pressure level and its estimate of free memory, in percent.
pub(super) fn memory_status() -> Option<(Pressure, u64)> {
    let pressure = match sysctl_int(c"kern.memorystatus_vm_pressure_level")? {
        4 => Pressure::Critical,
        2 => Pressure::Warning,
        _ => Pressure::Normal,
    };
    let percent_free = sysctl_int(c"kern.memorystatus_level")?.clamp(0, 100);
    Some((pressure, percent_free as u64))
}

#[allow(unsafe_code)]
fn sysctl_int(name: &CStr) -> Option<i32> {
    let mut value: i32 = 0;
    let mut size = std::mem::size_of::<i32>();
    // SAFETY: `value` and `size` describe a valid, writable i32, and the name
    // is a NUL-terminated string.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == std::mem::size_of::<i32>()).then_some(value)
}

/// The figure Activity Monitor shows as Memory. Unlike resident size it
/// counts compressed and swapped pages and leaves out shared library pages.
pub(super) fn footprint(pid: Pid) -> Option<u64> {
    pidrusage::<RUsageInfoV2>(i32::try_from(pid).ok()?)
        .ok()
        .map(|usage| usage.ri_phys_footprint)
}

pub(super) fn listening_ports(pid: Pid) -> Vec<u16> {
    let Ok(pid) = i32::try_from(pid) else {
        return Vec::new();
    };
    let Ok(info) = pidinfo::<BSDInfo>(pid, 0) else {
        return Vec::new();
    };
    let Ok(fds) = listpidinfo::<ListFDs>(pid, info.pbi_nfiles as usize) else {
        return Vec::new();
    };
    let mut ports: Vec<u16> = fds
        .iter()
        .filter(|fd| matches!(ProcFDType::from(fd.proc_fdtype), ProcFDType::Socket))
        .filter_map(|fd| pidfdinfo::<SocketFDInfo>(pid, fd.proc_fd).ok())
        .filter_map(|socket| listening_port(&socket))
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

#[allow(unsafe_code)]
fn listening_port(socket: &SocketFDInfo) -> Option<u16> {
    if !matches!(
        SocketInfoKind::from(socket.psi.soi_kind),
        SocketInfoKind::Tcp
    ) {
        return None;
    }
    // SAFETY: the kernel fills the `pri_tcp` member when `soi_kind` is TCP,
    // and every member is plain integers, so any bit pattern is valid.
    let tcp = unsafe { socket.psi.soi_proto.pri_tcp };
    if !matches!(TcpSIState::from(tcp.tcpsi_state), TcpSIState::Listen) {
        return None;
    }
    // The port is in network byte order in the low 16 bits.
    Some(u16::from_be(tcp.tcpsi_ini.insi_lport as u16))
}
