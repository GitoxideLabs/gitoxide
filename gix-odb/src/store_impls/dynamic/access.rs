use crate::Store;

impl Store {
    /// The root path at which we expect to find all objects and packs, and which is the source of the
    /// alternate file traversal in case there are linked repositories.
    pub fn path(&self) -> &std::path::Path {
        &self.state.path
    }

    /// The kind of object hash to assume when dealing with pack indices and pack data files.
    pub fn object_hash(&self) -> gix_hash::Kind {
        self.state.object_hash
    }

    /// Whether or not we are allowed to use multi-pack indices
    pub fn use_multi_pack_index(&self) -> bool {
        self.state.use_multi_pack_index
    }

    /// The limits enforced when decoding objects in this store.
    pub fn decode_limits(&self) -> gix_pack::data::DecodeLimits {
        self.state.decode_limits
    }

    /// An iterator over replacements from object-ids `X` to `X-replaced` as `(X, X-replaced)`, sorted by the original id `X`.
    pub fn replacements(&self) -> impl Iterator<Item = (gix_hash::ObjectId, gix_hash::ObjectId)> + '_ {
        self.state.replacements.iter().copied()
    }
}
