//! Which processes another user owns. Overhead can't signal those, so the
//! Clear sheet shows them but won't pick them.

use std::collections::HashSet;

use overhead_core::process::Pid;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub fn foreign(pids: &[Pid]) -> HashSet<Pid> {
    let Ok(mut system) = System::new() else {
        return HashSet::new();
    };
    let me = sysinfo::get_current_pid().ok();
    let mut wanted: Vec<sysinfo::Pid> = pids.iter().map(|p| sysinfo::Pid::from_u32(*p)).collect();
    wanted.extend(me);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&wanted),
        true,
        ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
    );
    let Some(me) = me.and_then(|pid| system.process(pid)?.user_id().cloned()) else {
        return HashSet::new();
    };
    pids.iter()
        .copied()
        .filter(|pid| {
            system
                .process(sysinfo::Pid::from_u32(*pid))
                .and_then(|p| p.user_id())
                .is_some_and(|owner| *owner != me)
        })
        .collect()
}
