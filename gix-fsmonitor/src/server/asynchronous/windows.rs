use std::path::Path;

use gix_error::{ErrorExt, Result, ResultExt, bail, message};
use tokio::sync::oneshot;

use crate::server::{self, Context, Options};

/// Ownership of an asynchronously served endpoint and its native worker.
#[must_use = "dropping the handle requests shutdown"]
pub struct Handle {
    inner: server::Handle,
    finished: oneshot::Receiver<()>,
}

impl Handle {
    /// The normalized native IPC endpoint owned by this instance.
    pub fn endpoint(&self) -> &Path {
        self.inner.endpoint()
    }

    /// Request shutdown without waiting. This targets only the owned server instance.
    pub fn request_shutdown(&self) {
        self.inner.request_shutdown();
    }

    /// Await server exit and safe release of native watches and the endpoint.
    pub async fn wait(mut self) -> Result {
        // The sender's drop also signals a panic. Join off the executor to retain its cause.
        let _ = (&mut self.finished).await;
        tokio::task::spawn_blocking(move || self.inner.join())
            .await
            .or_raise(|| message("joining the filesystem monitor thread"))?
    }

    /// Request shutdown and await safe resource release. Cancellation still requests cleanup.
    pub async fn shutdown(self) -> Result {
        self.request_shutdown();
        self.wait().await
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.inner.request_shutdown();
        // Detach the thread so dropping or cancelling a handle cannot block the executor.
        self.inner.worker.take();
    }
}

/// Start the Windows server, awaiting endpoint binding and complete native registration.
/// Cancelling startup requests cleanup, including during native registration.
pub async fn spawn(context: Context, options: Options) -> Result<Handle> {
    // Tokio's pipe can retain a previous client's buffered read across disconnect. Use the
    // native server's single pipe instance, which drains each overlapped operation before reuse.
    let (ready, receive) = oneshot::channel();
    let (complete, finished) = oneshot::channel();
    let inner = server::start_worker(
        context,
        options,
        false,
        |_| gix_notify::Watcher::new(Default::default()),
        move |endpoint| {
            ready
                .send(endpoint)
                .map_err(|_| message("filesystem monitor startup was cancelled").raise())
        },
        move || {
            let _ = complete.send(());
        },
    )?;
    let mut handle = Handle { inner, finished };
    match receive.await {
        Ok(endpoint) => handle.inner.endpoint = endpoint,
        Err(_) => {
            handle.wait().await?;
            bail!(message("filesystem monitor exited before reporting readiness"));
        }
    }
    Ok(handle)
}
