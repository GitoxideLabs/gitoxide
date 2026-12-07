use std::{
    fmt::{Debug, Formatter},
    path::Path,
};

use crate::{
    File,
    file::{self, COMMIT_DATA_ENTRY_SIZE_SANS_HASH, commit::Commit},
};

/// Access
impl File {
    /// The number of base graphs that this file depends on.
    pub fn base_graph_count(&self) -> u8 {
        self.base_graph_count
    }

    /// Returns the commit data for the commit located at the given lexicographical position.
    ///
    /// `pos` must range from 0 to `self.num_commits()`.
    ///
    /// # Panics
    ///
    /// Panics if `pos` is out of bounds.
    pub fn commit_at(&self, pos: file::Position) -> Commit<'_> {
        Commit::new(self, pos)
    }

    /// The kind of hash used in this File.
    ///
    /// Note that it is always conforming to the hash used in the owning repository.
    pub fn object_hash(&self) -> gix_hash::Kind {
        self.object_hash
    }

    /// Returns an object id at the given index in our list of (sorted) hashes.
    /// The position ranges from 0 to `self.num_commits()`
    // copied from gix-odb/src/pack/index/ext
    pub fn id_at(&self, pos: file::Position) -> &gix_hash::oid {
        assert!(
            pos.0 < self.num_commits(),
            "expected lexicographical position less than {}, got {}",
            self.num_commits(),
            pos.0
        );
        let pos: usize = pos
            .0
            .try_into()
            .expect("an architecture able to hold 32 bits of integer");
        let start = self.oid_lookup_offset + (pos * self.hash_len);
        gix_hash::oid::from_bytes_unchecked(&self.data[start..][..self.hash_len])
    }

    /// Return an iterator over all object hashes stored in the base graph.
    pub fn iter_base_graph_ids(&self) -> impl Iterator<Item = &gix_hash::oid> {
        let start = self.base_graphs_list_offset.unwrap_or(0);
        let base_graphs_list = &self.data[start..][..self.hash_len * usize::from(self.base_graph_count)];
        base_graphs_list
            .chunks_exact(self.hash_len)
            .map(gix_hash::oid::from_bytes_unchecked)
    }

    /// return an iterator over all commits in this file.
    pub fn iter_commits(&self) -> impl Iterator<Item = Commit<'_>> {
        (0..self.num_commits()).map(move |i| self.commit_at(file::Position(i)))
    }

    /// Return an iterator over all object hashes stored in this file.
    pub fn iter_ids(&self) -> impl Iterator<Item = &gix_hash::oid> {
        (0..self.num_commits()).map(move |i| self.id_at(file::Position(i)))
    }

    /// Translate the given object hash to its position within this file, if present.
    pub fn lookup(&self, id: impl AsRef<gix_hash::oid>) -> Option<file::Position> {
        self.lookup_inner(id.as_ref())
    }

    fn lookup_inner(&self, id: &gix_hash::oid) -> Option<file::Position> {
        use std::cmp::Ordering::*;

        const MAX_EXPONENTIAL_STEPS: usize = 4;

        // Comparing the first eight bytes as a big-endian integer preserves their lexicographic order.
        let head = |id: &gix_hash::oid| id.as_bytes().first_chunk().copied().map(u64::from_be_bytes);
        let id_head = head(id)?;
        let first_byte = (id_head >> 56) as usize;
        let bucket_end = self.fan[first_byte];
        let bucket_start = if first_byte != 0 { self.fan[first_byte - 1] } else { 0 };
        let (mut lower_bound, mut upper_bound) = (bucket_start, bucket_end);

        // The first byte selected the bucket. Map the next four bytes, as a fraction of 2^32,
        // onto the bucket's width to estimate the rank of a uniformly distributed commit id.
        let key = (id_head >> 24) & 0xffff_ffff;
        let predicted = bucket_start + ((u64::from(bucket_end - bucket_start) * key) >> 32) as u32;

        let mut expected = predicted;
        let mut exponential_steps_left = MAX_EXPONENTIAL_STEPS;
        while lower_bound < upper_bound {
            let mid = expected.clamp(lower_bound, upper_bound - 1);
            let mid_commit_id = self.id_at(file::Position(mid));
            let mid_head = head(mid_commit_id)?;
            match id_head.cmp(&mid_head).then_with(|| id.cmp(mid_commit_id)) {
                Less => upper_bound = mid,
                Equal => return Some(file::Position(mid)),
                Greater => lower_bound = mid + 1,
            }
            // A tied key gives no distance estimate, and a poor prediction should only cost a few probes.
            if mid_head >> 24 == id_head >> 24 {
                exponential_steps_left = 0;
            }
            expected = if exponential_steps_left != 0 && upper_bound == bucket_end {
                // All probes so far sort before `id`.
                exponential_steps_left -= 1;
                lower_bound.saturating_add(lower_bound - predicted - 1)
            } else if exponential_steps_left != 0 && lower_bound == bucket_start {
                // All probes so far sort after `id`.
                exponential_steps_left -= 1;
                upper_bound.saturating_sub(predicted - upper_bound + 1)
            } else {
                u32::midpoint(lower_bound, upper_bound)
            };
        }
        None
    }

    /// Returns the number of commits in this graph file.
    ///
    /// The maximum valid `file::Position` that can be used with this file is one less than
    /// `num_commits()`.
    pub fn num_commits(&self) -> u32 {
        self.fan[255]
    }

    /// Returns the path to this file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl File {
    /// Returns the byte slice for the given commit in this file's Commit Data (CDAT) chunk.
    pub(crate) fn commit_data_bytes(&self, pos: file::Position) -> &[u8] {
        assert!(
            pos.0 < self.num_commits(),
            "expected lexicographical position less than {}, got {}",
            self.num_commits(),
            pos.0
        );
        let pos: usize = pos
            .0
            .try_into()
            .expect("an architecture able to hold 32 bits of integer");
        let entry_size = self.hash_len + COMMIT_DATA_ENTRY_SIZE_SANS_HASH;
        let start = self.commit_data_offset + (pos * entry_size);
        &self.data[start..][..entry_size]
    }

    /// Returns the byte slice for this file's entire Extra Edge List (EDGE) chunk.
    pub(crate) fn extra_edges_data(&self) -> Option<&[u8]> {
        Some(&self.data[self.extra_edges_list_range.clone()?])
    }
}

impl Debug for File {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, r#"File("{:?}")"#, self.path.display())
    }
}
