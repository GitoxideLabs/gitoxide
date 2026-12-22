use std::{fs, path::Path};

use gix_error::{ResultExt, TestResult};
use gix_testtools::{
    Creation, GIT_BASH_VERSION, GIT_VERSION, git, scripted_fixture_writable_with_args, tempfile::TempDir,
};
use gix_worktree::relocate;

fn fixture(layout: &str) -> TestResult<TempDir> {
    // Copying a cached fixture would leave absolute links pointing at the original directory.
    Ok(scripted_fixture_writable_with_args(
        "make_worktree_relocate.sh",
        [layout],
        Creation::Execute,
    )?)
}

#[test]
fn failed_rename_restores_links_and_allows_retry() -> TestResult {
    for (relative, move_linked) in [(false, false), (false, true), (true, false), (true, true)] {
        // Bash creates the worktrees, but assert_usable() invokes Git directly.
        if relative && (*GIT_BASH_VERSION).min(*GIT_VERSION) < (2, 48, 0) {
            continue;
        }
        let fixture = fixture(if relative { "relative" } else { "absolute" })?;
        let root = fixture.path().canonicalize()?;
        let main = root.join("main");
        let common_dir = main.join(".git");
        let linked = root.join("linked");
        let source = if move_linked { &linked } else { &main };
        // Moving one level deeper changes the relative backlink as well as the gitfile.
        let destination = root.join("new/moved");
        let head = fs::read_to_string(root.join("expected-head"))?;
        let gitfile = linked.join(".git");
        let backlink = common_dir.join("worktrees/linked/gitdir");
        let original_gitfile = fs::read(&gitfile)?;
        let original_backlink = fs::read(&backlink)?;

        let mut attempted = false;
        relocate(
            source,
            &destination,
            |from, to| {
                assert_eq!(from.as_os_str(), source.as_os_str());
                assert_eq!(to.as_os_str(), destination.as_os_str());
                if relative || !move_linked {
                    assert_ne!(
                        fs::read(&gitfile).or_error()?,
                        original_gitfile,
                        "gitfile changed before rename"
                    );
                }
                if relative || move_linked {
                    assert_ne!(
                        fs::read(&backlink).or_error()?,
                        original_backlink,
                        "backlink changed before rename"
                    );
                }
                attempted = true;
                Err(std::io::Error::other("simulated rename failure")).or_error()
            },
            &common_dir,
            Default::default(),
        )
        .expect_err("the move callback reported a rename failure");
        assert!(attempted, "link preparation succeeded and the move callback ran");
        assert_eq!(fs::read(&gitfile)?, original_gitfile, "restore the exact gitfile bytes");
        assert_eq!(
            fs::read(&backlink)?,
            original_backlink,
            "restore the exact backlink bytes"
        );
        assert_usable(&main, &linked, &head)?;

        relocate(
            source,
            &destination,
            |from, to| fs::rename(from, to).or_error(),
            &common_dir,
            Default::default(),
        )?;
        assert!(!source.exists(), "the retry moved the selected checkout");
        if move_linked {
            assert_usable(&main, &destination, &head)?;
        } else {
            assert_usable(&destination, &linked, &head)?;
        }
    }
    Ok(())
}

fn assert_usable(main: &Path, linked: &Path, head: &str) -> TestResult {
    assert_eq!(git(main, "rev-parse HEAD")?, head, "Git opens the main checkout");
    assert_eq!(git(linked, "rev-parse HEAD")?, head, "Git opens the linked checkout");
    let list = git(main, "worktree list --porcelain")?;
    assert_eq!(
        list.lines().filter(|line| line.starts_with("worktree ")).count(),
        2,
        "both checkouts remain registered: {list}"
    );
    assert!(
        !list.lines().any(|line| line.starts_with("prunable")),
        "Git can follow the backlink: {list}"
    );
    Ok(())
}

#[test]
fn only_registered_unlocked_linked_checkouts_can_move() -> TestResult {
    let fixture = fixture("locked")?;
    let root = fixture.path().canonicalize()?;
    for name in ["linked", "new"] {
        relocate(
            &root.join(name),
            &root.join("moved"),
            |_, _| panic!("must not attempt a move"),
            &root.join("main/.git"),
            Default::default(),
        )
        .expect_err(name);
    }
    Ok(())
}

#[test]
fn nested_checkout_prevents_a_move() -> TestResult {
    let fixture = fixture("nested")?;
    let root = fixture.path().canonicalize()?;
    let source = root.join("main");
    let err = relocate(
        &source,
        &root.join("moved"),
        |_, _| panic!("must not attempt a move"),
        &source.join(".git"),
        Default::default(),
    )
    .expect_err("moving the main checkout would also move its nested checkout");
    assert!(err.to_string().contains("containing a linked worktree"), "{err}");
    Ok(())
}
