use std::ffi::{OsStr, OsString};

use gix::{
    ObjectId, Result,
    error::{OptionExt, ResultExt, bail, message},
};

use crate::{
    edit::{self, review::Finish},
    history::{self, HistoryGraph},
};

#[derive(Debug, clap::Subcommand)]
pub(super) enum Command {
    /// Expose the reviewed history as worktree changes and print the review commit and change IDs.
    Start {
        /// A strict ancestor of the reviewed tip.
        #[arg(long, value_name = "BASE")]
        base: OsString,
        /// The commit at the tip of the history to review.
        #[arg(default_value = "HEAD", value_name = "TIP")]
        tip: OsString,
    },
    /// Integrate a clean review, return to its saved checkout, and print the finished commit and change IDs.
    Finish {
        /// The review commit. Defaults to the only active review in HEAD's ancestry.
        #[arg(value_name = "REVIEW")]
        revision: Option<OsString>,
        /// Choose a detached return checkout at the reviewed tip or one of its descendants.
        #[arg(long, value_name = "REV")]
        return_to: Option<OsString>,
    },
}

pub(super) fn run(repository: &gix::Repository, command: Command) -> Result<()> {
    let _guard = edit::mutation_lock(repository)?;
    edit::rebase::session::ensure_idle(repository)?;
    let commit_id = match command {
        Command::Start { base, tip } => start(repository, &base, &tip)?,
        Command::Finish { revision, return_to } => finish(repository, revision.as_deref(), return_to.as_deref())?,
    };
    println!(
        "{}",
        crate::change_id::display(repository, commit_id, commit_id.kind().len_in_hex())?
    );
    Ok(())
}

fn start(repository: &gix::Repository, base: &OsStr, tip: &OsStr) -> Result<ObjectId> {
    let (tip, resolved_graph) = super::resolve_commit(repository, tip, "review tip")?;
    let (base, _) = super::resolve_commit(repository, base, "review base")?;
    let graph = match resolved_graph {
        Some(graph) => graph,
        None => explicit_graph(repository, &[tip.to_string().into()])?,
    };
    gix::error::ensure!(
        graph.is_in_edit_scope(tip) && !graph.is_read_only(tip),
        "the review tip must be in visible history"
    );
    gix::error::ensure!(
        graph.is_in_edit_scope(base),
        "the review base must be in the loaded history"
    );
    gix::error::ensure!(
        !edit::review::is_review(&repository.find_commit(tip)?.decode()?.into_owned()?),
        "the review tip is already a review commit"
    );

    let started = edit::review::start(repository.git_dir(), repository.is_bare(), &graph, tip, base)?;
    if let Err(err) = crate::clear_undo_history(repository.git_dir(), repository.is_bare()) {
        eprintln!("warning: review prepared, but undo history was not cleared: {err:#}");
    }
    if let Some(err) = started.checkout_error {
        return Err(err).or_raise(|| {
            message!(
                "prepared review {} at {} but checkout did not complete. Resolve the checkout error and switch to the review commit",
                started.reference, started.commit
            )
        });
    }
    Ok(started.commit)
}

fn finish(repository: &gix::Repository, revision: Option<&OsStr>, return_to: Option<&OsStr>) -> Result<ObjectId> {
    let (fallback, graph) = match return_to {
        Some(revision) => {
            let (target, _) = super::resolve_commit(repository, revision, "review return target")?;
            let graph = explicit_graph(repository, &["HEAD".into(), target.to_string().into()])?;
            gix::error::ensure!(
                graph.is_in_edit_scope(target)
                    && !graph.is_read_only(target)
                    && !edit::review::is_review(&repository.find_commit(target)?.decode()?.into_owned()?),
                "the review return target must be a visible non-review commit"
            );
            (Some(target), graph)
        }
        None => (None, edit::loaded_view_graph(repository)?),
    };
    let review = match revision {
        Some(revision) => super::resolve_commit(repository, revision, "review commit")?.0,
        None => {
            let head = repository.head_id()?.detach();
            let roots = history::all_review_roots(repository)?;
            let mut candidates = roots.into_iter().filter(|root| graph.is_ancestor(root.id, head));
            let candidate = candidates
                .next()
                .ok_or_raise(|| message("no active review in HEAD's ancestry"))?;
            gix::error::ensure!(
                candidates.next().is_none(),
                "multiple active reviews are in HEAD's ancestry. Pass the review commit or change ID explicitly"
            );
            candidate.id
        }
    };
    match edit::review::finish_with_progress(repository.clone(), &graph, review, fallback, Default::default(), |_| {})?
    {
        Finish::Complete(finished) => {
            super::record_undo(repository, "finish review", Ok(finished.outcome.ref_changes));
            if let Some(notice) = finished.outcome.notice {
                eprintln!("{notice}");
            }
            Ok(finished.commit)
        }
        Finish::SelectReturn { tip } => {
            bail!("the recorded review return target is missing. Use --return-to with {tip} or one of its descendants")
        }
        Finish::Conflict(_) => bail!("finishing the review would cause a merge conflict"),
    }
}

fn explicit_graph(repository: &gix::Repository, revisions: &[OsString]) -> Result<HistoryGraph> {
    let hidden = history::available_hidden_revisions(repository, &[], true)?.0;
    edit::loaded_explicit_view_graph(repository, revisions, &hidden)
}
