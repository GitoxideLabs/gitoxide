use std::path::Path;

use gix_dir::{
    entry::{Kind::File, PathspecMatch::Prefix, Status::Untracked},
    walk,
};
use pretty_assertions::assert_eq;

use crate::walk_utils::{collect, entryps, fixture, options, try_collect};

pub mod walk_utils;

#[test]
fn relative_worktrees_support_prefixes_only_in_ordinary_walks() -> gix_testtools::TestResult {
    let root = fixture("only-untracked");
    let _cwd = gix_testtools::set_current_dir(root.join("d"))?;
    let troot = Path::new("..").join("d");
    let ((out, _root), entries) = collect(Path::new(".."), Some(&troot), |keep, ctx| {
        walk(Path::new(".."), ctx, options(), keep)
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert_eq!(
        &entries,
        &[
            entryps("d/a", Untracked, File, Prefix),
            entryps("d/b", Untracked, File, Prefix),
            entryps("d/d/a", Untracked, File, Prefix),
        ]
    );

    let relative = Path::new("..");
    let deletion = walk::Options {
        for_deletion: Some(walk::ForDeletionMode::default()),
        ..options()
    };
    let err = try_collect(&root, None, |keep, mut ctx| {
        // Probing this component before rejecting the worktree would yield NotFound.
        ctx.explicit_traversal_root = Some(Path::new("../missing"));
        walk(relative, ctx, deletion, keep)
    })
    .expect_err("deletion requires an absolute worktree before probing the traversal root");
    let prepare = walk::DeletionRoots::new(relative, &root)
        .map(|_| ())
        .expect_err("preparation must not anchor a relative worktree at the process CWD");
    let git_dir = walk::DeletionRoots::new(&root, relative)
        .map(|_| ())
        .expect_err("the Git directory must be absolute");
    let cwd = try_collect(&root, None, |keep, mut ctx| {
        ctx.current_dir = relative;
        walk(&root, ctx, deletion, keep)
    })
    .expect_err("the captured current directory must be absolute");
    for err in [err, prepare, git_dir, cwd] {
        assert_eq!(
            err.downcast_any_ref::<std::io::Error>().map(std::io::Error::kind),
            Some(std::io::ErrorKind::InvalidInput),
            "relative paths must not be resolved against the process CWD: {err:#}"
        );
        assert_eq!(
            err.metadata().next().and_then(|values| values.get("path")),
            Some(&gix_error::MetadataValue::from(relative)),
            "report the rejected input, not a traversal component"
        );
    }
    let err = try_collect(&root, None, |keep, mut ctx| {
        ctx.explicit_traversal_root = Some(relative);
        walk(&root, ctx, deletion, keep)
    })
    .expect_err("an explicit traversal root must start with the absolute worktree");
    assert!(err.is_validation());
    Ok(())
}
