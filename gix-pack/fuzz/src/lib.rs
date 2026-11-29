use std::{ops::Range, path::PathBuf};

pub fn virtual_path(suffix: &str) -> PathBuf {
    PathBuf::from(format!("fuzz-input{suffix}"))
}

pub fn empty_candidates() -> Range<u32> {
    0..0
}
