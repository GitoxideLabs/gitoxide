use gix_error::{ResultExt, bail, message};
use gix_hash::ObjectId;
use gix_hashtable::HashSet;
use gix_object::{FindExt, Kind};
use gix_parallel::ThreadPool;
use gix_protocol::fetch::{RefMap, Tags, negotiate};

use crate::{Repository, Result};

#[allow(clippy::too_many_arguments)]
pub(super) fn check(
    repo: &Repository,
    map: &RefMap,
    tags: Tags,
    shallow: &[ObjectId],
    force_full: bool,
    pool: Option<&ThreadPool>,
    mut progress: impl crate::Progress,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result {
    let _span = gix_trace::coarse!("check_connectivity");
    progress.init(None, gix_utils::progress::count("commits"));
    let mut repo = repo.clone();
    repo.objects.ignore_replacements = true;
    let implicit = negotiate::make_refmapping_ignore_predicate(tags, map);
    let mut tips = HashSet::default();
    let mut trees = Vec::new();
    let mut buf = Vec::new();
    let mut seen = HashSet::default();
    for mapping in &map.mappings {
        if should_interrupt() {
            bail!(message("Connectivity check interrupted").cancelled());
        }
        let Some(id) = mapping.remote.as_id() else { continue };
        if implicit(mapping) && !repo.has_object(id)? {
            continue;
        }
        let mut id = id.to_owned();
        while seen.insert(id) {
            match repo.find_header(id)?.kind() {
                Kind::Tag => id = repo.objects.find_tag(&id, &mut buf)?.target(),
                Kind::Commit => {
                    tips.insert(id);
                    break;
                }
                Kind::Tree => {
                    trees.push((id, None));
                    break;
                }
                Kind::Blob => break,
            }
        }
    }
    let mut hidden = HashSet::default();
    if !tips.is_empty() {
        if !force_full {
            trusted_commits(&repo, &mut hidden)?;
        }
        for path in repo.objects.store_ref().alternate_db_paths()? {
            if path.ends_with("objects")
                && let Some(dir) = path.parent()
                && let Ok(alt) = crate::open_opts(dir, repo.options.clone_without_trust().open_path_as_is(true))
                && !alt.is_shallow()?
            {
                trusted_commits(&alt, &mut hidden)?;
            }
        }
    }
    let has_boundary = !hidden.is_empty();
    tips.retain(|id| !hidden.contains(id));
    let objects = crate::revision::walk::Objects {
        repo: &repo,
        shallow: nonempty::NonEmpty::from_vec(shallow.to_vec()).map(|ids| gix_fs::FileSnapshot::new(ids).into()),
    };
    let mut commits = Vec::new();
    let mut roots = gix_hashtable::HashMap::default();
    let mut walk = gix_traverse::commit::Simple::new(tips, objects).hide(hidden)?;
    while let Some(info) = walk.next() {
        let commit = info?;
        if should_interrupt() {
            bail!(message("Connectivity check interrupted").cancelled());
        }
        progress.inc();
        if has_boundary {
            // Hidden walks can yield cached parent metadata without the commit bytes.
            let tree_id = repo.objects.find_commit_iter(&commit.id, &mut buf)?.tree_id()?;
            roots.insert(commit.id, tree_id);
            commits.push((tree_id, commit.parent_ids));
        } else {
            trees.push((walk.commit_iter().tree_id()?, None));
        }
    }
    drop(walk);
    let incremental = !force_full && has_boundary && super::config::incremental(&repo, commits.len());
    let mut boundary = HashSet::default();
    for (tree_id, parents) in commits {
        // One comparison base suffices even for merges. The walk verifies every parent.
        let base = if incremental {
            parents
                .first()
                .map(|parent| match roots.get(parent) {
                    Some(id) => Ok(*id),
                    None => repo.objects.find_commit_iter(parent, &mut buf)?.tree_id(),
                })
                .transpose()?
        } else {
            for parent in parents {
                if !roots.contains_key(&parent) {
                    boundary.insert(repo.objects.find_commit_iter(&parent, &mut buf)?.tree_id()?);
                }
            }
            None
        };
        trees.push((tree_id, base));
    }
    drop(roots);
    if trees.is_empty() {
        return Ok(());
    }
    progress.set_name("Checking trees and blobs".into());
    let owned;
    let pool = match pool {
        Some(pool) => pool,
        None => {
            owned = ThreadPool::new(0, None).or_raise(|| message("Could not prepare connectivity workers"))?;
            &owned
        }
    };
    gix_fsck::check_trees(
        repo.objects,
        boundary.into_iter().collect(),
        trees,
        pool,
        should_interrupt,
    )
}

fn trusted_commits(repo: &Repository, hidden: &mut HashSet) -> Result {
    for reference in repo.references()?.all()?.peeled()? {
        let reference = match reference {
            Ok(r) => r,
            Err(err) if err.downcast_any_ref::<gix_ref::file::find::NotFound>().is_some() => continue,
            Err(err) => return Err(err),
        };
        let id = reference.id();
        if repo.find_header(id)?.kind() == Kind::Commit {
            hidden.insert(id.into());
        }
    }
    Ok(())
}
