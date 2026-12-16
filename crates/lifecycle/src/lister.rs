use hub_core::lifecycle::{LifecycleError, Pid, ProcessInfo, ProcessLister};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// Asks sysinfo for the process list and keeps only the name and PID.
pub struct SysinfoLister;

impl ProcessLister for SysinfoLister {
    fn list(&self) -> Result<Vec<ProcessInfo>, LifecycleError> {
        let mut system = System::new();
        // `nothing()` skips everything optional. Name and PID always come back.
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        Ok(system
            .processes()
            .iter()
            .map(|(pid, process)| ProcessInfo {
                name: process.name().to_string_lossy().into_owned(),
                pid: Pid(pid.as_u32()),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_this_test_process() {
        let list = SysinfoLister.list().unwrap();
        assert!(list.iter().any(|p| p.pid == Pid(std::process::id())));
    }
}
