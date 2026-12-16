use std::ffi::OsString;

use gix::{
    Result,
    error::{ResultExt, bail, message},
};

use crate::edit::{self, delete::Perform};

#[derive(Debug, clap::Args)]
pub(super) struct Args {
    /// Git revision or Tix change ID of the commit to delete.
    #[arg(value_name = "REV")]
    revision: OsString,
}

pub(super) fn run(repository: &gix::Repository, args: Args) -> Result<()> {
    let _guard = edit::mutation_lock(repository)?;
    edit::rebase::session::ensure_idle(repository)?;
    gix::error::ensure!(
        !repository.head()?.is_unborn(),
        "cannot delete a commit from an unborn HEAD"
    );
    let (commit_id, resolved_graph) = super::resolve_commit(repository, &args.revision, "delete target")?;
    let graph = match resolved_graph {
        Some(graph) => graph,
        None => {
            let hidden = crate::history::available_hidden_revisions(repository, &[], true)?.0;
            edit::loaded_explicit_view_graph(repository, &["HEAD".into(), commit_id.to_string().into()], &hidden)?
        }
    };
    let Perform::Complete(outcome) = edit::delete::perform_conflict(
        repository.clone(),
        &graph,
        commit_id,
        edit::delete::Mode::Delete,
        |_| {},
    )?
    else {
        bail!("deleting {commit_id} would cause a merge conflict");
    };
    gix::error::ensure!(
        !outcome.ref_changes.is_empty(),
        "no mutable reference retains {commit_id} or an affected descendant"
    );
    if outcome.cancelled_review {
        if let Err(err) = edit::undo::clear(repository) {
            eprintln!("warning: review cancelled, but undo history was not cleared: {err:#}");
        }
        if let Some(return_to) = outcome.review_return {
            let (_, notice, _) = edit::time_travel::checkout_review_return_reporting(
                repository.git_dir(),
                repository.is_bare(),
                &return_to,
                &[],
                false,
            )
            .or_raise(|| message!("cancelled review {commit_id}, but could not restore its saved checkout"))?;
            if let Some(notice) = notice {
                eprintln!("{notice}");
            }
        }
        eprintln!("cancelled review {commit_id}");
    } else {
        super::record_undo(repository, "delete commit", Ok(outcome.ref_changes));
        eprintln!("deleted {commit_id}");
    }
    if let Some(notice) = outcome.notice {
        eprintln!("{notice}");
    }
    Ok(())
}
