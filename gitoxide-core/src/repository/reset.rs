pub(crate) mod function {
    use gix::{Result, bstr::ByteSlice, error::ResultExt, repository::reset::Mode};

    use super::Options;

    pub fn reset(
        mut repo: gix::Repository,
        err: &mut dyn std::io::Write,
        Options { mode, revspec }: Options,
    ) -> Result<()> {
        // Like clone and fetch, the CLI installs a generic identity so reflog writing works even without
        // a configured committer.
        repo.committer_or_set_generic_fallback()?;
        let outcome = repo.reset(revspec.as_str(), mode)?;
        if mode == Mode::Hard {
            let commit = repo.find_commit(outcome.target_id)?;
            let summary = commit.message_raw_sloppy().lines().next().unwrap_or_default();
            writeln!(
                err,
                "HEAD is now at {} {}",
                &outcome.target_id.to_string()[..7],
                String::from_utf8_lossy(summary)
            )
            .or_error()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The revision to reset `HEAD` to, like `HEAD~1` or a branch name.
    pub revspec: String,
    /// How to treat index and worktree during the reset.
    pub mode: gix::repository::reset::Mode,
}
