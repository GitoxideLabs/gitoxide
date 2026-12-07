use std::cmp::Ordering;

use gix_commitgraph::{AncestryGeneration, CorrectedCommitDate, File, Generation, Graph, Position, file};

use crate::{
    check_common, fixture_with_corrected_dates, graph_and_expected, graph_and_expected_at, graph_and_expected_named,
};

#[test]
fn legacy_and_capped_topological_levels_are_not_usable() -> gix_testtools::TestResult {
    let repo_dir = gix_testtools::scripted_fixture_read_only("single_commit_huge_dates.sh")?;
    let mut data = std::fs::read(repo_dir.join("v1/.git/objects/info/commit-graph"))?;
    let hash_len = gix_testtools::object_hash().len_in_bytes();
    let generation_offset = crate::chunk_range(&data, *b"CDAT")?.start + hash_len + 8;
    let timestamp_bits = u32::from_be_bytes(data[generation_offset..][..4].try_into()?) & 3;
    for stored in [Generation::UNCOMPUTED, Generation::MAX] {
        data[generation_offset..][..4].copy_from_slice(&((stored.get() << 2) | timestamp_bits).to_be_bytes());
        crate::update_checksum(&mut data)?;
        let graph = Graph::new(vec![crate::mapped_file(&data, "commit-graph")?])?;
        let commit = graph.commit_at(Position(0));
        assert_eq!(commit.generation(), stored, "raw v1 sentinel values are retained");
        assert_eq!(
            graph.generation_order().topological().allows_cutoffs(),
            stored != Generation::UNCOMPUTED,
            "a capped level is computed even though it cannot be used for cutoffs"
        );
        assert!(
            commit.ancestry_generation()?.is_none(),
            "{stored} is not a usable ancestry generation"
        );
        if stored == Generation::UNCOMPUTED {
            assert!(
                !graph.generation_order().allows_cutoffs(),
                "a legacy graph without computed v1 or v2 does not support cutoffs"
            );
        }
    }
    Ok(())
}

#[test]
fn single_parent() {
    let (cg, refs) = graph_and_expected("single_parent.sh", &["parent", "child"]);
    check_common(&cg, &refs);

    assert_eq!(cg.commit_at(refs["parent"].pos()).generation().get(), 1);
    assert_eq!(cg.commit_at(refs["child"].pos()).generation().get(), 2);
}

#[test]
fn single_commit_huge_dates_v2_verify_with_a_truncated_timestamp() -> gix_testtools::TestResult {
    let Some(repo) = fixture_with_corrected_dates("single_commit_huge_dates.sh")? else {
        return Ok(());
    };
    let (cg, refs) = graph_and_expected_at(&repo.join("v2"), &["HEAD"]);
    let info = &refs["HEAD"];
    let actual = cg.commit_by_id(info.id).expect("present");
    assert_eq!(
        actual.committer_timestamp(),
        1,
        "CDAT stores only the low 34 bits of the timestamp"
    );
    assert_eq!(
        info.time.seconds, 68719476737,
        "the commit object retains the full timestamp"
    );
    assert_eq!(actual.generation().get(), 1, "generations are fine though");
    cg.verify_integrity(|_| Ok::<_, gix_error::Message>(()))?;
    Ok(())
}

#[test]
fn single_commit_huge_dates_overflow_v1() {
    let (cg, refs) = graph_and_expected_named("single_commit_huge_dates.sh", "v1", &["HEAD"]);
    let info = &refs["HEAD"];
    let actual = cg.commit_by_id(info.id).expect("present");
    assert_eq!(actual.committer_timestamp(), 1, "overflow happened");
    assert_eq!(
        info.time.seconds, 68719476737,
        "this is the value we would want to see, but it's not possible in V1"
    );
    assert_eq!(actual.generation().get(), 1, "generations are fine though");
}

#[test]
fn single_commit_future_64bit_dates_work() {
    let (cg, refs) = graph_and_expected_named("single_commit_huge_dates.sh", "max-date", &["HEAD"]);
    let info = &refs["HEAD"];
    let actual = cg.commit_by_id(info.id).expect("present");
    assert_eq!(
        actual.committer_timestamp(),
        info.time.seconds.try_into().expect("timestamps in bound"),
        "this is close the highest representable value in the graph, like year 2500, so we are good for longer than I should care about"
    );
    assert_eq!(actual.generation().get(), 1);
}

#[test]
fn generation_numbers_overflow_is_handled_in_chained_graph() {
    let names = ["extra", "old-2", "future-2", "old-1", "future-1"];
    let (cg, mut refs) = graph_and_expected("generation_number_overflow.sh", &names);
    for (r, expected) in names
        .iter()
        .map(|n| refs.remove(n.to_owned()).expect("present"))
        .zip((1..=5).rev())
    {
        assert_eq!(
            cg.commit_by_id(r.id).expect("present").generation().get(),
            expected,
            "actually, this test seems to have valid generation numbers from the get-go. How to repro the actual issue?"
        );
    }
}

#[test]
fn corrected_commit_dates_include_overflow_offsets_in_every_layer() -> gix_testtools::TestResult {
    let names = ["future-1", "old-1", "future-2", "old-2", "extra"];
    let Some(repo) = fixture_with_corrected_dates("generation_number_overflow.sh")? else {
        return Ok(());
    };
    let (graph, refs) = graph_and_expected_at(&repo, &names);
    graph.verify_integrity(|_| Ok::<_, gix_error::Message>(()))?;
    let order = graph.generation_order();
    assert!(
        order.uses_corrected_commit_dates() && order.allows_cutoffs(),
        "an all-v2 split graph supports cutoffs using corrected dates"
    );
    let mut previous = None;
    for (name, expected) in names.into_iter().zip(4_147_483_646..=4_147_483_650) {
        let commit = graph.commit_by_id(refs[name].id()).expect("fixture ref is in graph");
        assert_eq!(
            commit.corrected_commit_date()?.map(CorrectedCommitDate::get),
            Some(expected),
            "{name}: corrected dates increase even when raw timestamps go backwards"
        );
        let generation = commit.ancestry_generation()?.expect("every layer has v2");
        assert_eq!(
            generation.corrected_commit_date().map(CorrectedCommitDate::get),
            Some(expected),
            "{name}: ancestry uses the corrected date"
        );
        assert!(
            generation.topological_level().is_none(),
            "a v2 generation is not a v1 level"
        );
        if let Some(parent) = previous {
            assert_eq!(
                generation.compare(parent),
                Some(Ordering::Greater),
                "{name}: v2 compares a child after its parent even across layers"
            );
        }
        previous = Some(generation);
    }

    let (v1, refs) = graph_and_expected_named("single_commit_huge_dates.sh", "v1", &["HEAD"]);
    assert!(
        !v1.generation_order().uses_corrected_commit_dates(),
        "version 1 contains only topological generations"
    );
    let root = v1.commit_by_id(refs["HEAD"].id()).expect("HEAD is in graph");
    assert!(root.corrected_commit_date()?.is_none(), "v1 has no raw corrected date");
    let level = root.ancestry_generation()?.expect("the root has a reliable v1 level");
    assert_eq!(
        level.topological_level(),
        Some(root.generation()),
        "ancestry uses the v1 level"
    );
    assert!(
        level.corrected_commit_date().is_none(),
        "a v1 level is not a corrected date"
    );

    let date = previous.expect("the split graph has a tip");
    assert_eq!(level.compare(date), None, "v1 and v2 generations are incomparable");
    let projected_level = order
        .topological()
        .ancestry_generation(Some(root.generation()), date.corrected_commit_date())
        .expect("topological order uses the supplied v1 level");
    assert_eq!(
        projected_level.compare(level),
        Some(Ordering::Equal),
        "topological order selects v1 even when supplied a v2 date"
    );
    Ok(())
}

#[test]
fn mixed_split_graph_uses_topological_levels_in_every_layer() -> gix_testtools::TestResult {
    let Some(repo_dir) = fixture_with_corrected_dates("split_chain.sh")? else {
        return Ok(());
    };
    let graph_dir = repo_dir.join(".git/objects/info/commit-graphs");
    let chain = std::fs::read_to_string(graph_dir.join("commit-graph-chain"))?;
    let base = chain.lines().next().expect("the fixture has a base layer");
    let file = File::at(graph_dir.join(format!("graph-{base}.graph")))?;
    let root = file.commit_at(file::Position(0));
    assert_eq!(
        root.corrected_commit_date()?.map(CorrectedCommitDate::get),
        Some(root.committer_timestamp().max(1)),
        "a standalone v2 layer exposes its raw corrected date"
    );
    assert!(
        root.ancestry_generation()?.is_none(),
        "a standalone file does not choose a graph-wide ancestry order"
    );

    let graph = Graph::from_commit_graphs_dir(&graph_dir, gix_testtools::object_hash())?;
    graph.verify_integrity(|_| Ok::<_, gix_error::Message>(()))?;
    let order = graph.generation_order();
    assert!(
        !order.uses_corrected_commit_dates() && order.allows_cutoffs(),
        "the mixed graph supports cutoffs only using topological levels"
    );
    for commit in graph.iter_commits() {
        assert!(
            commit.corrected_commit_date()?.is_none(),
            "{}: mixed graphs hide corrected dates even in v2 layers",
            commit.id()
        );
        assert_eq!(
            commit
                .ancestry_generation()?
                .and_then(AncestryGeneration::topological_level),
            Some(commit.generation()),
            "{}: every layer uses the same v1 ordering",
            commit.id()
        );
    }
    Ok(())
}

#[test]
fn malformed_corrected_date_chunks_and_offsets_are_corruption() -> gix_testtools::TestResult {
    let Some(root) = fixture_with_corrected_dates("generation_number_overflow.sh")? else {
        return Ok(());
    };
    let data = std::fs::read_dir(root.join(".git/objects/info/commit-graphs"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "graph"))
        .map(std::fs::read)
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .find(|data| crate::chunk_range(data, *b"GDO2").is_ok())
        .expect("the fixture contains overflowing offsets");
    let table_end = 8 + usize::from(data[6]) * gix_chunk::file::Index::ENTRY_SIZE;
    for kind in [*b"GDA2", *b"GDO2"] {
        let mut truncated = data.clone();
        let range = crate::chunk_range(&data, kind)?;
        truncated.remove(range.end - 1);
        for entry in truncated[8..table_end + gix_chunk::file::Index::ENTRY_SIZE]
            .as_chunks_mut::<{ gix_chunk::file::Index::ENTRY_SIZE }>()
            .0
            .iter_mut()
        {
            let offset = u64::from_be_bytes(entry[4..].try_into()?);
            if offset >= range.end as u64 {
                entry[4..].copy_from_slice(&(offset - 1).to_be_bytes());
            }
        }
        let err =
            crate::mapped_file(&truncated, "commit-graph").expect_err("generation chunks have fixed-width records");
        assert!(err.is_corrupted(), "partial generation records are corruption: {err}");
        assert!(
            err.to_string().contains("generation"),
            "the malformed generation chunk was rejected: {err}"
        );
    }

    let generation_data = crate::chunk_range(&data, *b"GDA2")?;
    let overflow = crate::chunk_range(&data, *b"GDO2")?;
    let file = crate::mapped_file(&data, "commit-graph")?;
    let commit = file
        .iter_commits()
        .find(|commit| commit.committer_timestamp() > 0)
        .expect("a positive date distinguishes arithmetic overflow from the reserved value");
    let position = commit.position().0 as usize;
    let offset = generation_data.start + position * 4;
    for case in ["missing", "out-of-bounds", "overflow", "reserved", "zero"] {
        let mut malformed = data.clone();
        malformed[offset..offset + 4].copy_from_slice(&0x8000_0000u32.to_be_bytes());
        match case {
            "missing" => {
                let entry = malformed[8..table_end]
                    .as_chunks_mut::<{ gix_chunk::file::Index::ENTRY_SIZE }>()
                    .0
                    .iter_mut()
                    .find(|entry| &entry[..4] == b"GDO2")
                    .expect("overflow chunk exists");
                entry[..4].copy_from_slice(b"MISS");
            }
            "out-of-bounds" => malformed[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes()),
            "overflow" => malformed[overflow.start..overflow.start + 8].copy_from_slice(&u64::MAX.to_be_bytes()),
            "reserved" => malformed[overflow.start..overflow.start + 8]
                .copy_from_slice(&(u64::MAX - commit.committer_timestamp()).to_be_bytes()),
            "zero" => {
                malformed[offset..offset + 4].fill(0);
                let hash_len = file.object_hash().len_in_bytes();
                let timestamp = crate::chunk_range(&data, *b"CDAT")?.start + position * (hash_len + 16) + hash_len + 8;
                let generation = u32::from_be_bytes(malformed[timestamp..timestamp + 4].try_into()?) & !3;
                malformed[timestamp..timestamp + 4].copy_from_slice(&generation.to_be_bytes());
                malformed[timestamp + 4..timestamp + 8].fill(0);
            }
            _ => unreachable!(),
        }
        let file = crate::mapped_file(&malformed, "commit-graph")?;
        let err = file
            .commit_at(commit.position())
            .corrected_commit_date()
            .expect_err("malformed corrected dates are rejected on access");
        assert!(
            err.is_corrupted(),
            "{case}: malformed generation offsets are corruption: {err}"
        );
    }
    Ok(())
}

#[test]
fn octopus_merges() {
    let (cg, refs) = graph_and_expected(
        "octopus_merges.sh",
        &[
            "root",
            "parent1",
            "parent2",
            "parent3",
            "parent4",
            "three_parents",
            "four_parents",
        ],
    );
    check_common(&cg, &refs);

    for (name, expected) in [
        ("root", 1),
        ("parent1", 2),
        ("parent2", 2),
        ("parent3", 2),
        ("parent4", 2),
        ("three_parents", 3),
        ("four_parents", 3),
    ] {
        assert_eq!(cg.commit_at(refs[name].pos()).generation().get(), expected, "{name}");
    }
}

#[test]
fn single_commit() {
    let (cg, refs) = graph_and_expected("single_commit.sh", &["commit"]);
    check_common(&cg, &refs);

    assert_eq!(cg.commit_at(refs["commit"].pos()).generation().get(), 1);
}

#[test]
fn two_parents() {
    let (cg, refs) = graph_and_expected("two_parents.sh", &["parent1", "parent2", "child"]);
    check_common(&cg, &refs);

    assert_eq!(cg.commit_at(refs["parent1"].pos()).generation().get(), 1);
    assert_eq!(cg.commit_at(refs["parent2"].pos()).generation().get(), 1);
    assert_eq!(cg.commit_at(refs["child"].pos()).generation().get(), 2);
}

/// Fixture graphs have only a few commits per fan-out bucket, so these graph files are created in memory
/// to have lookups predict the position of commits in large buckets.
mod large_buckets {
    use gix_hash::{Kind, ObjectId};

    /// Return an id of `first_byte`, the four bytes of `key` that positions are predicted from, and `tail`.
    fn commit_id(object_hash: Kind, first_byte: u8, key: u32, tail: u64) -> ObjectId {
        let mut bytes = [0; 32];
        bytes[0] = first_byte;
        bytes[1..5].copy_from_slice(&key.to_be_bytes());
        bytes[5..13].copy_from_slice(&tail.to_be_bytes());
        ObjectId::from_bytes_or_panic(&bytes[..object_hash.len_in_bytes()])
    }

    /// Return a graph file of commits with `commit_ids` in the given order, which has to be sorted for lookups to work.
    fn file(commit_ids: &[ObjectId], object_hash: Kind) -> gix_testtools::TestResult<gix_commitgraph::File> {
        let hash_len = object_hash.len_in_bytes();
        let chunks = [
            (*b"OIDF", 256 * 4),
            (*b"OIDL", commit_ids.len() * hash_len),
            (*b"CDAT", commit_ids.len() * (hash_len + 16)),
            // The end of the chunk table is followed by the checksum.
            ([0; 4], hash_len),
        ];
        let mut data = b"CGPH\x01".to_vec();
        data.extend([object_hash as u8, chunks.len() as u8 - 1, 0 /* base graphs */]);
        let mut offset = data.len() + chunks.len() * gix_chunk::file::Index::ENTRY_SIZE;
        for (chunk_id, len) in chunks {
            data.extend(chunk_id);
            data.extend((offset as u64).to_be_bytes());
            offset += len;
        }
        data.extend((0..=u8::MAX).flat_map(|first_byte| {
            let count = commit_ids.iter().filter(|id| id.first_byte() <= first_byte).count();
            (count as u32).to_be_bytes()
        }));
        data.extend(commit_ids.iter().flat_map(ObjectId::as_slice));
        // Commit data and the checksum aren't looked at.
        data.resize(offset, 0);
        Ok(crate::mapped_file(&data, "in-memory.graph")?)
    }

    /// Return `commit_id` with a last byte, which no id of [`commit_id()`] has.
    fn absent(mut commit_id: ObjectId) -> ObjectId {
        *commit_id.as_mut_slice().last_mut().expect("ids aren't empty") = 1;
        commit_id
    }

    /// Assert that a graph file finds all of `commit_ids` where they are stored, and nothing else.
    fn assert_lookups(mut commit_ids: Vec<ObjectId>, object_hash: Kind) -> gix_testtools::TestResult {
        commit_ids.sort();
        let file = file(&commit_ids, object_hash)?;
        for (pos, commit_id) in commit_ids.iter().enumerate() {
            assert_eq!(
                file.lookup(commit_id),
                Some(gix_commitgraph::file::Position(pos as u32)),
                "{commit_id} is found where it is stored"
            );

            let mut close = absent(*commit_id);
            assert_eq!(file.lookup(close), None, "{close} merely follows {commit_id}");
            close.as_mut_slice()[4] ^= 1;
            assert_eq!(file.lookup(close), None, "{close} merely has a key like {commit_id}");
        }
        for first_byte in 0..=u8::MAX {
            let absent_commit_id = absent(commit_id(object_hash, first_byte, 1 << 31, 0));
            assert_eq!(
                file.lookup(absent_commit_id),
                None,
                "{absent_commit_id} isn't found whether its bucket is empty or not"
            );
        }

        let other_hash = if object_hash == Kind::Sha1 {
            Kind::Sha256
        } else {
            Kind::Sha1
        };
        let mut bytes = [0; 32];
        bytes[..object_hash.len_in_bytes()].copy_from_slice(commit_ids[0].as_slice());
        assert_eq!(
            file.lookup(ObjectId::from_bytes_or_panic(&bytes[..other_hash.len_in_bytes()])),
            None,
            "ids of another hash aren't found even if they are a prefix or an extension of one that is"
        );
        Ok(())
    }

    #[test]
    fn uniformly_distributed_ids() -> gix_testtools::TestResult {
        for object_hash in [Kind::Sha1, Kind::Sha256] {
            let mut state = 0x9e3779b97f4a7c15_u64;
            let mut random = || {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                state >> 32
            };
            // The last bucket is the large one to see that lookups stay within the file.
            let mut commit_ids: Vec<_> = (0..2000)
                .map(|_| commit_id(object_hash, 0xff, random() as u32, random() << 32 | random()))
                .collect();
            commit_ids.extend([0, u32::MAX].map(|key| commit_id(object_hash, 0xff, key, 0)));
            commit_ids
                .extend([0x01, 0xf0, 0xfe].map(|first_byte| commit_id(object_hash, first_byte, random() as u32, 0)));
            assert_lookups(commit_ids, object_hash)?;
        }
        Ok(())
    }

    #[test]
    fn clustered_ids() -> gix_testtools::TestResult {
        for object_hash in [Kind::Sha1, Kind::Sha256] {
            // The outlier of the first bucket is at a position smaller than the distance lookups move by to get there.
            let high_keys_with_outlier = (0..300)
                .map(|key| commit_id(object_hash, 0x00, u32::MAX - key, 0))
                .chain([commit_id(object_hash, 0x00, 1 << 28, 0)]);
            let low_keys_with_outlier = (0..300)
                .map(|key| commit_id(object_hash, 0x10, key, 0))
                .chain([commit_id(object_hash, 0x10, u32::MAX, 0)]);
            let same_key = (0..300).map(|n| commit_id(object_hash, 0x20, 0x1234_5678, n << 40));
            let same_first_8_bytes = (0..4096).map(|tail| commit_id(object_hash, 0x30, 0, tail << 16));
            assert_lookups(
                high_keys_with_outlier
                    .chain(low_keys_with_outlier)
                    .chain(same_key)
                    .chain(same_first_8_bytes)
                    .collect(),
                object_hash,
            )?;
        }
        Ok(())
    }

    #[test]
    fn unsorted_ids_do_not_panic_or_loop_forever() -> gix_testtools::TestResult {
        for object_hash in [Kind::Sha1, Kind::Sha256] {
            // Buckets hold ids with any of these first bytes, whose keys thus don't match their order either.
            let commit_ids: Vec<_> = (0..1000u32)
                .map(|n| {
                    let first_byte = [0x10, 0x42, 0x90][n as usize % 3];
                    commit_id(object_hash, first_byte, n.wrapping_mul(0x9e37_79b9), 0)
                })
                .collect();
            let file = file(&commit_ids, object_hash)?;
            for commit_id in &commit_ids {
                if let Some(pos) = file.lookup(commit_id) {
                    assert_eq!(
                        file.id_at(pos),
                        *commit_id,
                        "corrupt files may miss commits, but find no other"
                    );
                }
            }
        }
        Ok(())
    }
}
