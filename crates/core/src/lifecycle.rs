//! M3 Lifecycle Watcher: domain types and traits. No I/O here.

use std::fmt;

/// The only process facts this app may ever see: a name and a PID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pid(pub u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub name: String,
    pub pid: Pid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameState {
    Stopped,
    Running(Pid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleEvent {
    Started(Pid),
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleError {
    ProcessListUnavailable,
    LaunchFailed,
    /// A game file write was refused because Deadlock is running.
    GameRunning,
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProcessListUnavailable => write!(f, "could not list running processes"),
            Self::LaunchFailed => write!(f, "could not start Deadlock through Steam"),
            Self::GameRunning => write!(f, "Deadlock is running, so game files are locked"),
        }
    }
}

impl std::error::Error for LifecycleError {}

/// Lists running processes by name and PID. Nothing else.
pub trait ProcessLister {
    fn list(&self) -> Result<Vec<ProcessInfo>, LifecycleError>;
}

pub trait GameLifecycle {
    fn state(&self) -> Result<GameState, LifecycleError>;
    /// Call on a timer. Returns an event when the state changed since the last call.
    fn poll(&mut self) -> Result<Option<LifecycleEvent>, LifecycleError>;
    /// Opens `steam://rungameid/1422450`.
    fn launch(&self) -> Result<(), LifecycleError>;
}

/// Every module that writes to the game folder must pass this first.
pub trait WriteGate {
    fn ensure_writable(&self) -> Result<(), LifecycleError>;
}

/// Opens a link with the system's default handler.
pub trait UrlOpener {
    fn open(&self, url: &str) -> Result<(), LifecycleError>;
}
