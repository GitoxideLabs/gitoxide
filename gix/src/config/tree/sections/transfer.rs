use crate::config::{
    Tree,
    tree::{Key, Section, Transfer, keys},
};

impl Transfer {
    /// Select full, incremental or automatic connectivity checking for fetch.
    pub const CONNECTIVITY_CHECK: keys::String =
        keys::String::new_string("connectivityCheck", &Tree::TRANSFER).with_default(b"full");
}

impl Section for Transfer {
    fn name(&self) -> &str {
        "transfer"
    }
    fn keys(&self) -> &[&dyn Key] {
        &[&Self::CONNECTIVITY_CHECK]
    }
}
