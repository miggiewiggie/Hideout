use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hub_core::lifecycle::{
    GameLifecycle, GameState, LifecycleError, LifecycleEvent, Pid, ProcessInfo, ProcessLister,
    UrlOpener, WriteGate,
};
use lifecycle::{ProcessWatcher, LAUNCH_URL};

#[derive(Clone, Default)]
struct FakeProcesses {
    list: Rc<RefCell<Vec<ProcessInfo>>>,
    broken: Rc<Cell<bool>>,
}

impl FakeProcesses {
    fn set(&self, names: &[(&str, u32)]) {
        *self.list.borrow_mut() = names
            .iter()
            .map(|(name, pid)| ProcessInfo {
                name: name.to_string(),
                pid: Pid(*pid),
            })
            .collect();
    }
}

impl ProcessLister for FakeProcesses {
    fn list(&self) -> Result<Vec<ProcessInfo>, LifecycleError> {
        if self.broken.get() {
            return Err(LifecycleError::ProcessListUnavailable);
        }
        Ok(self.list.borrow().clone())
    }
}

#[derive(Clone, Default)]
struct FakeOpener(Rc<RefCell<Vec<String>>>);

impl UrlOpener for FakeOpener {
    fn open(&self, url: &str) -> Result<(), LifecycleError> {
        self.0.borrow_mut().push(url.to_string());
        Ok(())
    }
}

fn watcher() -> (
    FakeProcesses,
    FakeOpener,
    ProcessWatcher<FakeProcesses, FakeOpener>,
) {
    let processes = FakeProcesses::default();
    let opener = FakeOpener::default();
    let watcher = ProcessWatcher::new(processes.clone(), opener.clone());
    (processes, opener, watcher)
}

#[test]
fn reports_stopped_when_the_game_is_absent() {
    let (processes, _, watcher) = watcher();
    processes.set(&[("explorer.exe", 4), ("steam.exe", 8)]);
    assert_eq!(watcher.state().unwrap(), GameState::Stopped);
}

#[test]
fn finds_the_game_ignoring_case() {
    let (processes, _, watcher) = watcher();
    processes.set(&[("Deadlock.EXE", 77)]);
    assert_eq!(watcher.state().unwrap(), GameState::Running(Pid(77)));
}

#[test]
fn ignores_look_alike_names() {
    let (processes, _, watcher) = watcher();
    processes.set(&[("deadlock.exe.bak", 1), ("notdeadlock.exe", 2)]);
    assert_eq!(watcher.state().unwrap(), GameState::Stopped);
}

#[test]
fn poll_reports_changes_once() {
    let (processes, _, mut watcher) = watcher();
    assert_eq!(watcher.poll().unwrap(), None);

    processes.set(&[("deadlock.exe", 10)]);
    assert_eq!(
        watcher.poll().unwrap(),
        Some(LifecycleEvent::Started(Pid(10)))
    );
    assert_eq!(watcher.poll().unwrap(), None);

    processes.set(&[]);
    assert_eq!(watcher.poll().unwrap(), Some(LifecycleEvent::Stopped));
    assert_eq!(watcher.poll().unwrap(), None);
}

#[test]
fn poll_reports_a_restart_between_polls() {
    let (processes, _, mut watcher) = watcher();
    processes.set(&[("deadlock.exe", 10)]);
    watcher.poll().unwrap();
    processes.set(&[("deadlock.exe", 11)]);
    assert_eq!(
        watcher.poll().unwrap(),
        Some(LifecycleEvent::Started(Pid(11)))
    );
}

#[test]
fn the_gate_blocks_writes_while_the_game_runs() {
    let (processes, _, watcher) = watcher();
    assert_eq!(watcher.ensure_writable(), Ok(()));

    processes.set(&[("deadlock.exe", 10)]);
    assert_eq!(watcher.ensure_writable(), Err(LifecycleError::GameRunning));

    processes.set(&[]);
    assert_eq!(watcher.ensure_writable(), Ok(()));
}

#[test]
fn the_gate_fails_closed_when_the_list_is_unavailable() {
    let (processes, _, watcher) = watcher();
    processes.broken.set(true);
    assert_eq!(
        watcher.ensure_writable(),
        Err(LifecycleError::ProcessListUnavailable)
    );
}

#[test]
fn launch_opens_only_the_steam_link() {
    let (_, opener, watcher) = watcher();
    watcher.launch().unwrap();
    assert_eq!(*opener.0.borrow(), vec![LAUNCH_URL.to_string()]);
    assert_eq!(LAUNCH_URL, "steam://rungameid/1422450");
}
