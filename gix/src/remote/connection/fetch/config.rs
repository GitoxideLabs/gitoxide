use crate::error::{ResultExt, message};
use crate::{
    Repository, Result,
    config::{
        cache::util::ApplyLeniency,
        tree::{Pack, Transfer},
    },
};

pub fn index_threads(repo: &Repository) -> Result<Option<usize>> {
    Pack::THREADS
        .try_into_usize(
            repo.config
                .resolved
                .integer_filter(Pack::THREADS, repo.filter_config_section()),
        )
        .with_leniency(repo.options.lenient_config)
        .or_raise(|| message("The configured pack thread count is invalid"))
}

pub fn pack_index_version(repo: &Repository) -> Result<gix_pack::index::Version> {
    Ok(Pack::INDEX_VERSION
        .try_into_index_version(repo.config.resolved.integer(Pack::INDEX_VERSION))
        .with_leniency(repo.options.lenient_config)
        .or_raise(|| message("The configured pack index version is invalid"))?
        .unwrap_or(gix_pack::index::Version::V2))
}

pub(super) fn incremental(repo: &Repository, commits: usize) -> bool {
    repo.config
        .resolved
        .string(Transfer::CONNECTIVITY_CHECK)
        .is_some_and(|value| use_incremental(value.as_ref(), commits))
}

fn use_incremental(value: &crate::bstr::BStr, commits: usize) -> bool {
    match value.to_ascii_lowercase().as_slice() {
        b"full" => false,
        b"incremental" => true,
        b"auto" => commits <= 1000,
        mode => {
            if let Some(limit) = mode
                .strip_prefix(b"auto=")
                .and_then(|n| gix_config::Integer::from_bytes::<usize>(n).ok())
            {
                return commits <= limit;
            }
            gix_trace::warn!("Unknown transfer.connectivityCheck '{value}', using full");
            false
        }
    }
}

#[cfg(test)]
#[test]
fn automatic_cutoff_is_inclusive() {
    assert!(use_incremental("auto".into(), 1000));
    assert!(!use_incremental("auto".into(), 1001));
    assert!(use_incremental("AUTO=1k".into(), 1024));
    assert!(!use_incremental("auto=0".into(), 1));
    assert!(!use_incremental("auto=-1".into(), 1));
    assert!(use_incremental("INCREMENTAL".into(), 1001));
    assert!(!use_incremental("full".into(), 1));
}
