//! Proportional memory and listening ports from `/proc`.

use std::collections::{HashMap, HashSet};
use std::fs;

use crate::process::Pid;
use crate::room::Pressure;

/// Memory pressure stall information: the share of the last 10 seconds in
/// which some or all tasks waited on memory.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stall {
    some: f32,
    full: f32,
}

impl Stall {
    /// Any steady stall means the kernel is already reclaiming hard. A full
    /// stall means nothing could run.
    pub(super) fn pressure(self) -> Pressure {
        if self.full >= 5.0 || self.some >= 40.0 {
            Pressure::Critical
        } else if self.some >= 10.0 {
            Pressure::Warning
        } else {
            Pressure::Normal
        }
    }
}

/// Absent on kernels without PSI.
pub(super) fn memory_stall() -> Option<Stall> {
    parse_stall(&fs::read_to_string("/proc/pressure/memory").ok()?)
}

fn parse_stall(text: &str) -> Option<Stall> {
    let avg10 = |kind: &str| -> Option<f32> {
        let line = text.lines().find(|l| l.starts_with(kind))?;
        line.split_whitespace()
            .find_map(|field| field.strip_prefix("avg10="))?
            .parse()
            .ok()
    };
    Some(Stall {
        some: avg10("some")?,
        full: avg10("full").unwrap_or(0.0),
    })
}

/// When a process started, in Unix seconds: boot time plus field 22 of
/// `/proc/<pid>/stat`. Derived the same way every time, so a process keeps
/// one start time; sysinfo's own figure can differ by a second between
/// reads, which breaks matching a process by pid and start time.
pub(super) fn start_time(pid: Pid, boot: u64) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_start_ticks(&stat).map(|ticks| boot + ticks / USER_HZ)
}

/// Clock ticks per second in `/proc`, 100 on every mainstream kernel.
const USER_HZ: u64 = 100;

/// Boot time in Unix seconds, from the `btime` line of `/proc/stat`.
pub(super) fn boot_time() -> Option<u64> {
    fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
}

/// Field 22, counted after the command name, which may hold spaces and
/// parentheses, so parsing starts after its last `)`.
fn parse_start_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Proportional set size: each shared page is split between the processes
/// that map it, so totals across processes add up.
pub(super) fn pss(pid: Pid) -> Option<u64> {
    parse_pss(&fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?)
}

/// Socket inodes in the listening state, with their ports.
pub(super) fn listening_sockets() -> HashMap<u64, u16> {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .flat_map(|table| parse_listeners(&table))
        .collect()
}

pub(super) fn listening_ports(pid: Pid, sockets: &HashMap<u64, u16>) -> Vec<u16> {
    let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    let ports: HashSet<u16> = fds
        .filter_map(|fd| fs::read_link(fd.ok()?.path()).ok())
        .filter_map(|target| {
            let inode = target
                .to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')?;
            sockets.get(&inode.parse().ok()?).copied()
        })
        .collect();
    let mut ports: Vec<u16> = ports.into_iter().collect();
    ports.sort_unstable();
    ports
}

fn parse_pss(rollup: &str) -> Option<u64> {
    let line = rollup.lines().find(|l| l.starts_with("Pss:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// Rows of `/proc/net/tcp` in state `0A` (listen), as inode and port.
fn parse_listeners(table: &str) -> Vec<(u64, u16)> {
    table
        .lines()
        .skip(1)
        .filter_map(|row| {
            let cols: Vec<&str> = row.split_whitespace().collect();
            if cols.get(3) != Some(&"0A") {
                return None;
            }
            let port = u16::from_str_radix(cols.get(1)?.rsplit_once(':')?.1, 16).ok()?;
            let inode = cols.get(9)?.parse().ok()?;
            Some((inode, port))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pss_from_smaps_rollup() {
        let rollup = "55d0c0000000-7ffd00000000 ---p 00000000 00:00 0 [rollup]\n\
                      Rss:              204800 kB\n\
                      Pss:              102400 kB\n\
                      Pss_Anon:          90000 kB\n";
        assert_eq!(parse_pss(rollup), Some(102400 * 1024));
        assert_eq!(parse_pss("Rss: 1 kB\n"), None);
    }

    #[test]
    fn reads_the_start_ticks() {
        let stat = "4242 (node (a) b) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 2 0 0 20 0 11 0 987654 1000 200";
        assert_eq!(parse_start_ticks(stat), Some(987_654));
    }

    #[test]
    fn reads_memory_stall() {
        let psi = "some avg10=12.50 avg60=3.00 avg300=1.00 total=123\n\
                   full avg10=0.40 avg60=0.10 avg300=0.00 total=45\n";
        let stall = parse_stall(psi).expect("parses");
        assert_eq!(
            stall,
            Stall {
                some: 12.5,
                full: 0.4
            }
        );
        assert_eq!(stall.pressure(), Pressure::Warning);
    }

    #[test]
    fn reads_listening_sockets() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
           0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41234 1 0000000000000000 100 0 0 10 0\n\
           1: 0100007F:D2F0 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 41299 1 0000000000000000 20 4 30 10 -1\n";
        assert_eq!(parse_listeners(table), vec![(41234, 8080)]);
    }
}
