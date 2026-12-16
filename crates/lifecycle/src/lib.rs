//! M3 Process Lifecycle Watcher. Reads process names and PIDs only.

mod lister;
mod opener;

pub use lister::SysinfoLister;
pub use opener::SystemOpener;

use hub_core::lifecycle::{
    GameLifecycle, GameState, LifecycleError, LifecycleEvent, ProcessLister, UrlOpener, WriteGate,
};

// TODO(verify): confirm the process name on a PC that is running Deadlock.
pub const GAME_PROCESS: &str = "deadlock.exe";
pub const LAUNCH_URL: &str = "steam://rungameid/1422450";

pub struct ProcessWatcher<L, O> {
    lister: L,
    opener: O,
    last: GameState,
}

impl<L: ProcessLister, O: UrlOpener> ProcessWatcher<L, O> {
    pub fn new(lister: L, opener: O) -> Self {
        Self {
            lister,
            opener,
            last: GameState::Stopped,
        }
    }

    fn current(&self) -> Result<GameState, LifecycleError> {
        let processes = self.lister.list()?;
        let game = processes
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(GAME_PROCESS));
        Ok(game.map_or(GameState::Stopped, |p| GameState::Running(p.pid)))
    }
}

impl<L: ProcessLister, O: UrlOpener> GameLifecycle for ProcessWatcher<L, O> {
    fn state(&self) -> Result<GameState, LifecycleError> {
        self.current()
    }

    fn poll(&mut self) -> Result<Option<LifecycleEvent>, LifecycleError> {
        let now = self.current()?;
        let event = match (self.last, now) {
            (GameState::Running(a), GameState::Running(b)) if a != b => {
                Some(LifecycleEvent::Started(b))
            }
            (GameState::Stopped, GameState::Running(pid)) => Some(LifecycleEvent::Started(pid)),
            (GameState::Running(_), GameState::Stopped) => Some(LifecycleEvent::Stopped),
            _ => None,
        };
        self.last = now;
        Ok(event)
    }

    fn launch(&self) -> Result<(), LifecycleError> {
        self.opener.open(LAUNCH_URL)
    }
}

/// Fails closed: if the process list can't be read, writes are refused.
impl<L: ProcessLister, O: UrlOpener> WriteGate for ProcessWatcher<L, O> {
    fn ensure_writable(&self) -> Result<(), LifecycleError> {
        match self.current()? {
            GameState::Running(_) => Err(LifecycleError::GameRunning),
            GameState::Stopped => Ok(()),
        }
    }
}
