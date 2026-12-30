use gix_testtools::{Result, TestResult};
use serial_test::parallel;

use crate::util::{hex_to_id, named_subrepo_opts};

fn shallow_ids(repo: &gix::Repository) -> Result<Vec<gix::ObjectId>> {
    let commits = repo.shallow_commits()?.expect("present");
    Ok(std::iter::once(commits.head)
        .chain(commits.tail.iter().copied())
        .collect())
}

#[test]
#[parallel]
fn no() -> TestResult {
    for name in ["base", "empty"] {
        let repo = named_subrepo_opts("make_shallow_repo.sh", name, crate::restricted())?;
        assert!(!repo.is_shallow()?);
        assert!(repo.shallow_commits()?.is_none());
        let commits: Vec<_> = repo
            .head_id()?
            .ancestors()
            .all()?
            .map(|c| c.map(|c| c.id))
            .collect::<std::result::Result<_, _>>()?;
        let expected = if name == "base" {
            vec![
                hex_to_id("30887839de28edf7ab66c860e5c58b4d445f6b12"),
                hex_to_id("d8523dfd5a7aa16562fa1c3e1d3b4a4494f97876"),
                hex_to_id("05dc291f5376cde200316cb0b74b00cfebc79ea4"),
            ]
        } else {
            vec![hex_to_id("05dc291f5376cde200316cb0b74b00cfebc79ea4")]
        };
        assert_eq!(commits, expected);
    }
    Ok(())
}

#[test]
#[parallel]
fn yes() -> TestResult {
    for name in ["shallow.git", "shallow"] {
        let repo = named_subrepo_opts("make_shallow_repo.sh", name, crate::restricted())?;
        assert!(repo.is_shallow()?);
        assert_eq!(
            shallow_ids(&repo)?,
            [hex_to_id("30887839de28edf7ab66c860e5c58b4d445f6b12")]
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
#[parallel]
fn dev_null_overrides_a_shallow_boundary() -> TestResult {
    let mut repo = named_subrepo_opts("make_shallow_repo.sh", "trailing-space", crate::restricted())?;
    assert!(
        repo.shallow_commits()?.is_some(),
        "the fixture starts with a shallow boundary"
    );
    repo.config_snapshot_mut()
        .set_value(&gix::config::tree::gitoxide::Core::SHALLOW_FILE, "/dev/null")?;

    let expected = gix_testtools::git(repo.git_dir(), "--shallow-file /dev/null rev-list HEAD")?;
    let expected = expected
        .lines()
        .map(str::parse::<gix::ObjectId>)
        .collect::<gix::Result<Vec<_>>>()?;
    assert!(
        repo.shallow_commits()?.is_none(),
        "the override supplies no shallow boundary"
    );
    let actual = repo
        .rev_walk([repo.head_id()?])
        .all()?
        .map(|info| info.map(|info| info.id))
        .collect::<gix::Result<Vec<_>>>()?;
    assert_eq!(
        actual, expected,
        "the override lets the walk reach the same commits as Git"
    );
    Ok(())
}

#[test]
#[parallel]
fn shallow_records_match_git() -> TestResult {
    for name in ["trailing-space", "trailing-hex", "trailing-data"] {
        let repo = named_subrepo_opts("make_shallow_repo.sh", name, crate::restricted())?;
        let expected = std::fs::read_to_string(repo.git_dir().join("rev-list.baseline"))?
            .lines()
            .map(str::parse::<gix::ObjectId>)
            .collect::<gix::Result<Vec<_>>>()?;
        assert_eq!(expected.len(), 2, "{name}: Git stops at the shallow parent");
        let actual = repo
            .rev_walk([repo.head_id()?])
            .all()?
            .map(|info| info.map(|info| info.id))
            .collect::<gix::Result<Vec<_>>>()?;
        assert_eq!(
            actual, expected,
            "{name}: the revision walk stops at the same boundary as Git"
        );
    }

    for name in ["short-id", "leading-space", "oversized-record"] {
        let repo = named_subrepo_opts("make_shallow_repo.sh", name, crate::restricted())?;
        assert!(
            repo.shallow_commits().is_err(),
            "{name}: Git also rejects the shallow record"
        );
    }
    Ok(())
}

mod traverse {
    use gix_testtools::TestResult;
    use gix_traverse::commit::simple::CommitTimeOrder;
    use serial_test::parallel;

    use crate::util::{hex_to_id, named_subrepo_opts};

    #[test]
    #[parallel]
    fn boundary_is_detected_triggering_no_error() -> TestResult {
        for sorting in [
            gix::revision::walk::Sorting::BreadthFirst,
            gix::revision::walk::Sorting::ByCommitTime(CommitTimeOrder::NewestFirst),
            gix::revision::walk::Sorting::ByCommitTimeCutoff {
                order: CommitTimeOrder::NewestFirst,
                seconds: 0,
            },
        ] {
            for toggle in [false, true] {
                for name in ["shallow.git", "shallow"] {
                    let repo = named_subrepo_opts("make_shallow_repo.sh", name, crate::restricted())?;
                    let commits: Vec<_> = repo
                        .head_id()?
                        .ancestors()
                        .use_commit_graph(toggle)
                        .sorting(sorting)
                        .all()?
                        .map(|c| c.map(|c| c.id))
                        .collect::<std::result::Result<_, _>>()?;
                    assert_eq!(commits, [hex_to_id("30887839de28edf7ab66c860e5c58b4d445f6b12")]);
                }
            }
        }
        Ok(())
    }

    #[test]
    #[parallel]
    fn complex_graphs_can_be_iterated_despite_multiple_shallow_boundaries() -> TestResult {
        let base = gix_path::realpath(
            gix_testtools::scripted_fixture_read_only("make_remote_repos.sh")?.join("base"),
            None,
        )?;
        let shallow_base = gix_testtools::scripted_fixture_read_only_with_args_single_archive(
            "make_complex_shallow_repo.sh",
            Some(base.to_string_lossy()),
        )?;
        for toggle in [false, true] {
            for name in ["shallow.git", "shallow"] {
                let repo = gix::open_opts(shallow_base.join(name), crate::restricted())?;
                // Shallow commits are sorted which is why there's different expectations depending
                // on the hash the test is run with.
                let expected_shallow_ids = match gix_testtools::object_hash() {
                    gix_hash::Kind::Sha1 => [
                        hex_to_id("27e71576a6335294aa6073ab767f8b36bdba81d0"),
                        hex_to_id("82024b2ef7858273337471cbd1ca1cedbdfd5616"),
                        hex_to_id("b5152869aedeb21e55696bb81de71ea1bb880c85"),
                    ],
                    gix_hash::Kind::Sha256 => [
                        hex_to_id("82024b2ef7858273337471cbd1ca1cedbdfd5616"),
                        hex_to_id("b5152869aedeb21e55696bb81de71ea1bb880c85"),
                        hex_to_id("27e71576a6335294aa6073ab767f8b36bdba81d0"),
                    ],

                    _ => unimplemented!(),
                };
                assert_eq!(super::shallow_ids(&repo)?, expected_shallow_ids);
                let commits: Vec<_> = repo
                    .head_id()?
                    .ancestors()
                    .use_commit_graph(toggle)
                    .sorting(gix::revision::walk::Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
                    .all()?
                    .map(|c| c.map(|c| c.id))
                    .collect::<std::result::Result<_, _>>()?;
                assert_eq!(
                    commits,
                    [
                        "f99771fe6a1b535783af3163eba95a927aae21d5",
                        "2d9d136fb0765f2e24c44a0f91984318d580d03b",
                        "dfd0954dabef3b64f458321ef15571cc1a46d552",
                        "b5152869aedeb21e55696bb81de71ea1bb880c85",
                        "27e71576a6335294aa6073ab767f8b36bdba81d0",
                        "82024b2ef7858273337471cbd1ca1cedbdfd5616",
                    ]
                    .into_iter()
                    .map(hex_to_id)
                    .collect::<Vec<_>>()
                );

                if !toggle && name == "shallow" {
                    let graph = gix_testtools::git(repo.git_dir(), "log --graph --oneline")?;
                    match gix_testtools::object_hash() {
                        gix_hash::Kind::Sha1 => insta::assert_snapshot!(graph, @r"
*   f99771f A
|\  
| * 2d9d136 C
| |   
|  \  
*-. | dfd0954 B
|\ \| 
| | * 27e7157 F
| * b515286 E
* 82024b2 D
"),
                        gix_hash::Kind::Sha256 => insta::assert_snapshot!(graph, @r"
*   e36613f A
|\  
| * 1e485b4 C
| |   
|  \  
*-. | 94c0c58 B
|\ \| 
| | * c2eec0d F
| * a5d87b4 E
* 125ce6c D
"),
                        _ => unimplemented!(),
                    }
                }
            }
        }
        Ok(())
    }
}
