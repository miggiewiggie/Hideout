use std::process::Command;

use hub_core::lifecycle::{LifecycleError, UrlOpener};

/// Opens `steam://` links with the system's default handler.
pub struct SystemOpener;

impl UrlOpener for SystemOpener {
    fn open(&self, url: &str) -> Result<(), LifecycleError> {
        // Steam links only. Nothing else is ever opened.
        if !url.starts_with("steam://") {
            return Err(LifecycleError::LaunchFailed);
        }
        let mut command = if cfg!(windows) {
            Command::new("explorer")
        } else {
            Command::new("xdg-open")
        };
        // Explorer reports a non-zero exit code even when it works,
        // so only a failure to start counts as an error.
        command
            .arg(url)
            .status()
            .map(|_| ())
            .map_err(|_| LifecycleError::LaunchFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_other_links() {
        let err = SystemOpener.open("https://example.com").unwrap_err();
        assert_eq!(err, LifecycleError::LaunchFailed);
    }
}
