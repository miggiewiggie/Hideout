//! The API response cache shared by every module that talks to the web.
//! Matches the spec's table: key, payload, fetched_at, expires_at.

use std::fmt;

/// A storage failure. The message is for logs, not for users.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageError(pub String);

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "storage error: {}", self.0)
    }
}

impl std::error::Error for StorageError {}

/// Times are Unix seconds, passed in so tests don't need a clock.
pub trait ApiCache {
    /// The payload if it has not expired.
    fn get_fresh(&self, key: &str, now: i64) -> Result<Option<String>, StorageError>;
    /// The payload even if expired. Used when offline.
    fn get_stale(&self, key: &str) -> Result<Option<String>, StorageError>;
    fn put(
        &self,
        key: &str,
        payload: &str,
        fetched_at: i64,
        expires_at: i64,
    ) -> Result<(), StorageError>;
}
