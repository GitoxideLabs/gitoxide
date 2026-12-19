#[cfg(feature = "async")]
mod asynchronous;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod incremental;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod watcher;
#[cfg(windows)]
mod windows;
