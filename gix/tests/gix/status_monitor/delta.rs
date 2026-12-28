use std::{collections::BTreeMap, path::Path};

use gix::{
    bstr::BStr,
    notify::{Changes, Scope},
    status::{
        Item, WorktreeStatusHandle,
        index_worktree::Item as WorktreeItem,
        monitor::{Change, ItemKey, Refresh, SnapshotId},
    },
};
use gix_error::TestResult;

use super::{cached_items, snapshot_items};

macro_rules! has_change {
    ($update:expr, $pattern:pat $(if $guard:expr)? $(,)?) => {
        ($update)
            .changes()
            .any(|change| matches!(change, $pattern $(if $guard)?))
    };
}

fn fixture_rw() -> TestResult<gix_testtools::tempfile::TempDir> {
    Ok(gix_testtools::scripted_fixture_writable(
        "make_status_monitor_index.sh",
    )?)
}

fn open(root: &Path) -> gix::Result<gix::Repository> {
    gix::open_opts(root, gix::open::Options::isolated())
}

fn refresh(monitor: &mut WorktreeStatusHandle, root: &Path) -> TestResult<Refresh> {
    Ok(monitor.refresh(&open(root)?, || false)?)
}

fn git(root: &Path, args: &[&str]) -> TestResult {
    let output = gix_testtools::git_command(root).args(args).output()?;
    assert!(
        output.status.success(),
        "Git changes the disposable delta fixture with {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn scope(paths: &[&str]) -> Option<Scope> {
    Changes::worktree_paths(paths.iter().copied()).worktree
}

/// Checks that applying [`Refresh::changes()`] from `update` to `previous` reproduces the new
/// [`snapshot`](Refresh::snapshot) exactly, including index metadata. Pass an empty slice for
/// `previous` on the first refresh.
///
/// A path can have multiple status items, so each is identified by its [`ItemKey`].
/// Deletions and replacements must match the old items exactly, and new items must not overwrite
/// any item that remains after those removals.
fn assert_delta_reconstructs(previous: &[Item], update: &Refresh) {
    let mut items: BTreeMap<_, _> = previous
        .iter()
        .map(|item| (ItemKey::from(item), item.clone()))
        .collect();
    assert_eq!(
        items.len(),
        previous.len(),
        "the fixture has one status item per side, path and origin"
    );
    for previous in update.changes().filter_map(Change::previous) {
        let removed = items
            .remove(&ItemKey::from(previous))
            .expect("delta removals identify an existing previous item");
        assert_eq!(
            &removed, previous,
            "delta previous values preserve exact owned item metadata"
        );
    }
    for current in update.changes().filter_map(Change::current) {
        assert!(
            items.insert(ItemKey::from(current), current.clone()).is_none(),
            "delta additions identify vacant side, path and origin keys after all removals"
        );
    }
    let reconstructed: Vec<_> = items.into_values().collect();
    assert_eq!(
        snapshot_items(update.snapshot()),
        reconstructed,
        "applying the delta reconstructs the complete snapshot including index metadata"
    );
}

#[test]
fn initial_snapshot_reports_every_owned_item_as_an_addition() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    std::fs::write(root.join("untracked"), "new\n")?;
    let (_project, mut monitor) = super::monitor(root)?;
    let update = refresh(&mut monitor, root)?;
    assert!(update.changed(), "the first snapshot introduces status items");
    assert_eq!(
        update.changes().count(),
        2,
        "the modified and untracked paths are both introduced"
    );
    assert!(
        update.changes().all(|change| matches!(change, Change::Addition(_))),
        "there are no previous values before the initial snapshot"
    );
    assert_delta_reconstructs(&[], &update);
    Ok(())
}

#[test]
fn one_refresh_reports_additions_deletions_and_modifications() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    std::fs::write(root.join("gone"), "untracked\n")?;
    let (_project, mut monitor) = super::monitor(root)?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);

    std::fs::remove_file(root.join("tracked"))?;
    std::fs::remove_file(root.join("gone"))?;
    std::fs::write(root.join("new"), "untracked\n")?;
    monitor.invalidate_changes(&Changes {
        worktree: scope(&["gone", "new", "tracked"]),
        ..Default::default()
    });
    let update = refresh(&mut monitor, root)?;
    assert_eq!(
        update.changes().count(),
        3,
        "all three observed status transitions appear in this round"
    );
    assert!(
        has_change!(update, Change::Addition(item) if item.location() == "new"),
        "the newly untracked file adds a status item"
    );
    assert!(
        has_change!(update, Change::Deletion(item) if item.location() == "gone"),
        "removing an untracked file deletes its previous status item"
    );
    assert!(
        has_change!(
            update,
            Change::Modification { previous, current }
                if previous.location() == "tracked" && current.location() == "tracked"
        ),
        "the tracked path changes from modified to removed within the same status side"
    );
    assert_eq!(
        update.changes().flat_map(Change::locations).collect::<Vec<_>>(),
        ["gone", "new", "tracked"],
        "each ordinary change contributes one path, even a deletion or modification"
    );
    assert_delta_reconstructs(&previous, &update);
    Ok(())
}

#[test]
fn staging_a_path_deletes_the_worktree_item_and_adds_the_staged_item() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    let (_project, mut monitor) = super::monitor(root)?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);

    git(root, &["add", "tracked"])?;
    monitor.invalidate_changes(&Changes {
        index: true,
        ..Default::default()
    });
    let update = refresh(&mut monitor, root)?;
    assert_eq!(
        update.changes().count(),
        2,
        "staged and worktree entries have independent keys"
    );
    assert!(
        has_change!(update, Change::Deletion(Item::IndexWorktree(_))),
        "staging deletes the previous worktree status item"
    );
    assert!(
        has_change!(update, Change::Addition(Item::TreeIndex(_))),
        "staging adds a separate HEAD-to-index status item"
    );
    assert_delta_reconstructs(&previous, &update);
    Ok(())
}

#[test]
fn locations_follow_a_changed_rename_source_and_staging() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::rename(root.join("a"), root.join("moved"))?;
    let last = std::fs::read(root.join("z"))?;
    std::fs::remove_file(root.join("z"))?;
    let (_project, mut monitor) = super::rewrite_monitor(root, Default::default())?;
    let initial = refresh(&mut monitor, root)?;
    let added = initial
        .changes()
        .find(|change| change.current().is_some_and(|item| item.location() == "moved"))
        .expect("the initial rename is an addition");
    assert_eq!(added.previous(), None);
    assert_eq!(added.locations().collect::<Vec<_>>(), ["moved", "a"]);

    std::fs::write(root.join("moved"), last)?;
    let update = super::refresh_rewrite_path(&mut monitor, root, "moved")?;
    let changed = update
        .changes()
        .find(|change| change.current().is_some_and(|item| item.location() == "moved"))
        .expect("the destination keeps its key but changes source");
    assert_eq!(changed.previous().and_then(Item::source_location), Some(BStr::new("a")));
    assert_eq!(changed.current().and_then(Item::source_location), Some(BStr::new("z")));
    assert_eq!(
        changed.locations().collect::<Vec<_>>(),
        ["moved", "a", "z"],
        "both the former and the new source can have stale cached data"
    );

    git(root, &["add", "--all"])?;
    let staged = super::refresh_rewrite_index(&mut monitor, root)?;
    let removed = staged
        .changes()
        .find(|change| change.previous().is_some_and(|item| item.location() == "moved"))
        .expect("staging removes the worktree rename");
    assert_eq!(removed.current(), None);
    assert_eq!(removed.locations().collect::<Vec<_>>(), ["moved", "z"]);
    let added = staged
        .changes()
        .find(|change| change.current().is_some_and(|item| item.location() == "moved"))
        .expect("staging adds the HEAD-to-index rename");
    assert_eq!(added.current().and_then(Item::source_location), Some(BStr::new("z")));
    assert_eq!(added.locations().collect::<Vec<_>>(), ["moved", "z"]);
    Ok(())
}

#[test]
fn file_directory_transitions_preserve_both_worktree_items_at_the_same_path() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    let (_project, mut monitor) = super::monitor(root)?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);

    std::fs::remove_file(root.join("tracked"))?;
    std::fs::create_dir(root.join("tracked"))?;
    std::fs::write(root.join("tracked/child"), "untracked\n")?;
    monitor.invalidate_changes(&Changes {
        worktree: scope(&["tracked"]),
        ..Default::default()
    });
    let update = refresh(&mut monitor, root)?;
    let snapshot = cached_items(&monitor);
    assert_eq!(
        snapshot.len(),
        2,
        "the removed tracked file and collapsed untracked directory occupy the same path"
    );
    assert!(
        snapshot.iter().all(|item| item.location() == "tracked"),
        "the two distinct worktree origins share their complete path"
    );
    assert!(
        matches!(
            update.changes().collect::<Vec<_>>().as_slice(),
            [
                Change::Modification {
                    previous: Item::IndexWorktree(WorktreeItem::Modification { .. }),
                    current: Item::IndexWorktree(WorktreeItem::Modification { .. }),
                },
                Change::Addition(Item::IndexWorktree(WorktreeItem::DirectoryContents { .. })),
            ]
        ),
        "the tracked origin changes classification while the directory origin is introduced"
    );
    assert_delta_reconstructs(&previous, &update);
    let previous = snapshot;

    std::fs::remove_dir_all(root.join("tracked"))?;
    std::fs::write(root.join("tracked"), "changed again\n")?;
    monitor.invalidate_changes(&Changes {
        worktree: scope(&["tracked"]),
        ..Default::default()
    });
    let update = refresh(&mut monitor, root)?;
    assert!(
        matches!(
            update.changes().collect::<Vec<_>>().as_slice(),
            [
                Change::Modification {
                    previous: Item::IndexWorktree(WorktreeItem::Modification { .. }),
                    current: Item::IndexWorktree(WorktreeItem::Modification { .. }),
                },
                Change::Deletion(Item::IndexWorktree(WorktreeItem::DirectoryContents { .. })),
            ]
        ),
        "restoring a file deletes only the directory origin and updates the tracked origin"
    );
    assert_eq!(
        monitor.snapshot().expect("the restored file snapshot exists").len(),
        1,
        "only the modified tracked file remains after restoring the file"
    );
    assert_delta_reconstructs(&previous, &update);
    Ok(())
}

#[test]
fn stat_metadata_changes_report_exact_previous_and_current_items() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    let (_project, mut monitor) = super::monitor(root)?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);

    let repo = open(root)?;
    let mut index = repo.open_index()?;
    index
        .entry_mut_by_path_and_stage("tracked".into(), gix::index::entry::Stage::Unconflicted)
        .expect("the fixture tracks this path")
        .stat
        .ctime
        .secs ^= 1;
    index.write(Default::default(), repo.refs.shared_repository_permissions, None)?;
    monitor.invalidate_changes(&Changes {
        index: true,
        ..Default::default()
    });
    let update = refresh(&mut monitor, root)?;
    assert!(
        !update.coverage().staged(),
        "stat-only changes do not refresh staged contents"
    );
    assert!(update.changed(), "owned entry metadata is part of the exact snapshot");
    assert!(
        matches!(
            update.changes().collect::<Vec<_>>().as_slice(),
            [Change::Modification {
                previous: Item::IndexWorktree(WorktreeItem::Modification { entry: before, .. }),
                current: Item::IndexWorktree(WorktreeItem::Modification { entry: after, .. }),
            }] if before.stat != after.stat
        ),
        "the modification retains both distinct entry-stat values"
    );
    assert_delta_reconstructs(&previous, &update);
    Ok(())
}

#[test]
fn clean_idle_refresh_has_no_delta() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    let root = fixture.as_path();
    let (project, mut monitor) = super::monitor(root)?;
    let initial = refresh(&mut monitor, root)?;
    let id: SnapshotId = initial.snapshot().id();
    assert_eq!(initial.previous_id(), None, "the first snapshot has no predecessor");
    assert_eq!(initial.snapshot().clone().id(), id, "clones share one publication");
    let mut other = project.worktree_status(&open(root)?, Default::default())?;
    let other = refresh(&mut other, root)?;
    assert_ne!(other.snapshot().id(), id, "handles have independent identities");
    let previous = cached_items(&monitor);

    let update = refresh(&mut monitor, root)?;
    assert_eq!(update.previous_id(), Some(id));
    assert_eq!(update.snapshot().id(), id, "a cache hit reuses the snapshot");
    assert!(
        !update.changed() && !update.coverage().staged() && update.coverage().unstaged().is_none(),
        "an idle refresh has no coverage, changed flag, or delta"
    );
    monitor.invalidate_changes(&Changes::index());
    let verified = refresh(&mut monitor, root)?;
    assert_eq!(verified.previous_id(), Some(id));
    assert_eq!(verified.snapshot().id(), id, "verifying an unchanged index is a no-op");
    assert_delta_reconstructs(&previous, &update);
    Ok(())
}

#[test]
fn repeated_modified_classifications_keep_coverage_without_an_item_delta() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "change one\n")?;
    let (_project, mut monitor) = super::monitor(root)?;
    let id = refresh(&mut monitor, root)?.snapshot().id();
    let previous = cached_items(&monitor);

    std::fs::write(root.join("tracked"), "change two\n")?;
    monitor.invalidate_changes(&Changes {
        worktree: scope(&["tracked"]),
        ..Default::default()
    });
    assert!(monitor.refresh(&open(root)?, || true).is_err());
    assert_eq!(
        monitor.snapshot().map(super::Snapshot::id),
        Some(id),
        "cancellation preserves the baseline"
    );
    let index_path = open(root)?.index_path().to_owned();
    let index = std::fs::read(&index_path)?;
    std::fs::write(&index_path, "broken index")?;
    assert!(monitor.refresh(&open(root)?, || false).is_err());
    assert_eq!(
        monitor.snapshot().map(super::Snapshot::id),
        Some(id),
        "a failed refresh publishes nothing"
    );
    std::fs::write(&index_path, index)?;

    let update = refresh(&mut monitor, root)?;
    assert_eq!(update.previous_id(), Some(id), "a retry follows the last success");
    assert_ne!(
        update.snapshot().id(),
        id,
        "rechecking modified contents advances identity"
    );
    assert!(
        !update.changed(),
        "same-sized content edits can leave owned status items equal"
    );
    assert!(
        update.changes().next().is_none(),
        "equal status items do not produce an exact item delta"
    );
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope(&["tracked"]),
        "content-derived caches still receive refresh coverage"
    );
    assert_delta_reconstructs(&previous, &update);
    Ok(())
}

#[test]
fn rename_coverage_ignores_unrelated_tracked_modifications() -> TestResult {
    let fixture = fixture_rw()?;
    let root = fixture.path();
    let files: Vec<_> = (0..128).map(|i| root.join(format!("file-{i}"))).collect();
    for file in &files {
        std::fs::write(file, "original\n")?;
    }
    git(root, &["add", "."])?;
    git(root, &["commit", "-qm", "track unrelated files"])?;
    for file in &files {
        std::fs::write(file, "modified contents\n")?;
    }
    let contents = std::fs::read(root.join("a"))?;
    std::fs::remove_file(root.join("a"))?;
    let (_project, mut monitor) = super::rewrite_monitor(root, Default::default())?;
    let initial = refresh(&mut monitor, root)?;
    assert_eq!(initial.snapshot().len(), 129, "128 modifications and a deletion");

    std::fs::write(root.join("tracked"), "edited\n")?;
    let edit = super::refresh_rewrite_path(&mut monitor, root, "tracked")?;
    assert_eq!(
        edit.coverage().unstaged().cloned(),
        scope(&["tracked"]),
        "without destinations only the edited path needs rechecking"
    );

    std::fs::write(root.join("destination"), contents)?;
    let paired = super::refresh_rewrite_path(&mut monitor, root, "destination")?;
    assert!(
        super::has_worktree_rewrite(&monitor, "a", "destination", false),
        "the retained deletion pairs with a late destination"
    );
    assert!(
        matches!(paired.coverage().unstaged(), Some(Scope::Paths(paths)) if paths.len() == 2)
            && paired.coverage().covers_worktree_path("a".into()),
        "only the destination and its retained source participate"
    );

    std::fs::write(root.join("destination"), "different\n")?;
    let late = super::refresh_rewrite_path(&mut monitor, root, "tracked")?;
    assert!(
        matches!(late.coverage().unstaged(), Some(Scope::Paths(paths)) if paths.len() == 3)
            && late.coverage().covers_worktree_path("a".into())
            && late.coverage().covers_worktree_path("destination".into()),
        "both candidates are reconsidered even before the destination event arrives"
    );
    Ok(())
}
