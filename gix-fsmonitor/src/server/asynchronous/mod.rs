//! Tokio server orchestration using the shared notification interpretation and token journal.
//!
//! Blocking [`crate::server::spawn()`] remains available with both features.
//!
//! On Unix, the server task needs a live Tokio runtime with I/O and timers through shutdown.
//! On Windows, a dedicated native thread serves the named pipe and reports startup and shutdown
//! to Tokio callers. Dropping a handle or cancelling startup or waiting requests shutdown.
//! Await [`Handle::shutdown()`] to observe resource release. Active exchanges have one
//! five-second deadline.

#[cfg(any(unix, test))]
mod unix;
#[cfg(unix)]
pub use unix::{Handle, spawn};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Handle, spawn};
