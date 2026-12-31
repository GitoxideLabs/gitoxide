//! Clients, daemon control, and an optional embeddable server for Git's filesystem monitor protocols.
//!
//! Repository configuration, index checkpoints, and status policy belong to the caller.
#![deny(missing_docs)]
#![deny(unsafe_code)]

/// Query filesystem monitor hooks and native daemons.
#[forbid(unsafe_code)]
pub mod client;

#[cfg(any(windows, test))]
mod pipe;
mod protocol;

#[cfg(feature = "async-tokio")]
mod asynchronous;

#[cfg(windows)]
#[allow(unsafe_code)]
mod named_pipe;

#[cfg(any(windows, test))]
mod windows_path;

#[cfg(feature = "server")]
pub mod server;

#[cfg(feature = "daemon")]
pub mod daemon;

fn require_absolute(path: &std::path::Path) -> std::io::Result<()> {
    if !path.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("filesystem monitor path must be absolute: {}", path.display()),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn normalize_endpoint(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let (parent, name) = endpoint_parts(path)?;
    Ok(gix_path::canonicalize(parent)?.join(name))
}

#[cfg(any(windows, feature = "server"))]
fn endpoint_parts(path: &std::path::Path) -> std::io::Result<(&std::path::Path, &std::ffi::OsStr)> {
    use std::io;

    // Resolve only the parent: the endpoint may not exist and must not follow a stale socket symlink.
    path.parent().zip(path.file_name()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "filesystem monitor endpoint must name a file",
        )
    })
}
