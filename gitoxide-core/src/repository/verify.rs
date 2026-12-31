use gix::{Result, error::ResultExt};

use crate::{OutputFormat, pack};

/// A general purpose context for many operations provided here
pub struct Context {
    /// If set, provide statistics to `out` in the given format
    pub output_statistics: Option<OutputFormat>,
    /// If set, don't use more than this amount of threads.
    /// Otherwise, usually use as many threads as there are logical cores.
    /// A value of 0 is interpreted as no-limit
    pub thread_limit: Option<usize>,
    pub verify_mode: pack::verify::Mode,
    pub algorithm: pack::verify::Algorithm,
}

pub const PROGRESS_RANGE: std::ops::RangeInclusive<u8> = 1..=3;

pub fn integrity(
    repo: gix::Repository,
    mut out: impl std::io::Write,
    mut progress: impl gix::NestedProgress + 'static,
    should_interrupt: &(dyn Fn() -> bool + Sync),
    Context {
        output_statistics,
        thread_limit,
        verify_mode,
        algorithm,
    }: Context,
) -> Result<()> {
    #[cfg_attr(not(feature = "serde"), allow(unused))]
    let outcome = repo.objects.store_ref().verify_integrity(
        &mut progress,
        should_interrupt,
        gix::odb::pack::index::verify::integrity::Options {
            verify_mode,
            traversal: algorithm.into(),
            thread_limit,
            // TODO: a way to get the pack cache from a handle
            make_pack_lookup_cache: || gix::odb::pack::cache::Never,
        },
    )?;
    if let Some(index) = repo.worktree().map(|wt| wt.index()).transpose()? {
        index.verify_integrity()?;
        index.verify_entries()?;
        index.verify_extensions(true, &repo.objects)?;
        progress.info(format!("Index at \"{}\" OK", index.path().display()));
    }
    match output_statistics {
        Some(OutputFormat::Human) => {
            writeln!(out, "Human output is currently unsupported, use JSON instead").or_error()?;
        }
        #[cfg(feature = "serde")]
        Some(OutputFormat::Json) => {
            let mut outcome = outcome;
            let display_path = |path: &mut std::path::PathBuf| {
                if let Ok(relative) = path.strip_prefix(repo.common_dir()) {
                    *path = repo.common_dir_original().join(relative);
                }
            };
            for store in &mut outcome.loose_object_stores {
                display_path(&mut store.path);
            }
            for index in &mut outcome.index_statistics {
                display_path(&mut index.path);
                if let gix::odb::store::verify::integrity::SingleOrMultiStatistics::Multi(packs) = &mut index.statistics
                {
                    for (path, _) in packs {
                        display_path(path);
                    }
                }
            }
            serde_json::to_writer_pretty(
                out,
                &serde_json::json!({
                    "index_statistics" : outcome.index_statistics,
                    "loose_object-stores" : outcome.loose_object_stores
                }),
            )
            .or_error()?;
        }
        None => {}
    }
    Ok(())
}
