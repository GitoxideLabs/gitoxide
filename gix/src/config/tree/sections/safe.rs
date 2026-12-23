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
    /// Implements the directory filter to trust only global and system files, for use with `safe.directory`.
    pub fn directory_filter(meta: &gix_config::file::Metadata) -> bool {
        let kind = meta.source.kind();
        kind == gix_config::source::Kind::System || kind == gix_config::source::Kind::Global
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
