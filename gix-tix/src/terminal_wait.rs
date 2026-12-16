use std::{
    future::pending,
    io::{self, IsTerminal},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use crossterm::event::{self, Event};
use gix::{
    Result,
    error::{ResultExt, message},
    notify::plumbing::{Budget, Loss, Watch, Watcher},
};
use signal_hook::{
    consts::{SIGHUP, SIGWINCH, TERM_SIGNALS},
    low_level,
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    runtime,
    sync::Notify,
};

use crate::{FilesystemMonitor, interrupt, read_terminal_event};

pub(crate) struct Wait {
    tty: AsyncFd<OwnedFd>,
    signals: tokio::net::UnixStream,
    signal_ids: Vec<signal_hook::SigId>,
    cwd: Watcher,
    cwd_wake: Arc<Notify>,
    cwd_path: Option<PathBuf>,
    cwd_retry: Option<Instant>,
    runtime: runtime::Runtime,
}

impl Wait {
    pub(crate) fn new() -> Result<Self> {
        // Initialize Crossterm's SIGWINCH handler before registering the wake for its resize event.
        event::poll(Duration::ZERO).or_error()?;
        let stdin = io::stdin();
        let tty = if stdin.is_terminal() {
            stdin.as_fd().try_clone_to_owned()
        } else {
            std::fs::File::options()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .map(Into::into)
        }
        .or_raise(|| message("could not open terminal input for event waits"))?;
        let (read_signals, write_signals) = UnixStream::pair().or_error()?;
        read_signals.set_nonblocking(true).or_error()?;
        let runtime = runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .or_error()?;
        let (tty, signals) = {
            let _entered = runtime.enter();
            #[allow(
                deprecated,
                reason = "the owned terminal descriptor stays open and unchanged until deregistration"
            )]
            let tty = AsyncFd::with_interest(tty, Interest::READABLE | Interest::ERROR).or_error()?;
            (tty, tokio::net::UnixStream::from_std(read_signals).or_error()?)
        };
        let cwd_wake = Arc::new(Notify::new());
        let mut cwd = Watcher::new(Default::default())?;
        let wake = cwd_wake.clone();
        cwd.set_waker(move || wake.notify_one());
        let mut wait = Self {
            tty,
            signals,
            signal_ids: Vec::new(),
            cwd,
            cwd_wake,
            cwd_path: None,
            cwd_retry: None,
            runtime,
        };
        for signal in TERM_SIGNALS.iter().copied().chain([SIGHUP, SIGWINCH]) {
            wait.signal_ids
                .push(low_level::pipe::register(signal, write_signals.try_clone().or_error()?).or_error()?);
        }
        Ok(wait)
    }

    pub(crate) fn watch_cwd(&mut self, path: Option<&Path>) {
        let now = Instant::now();
        if self.cwd.is_ready() {
            let batch = self.cwd.drain(Budget::default());
            if batch.error.is_some() || batch.loss.is_some_and(|loss| loss != Loss::WatchSetChanged) {
                self.cwd_retry.get_or_insert(now);
            }
        }
        if self.cwd_path.as_deref() != path || self.cwd_retry.is_some_and(|deadline| deadline <= now) {
            self.cwd_path = path.map(Path::to_owned);
            self.cwd_retry = self
                .cwd
                .replace(path.map(|path| Watch {
                    path: path.to_owned(),
                    recursive: false,
                }))
                .err()
                .map(|error| {
                    tracing::warn!(%error, "could not watch the current working directory");
                    now + Duration::from_secs(1)
                });
        }
    }

    pub(crate) fn wait(
        &self,
        monitor: Option<&FilesystemMonitor>,
        refresh_status: bool,
        timeout: Option<Duration>,
    ) -> io::Result<Option<Event>> {
        let deadline = timeout
            .map(|duration| Instant::now() + duration)
            .into_iter()
            .chain(self.cwd_retry)
            .min();
        self.runtime.block_on(async {
            loop {
                if interrupt::requested() || self.cwd.is_ready() {
                    return Ok(None);
                }
                // Crossterm can have parsed events buffered after the TTY stops being readable.
                if event::poll(Duration::ZERO)? {
                    return read_terminal_event();
                }
                if deadline.is_some_and(|deadline| deadline <= Instant::now()) {
                    return Ok(None);
                }
                tokio::select! {
                    ready = self.tty.ready(Interest::READABLE | Interest::ERROR) => {
                        let mut ready = ready?;
                        // shortcut: catch idle hangups here until Crossterm handles EOF itself.
                        if ready.ready().is_read_closed() || ready.ready().is_error() {
                            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "terminal input disconnected"));
                        }
                        ready.clear_ready();
                    }
                    ready = self.signals.readable() => {
                        ready?;
                        match self.signals.try_read(&mut [0; 256]) {
                            Ok(_) => return Ok(None),
                            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {},
                            Err(err) => return Err(err),
                        }
                    }
                    () = self.cwd_wake.notified() => return Ok(None),
                    () = async {
                        match monitor {
                            Some(monitor) => monitor.repository.ready_with_status_async(&monitor.status).await,
                            None => pending().await,
                        }
                    } => return Ok(None),
                    () = async {
                        match monitor.and_then(|monitor| monitor.status.as_ref()).filter(|_| refresh_status) {
                            Some(status) => status.ready_async().await,
                            None => pending().await,
                        }
                    } => return Ok(None),
                    () = async {
                        match deadline {
                            Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                            None => pending().await,
                        }
                    } => return Ok(None),
                }
            }
        })
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        for signal in self.signal_ids.drain(..) {
            low_level::unregister(signal);
        }
    }
}
