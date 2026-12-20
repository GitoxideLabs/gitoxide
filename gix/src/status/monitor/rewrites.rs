use gix_error::{ErrorExt, Result, message};
use gix_status::index_as_worktree_with_renames::{Entry, Sorting, track_rewrites};

use crate::{
    Repository,
    status::{Item, collect::Recorder, index_worktree::Item as WorktreeItem},
};

pub(super) fn apply(
    repo: &Repository,
    index: &gix_index::State,
    items: &[Item],
    rewrites: gix_diff::Rewrites,
    should_interrupt: &dyn Fn() -> bool,
    mut recorder: Recorder<'_>,
) -> Result<Vec<Item>> {
    let worktree = repo
        .workdir()
        .ok_or_else(|| message("worktree rewrite tracking requires a worktree").raise())?;
    let attributes = repo.attributes_only(
        index,
        crate::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )?;
    let mut resources = crate::diff::resource_cache(
        repo,
        gix_diff::blob::pipeline::Mode::ToGit,
        attributes.inner,
        gix_diff::blob::pipeline::WorktreeRoots {
            old_root: None,
            new_root: Some(worktree.to_owned()),
        },
    )?;
    resources.filter.worktree_filter.set_fail_on_clean_filter_error(true);
    let mut entries = Vec::new();
    for item in items {
        super::check_interrupted(should_interrupt)?;
        match item {
            Item::TreeIndex(_) => recorder.items.push(item.clone()),
            Item::IndexWorktree(WorktreeItem::Modification {
                entry,
                entry_index,
                rela_path,
                status,
            }) => entries.push(Entry::Modification {
                entries: index.entries(),
                entry,
                entry_index: *entry_index,
                rela_path: rela_path.as_ref(),
                status: status.clone(),
            }),
            Item::IndexWorktree(WorktreeItem::DirectoryContents {
                entry,
                collapsed_directory_status,
            }) => entries.push(Entry::DirectoryContents {
                entry: entry.clone(),
                collapsed_directory_status: *collapsed_directory_status,
            }),
            Item::IndexWorktree(WorktreeItem::Rewrite { .. }) => {
                return Err(message("cached rewrite candidates must contain underlying status entries").raise());
            }
        }
    }
    track_rewrites(
        index,
        worktree,
        entries,
        &mut recorder,
        &mut resources,
        &repo.objects,
        should_interrupt,
        Some(rewrites),
        Some(Sorting::ByPathCaseSensitive),
    )?;
    Ok(recorder.items)
}
