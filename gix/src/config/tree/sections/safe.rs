use crate::{
    config,
    config::tree::{
        Key, Safe, Section,
        keys::{self, validate::BareRepository},
    },
};

impl Safe {
    /// The `safe.bareRepository` key controls whether Git accepts bare repositories found during discovery.
    ///
    /// With `all` (the default), Git accepts both discovered and explicitly specified bare repositories.
    /// With `explicit`, Git requires `--git-dir` or `GIT_DIR` to name the bare repository. This prevents
    /// Git from inadvertently using a bare repository embedded in a cloned working tree.
    pub const BARE_REPOSITORY: keys::Any<BareRepository> =
        keys::Any::new_with_validate("bareRepository", &config::Tree::SAFE, BareRepository)
            .with_default(b"all")
            .with_deviation("explicit reduces trust unless bail_if_untrusted is set");
    /// The `safe.directory` key allows protected configuration to approve repositories regardless of ownership.
    /// Appending `/*` to an absolute directory approves repositories strictly below it.
    /// The only accepted relative path is `.`, which approves a worktree or bare repository only when
    /// its root is the current directory used for opening.
    pub const DIRECTORY: keys::Any = keys::Any::new("directory", &config::Tree::SAFE);
}

impl Safe {
    /// Selects protected configuration for `safe.directory` and `safe.bareRepository`.
    pub fn directory_filter(meta: &gix_config::file::Metadata) -> bool {
        meta.source.kind() != gix_config::source::Kind::Repository
    }
}

impl Section for Safe {
    fn name(&self) -> &str {
        "safe"
    }

    fn keys(&self) -> &[&dyn Key] {
        &[&Self::BARE_REPOSITORY, &Self::DIRECTORY]
    }
}
