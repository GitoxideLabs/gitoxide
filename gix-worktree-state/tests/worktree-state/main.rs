mod checkout;
mod checkout_changes;
mod discard;

use std::path::{Path, PathBuf};

pub use gix_testtools::Result;

pub use gix_testtools::scripted_fixture_read_only;

pub fn fixture_path(name: &str) -> PathBuf {
    crate::scripted_fixture_read_only(Path::new(name).with_extension("sh")).expect("script works")
}

fn odb_at(objects_dir: impl Into<std::path::PathBuf>) -> Result<gix_odb::Handle> {
    Ok(gix_odb::at(objects_dir, gix_testtools::object_hash())?)
}
