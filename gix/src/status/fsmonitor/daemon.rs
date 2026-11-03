use crate::{Result, bstr::BStr};

pub(super) fn query(repo: &crate::Repository, token: &BStr) -> Result<Vec<u8>> {
    let git_dir = repo.realpath(repo.git_dir())?;
    // shortcut: remote Git directories can use a different socket location; fall back to scanning until supported.
    gix_fsmonitor::client::daemon::query(
        &git_dir.join("fsmonitor--daemon.ipc"),
        token,
        || repo.command_context().map(Err),
        Default::default(),
    )
}
