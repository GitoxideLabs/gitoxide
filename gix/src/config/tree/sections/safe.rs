use crate::{
    config,
    config::tree::{
        Key, Safe, Section,
        keys::{self, validate::BareRepository},
    },
};

impl Safe {
    /// The `safe.bareRepository` key, honored only outside repository configuration.
    pub const BARE_REPOSITORY: keys::Any<BareRepository> =
        keys::Any::new_with_validate("bareRepository", &config::Tree::SAFE, BareRepository)
            .with_default(b"all")
            .with_deviation("explicit reduces trust unless bail_if_untrusted is set");
    /// The `safe.directory` key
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
