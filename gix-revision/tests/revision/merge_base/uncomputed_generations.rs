use std::{fmt::Write, fs, path::Path};

use gix_error::TestResult;
use gix_revision::{ahead_behind_counts, merge_base};

use super::{baseline, tag_commit_id};
use crate::odb_at;

#[test]
fn revision_walks_across_uncomputed_layers_match_git() -> TestResult {
    for layers in ["101", "110", "011", "000"] {
        let (root, ()) = gix_testtools::scripted_fixture_read_only_with_args_with_post(
            "make_merge_base_uncomputed_generation_repos.sh",
            [layers],
            3,
            |state| {
                if let gix_testtools::FixtureState::Uninitialized(path) = state {
                    install_generations(path)?;
                    gix_testtools::git(path, "-c commitGraph.generationVersion=1 commit-graph verify")?;
                }
                Ok(())
            },
        )?;
        let odb = odb_at(root.join(".git/objects"))?;
        let cache =
            gix_commitgraph::Graph::from_info_dir(&root.join(".git/objects/info"), gix_testtools::object_hash())?;
        assert!(!cache.generation_numbers_available(), "{layers} has a legacy layer");
        let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
        let cases = baseline::parse_expectations(&root.join("pairs.baseline"))?;
        assert!(!cases.is_empty(), "the fixture records Git's answers");
        for case in cases {
            let first = case.first;
            let other = case.others[0];
            let label = (layers, &case.plain_input);
            assert_eq!(
                merge_base(first, &[other], &mut graph)?,
                case.bases,
                "merge bases {label:?}"
            );
            assert_eq!(
                merge_base::octopus(first, &[other], &mut graph)?,
                case.bases.as_ref().map(|bases| bases.head),
                "octopus base {label:?}"
            );
            assert_eq!(
                merge_base::is_ancestor(first, other, &mut graph)?,
                case.bases == Some(nonempty::NonEmpty::new(first)),
                "ancestry {label:?}"
            );
            assert_eq!(
                Some(ahead_behind_counts(first, other, &mut graph)?),
                case.ahead_behind,
                "ahead/behind {label:?}"
            );
        }

        // Zero is still a cached commit, not a missing (infinite) generation.
        let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
        assert!(!merge_base::is_ancestor(
            tag_commit_id(&root, "U")?,
            tag_commit_id(&root, "Z")?,
            &mut graph
        )?);
        assert!(
            !graph.contains(&tag_commit_id(&root, "B")?),
            "the cache is ancestor-closed even with zero generations"
        );
    }
    Ok(())
}

/// Replace the CDAT levels of Git's v1 files, preserving the two timestamp bits in the same word.
/// Each new checksum must also replace the layer's name and its references in subsequent BASE chunks.
fn install_generations(root: &Path) -> gix_testtools::Result {
    let dir = root.join(".git/objects/info/commit-graphs");
    let chain_path = dir.join("commit-graph-chain");
    let hash = gix_testtools::object_hash();
    let hash_len = hash.len_in_bytes();
    let mut base_hashes = Vec::new();
    let mut chain = String::new();
    for old_hash in fs::read_to_string(&chain_path)?.lines() {
        let path = dir.join(format!("graph-{old_hash}.graph"));
        let file = gix_commitgraph::File::at(&path)?;
        let mut data = fs::read(&path)?;
        let chunks = data[8..8 + usize::from(data[6]) * 12].as_chunks::<12>().0.to_vec();
        for chunk in chunks {
            let offset = usize::try_from(u64::from_be_bytes(chunk[4..].try_into()?))?;
            match &chunk[..4] {
                b"CDAT" => {
                    for (pos, commit_id) in file.iter_ids().enumerate() {
                        let generation: u32 = fs::read_to_string(root.join("levels").join(commit_id.to_string()))?
                            .trim()
                            .parse()?;
                        let start = offset + pos * (hash_len + 16) + hash_len + 8;
                        let word = &mut data[start..][..4];
                        let timestamp_bits = u32::from_be_bytes(word[..].try_into()?) & 3;
                        word.copy_from_slice(&(generation << 2 | timestamp_bits).to_be_bytes());
                    }
                }
                b"BASE" => data[offset..][..base_hashes.len()].copy_from_slice(&base_hashes),
                _ => {}
            }
        }
        let trailer_offset = data.len() - hash_len;
        let (contents, trailer) = data.split_at_mut(trailer_offset);
        let mut hasher = gix_hash::hasher(hash);
        hasher.update(contents);
        let checksum = hasher.try_finalize()?;
        trailer.copy_from_slice(checksum.as_slice());
        if checksum != old_hash {
            fs::write(dir.join(format!("graph-{checksum}.graph")), data)?;
        }
        base_hashes.extend_from_slice(checksum.as_slice());
        writeln!(chain, "{checksum}")?;
    }
    let replacement = chain_path.with_extension("new");
    fs::write(&replacement, chain)?;
    gix_testtools::rename(replacement, chain_path)?;
    Ok(())
}
