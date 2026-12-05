use std::{env, num::NonZeroUsize, ops::ControlFlow, time::Instant};

use gix::{
    Result,
    dir::{EntryRef, entry::Status, walk},
    error::{OptionExt, ResultExt, bail, message},
};

struct Discard;

impl walk::Delegate for Discard {
    fn should_interrupt(&self) -> bool {
        false
    }

    fn can_recurse(&mut self, _entry: EntryRef<'_>, default: bool) -> bool {
        default
    }

    fn emit(&mut self, _entry: EntryRef<'_>, _collapsed_directory_status: Option<Status>) -> walk::Action {
        ControlFlow::Continue(())
    }
}

fn main() -> Result<()> {
    let Some(worktree) = env::var_os("GIX_DIR_BENCH_REPO") else {
        eprintln!("Set GIX_DIR_BENCH_REPO to a worktree root to benchmark the directory walk");
        return Ok(());
    };
    let mut args = env::args_os().skip(1).filter(|arg| arg != "--bench");
    let mode = args.next().unwrap_or_else(|| "status".into());
    let walks = args
        .next()
        .unwrap_or_else(|| "5".into())
        .to_str()
        .ok_or_raise(|| message("expected an ASCII walk count"))?
        .parse::<NonZeroUsize>()
        .or_raise(|| message("expected a positive walk count"))?;
    let patterns = args
        .map(gix::path::os_string_into_bstring)
        .collect::<Result<Vec<_>>>()?;

    env::set_current_dir(&worktree).or_raise(|| message!("could not enter benchmark worktree {worktree:?}"))?;
    let repo = gix::open_opts(".", gix::open::Options::isolated())?;
    let index = repo.index()?;
    let options = repo
        .dirwalk_options()?
        .empty_patterns_match_prefix(true)
        .emit_untracked(walk::EmissionMode::CollapseDirectory);
    let options = match mode.to_str() {
        Some("status") => options,
        Some("status-all") => options.emit_untracked(walk::EmissionMode::Matching),
        Some("clean") => options
            .for_deletion(Some(Default::default()))
            .emit_empty_directories(true),
        _ => bail!(message("expected status, status-all, or clean as the benchmark mode")),
    };

    let mut outcome = walk::Outcome::default();
    let start = Instant::now();
    for _ in 0..walks.get() {
        outcome = repo.dirwalk(&index, &patterns, options, &mut Discard)?.dirwalk;
        if outcome.read_dir_errors != 0 {
            bail!(message!(
                "the walk skipped {} directory read errors",
                outcome.read_dir_errors
            ));
        }
    }
    println!(
        "walks={walks} wall_ms_per_walk={:.3} seen_entries={} returned_entries={} read_dir_calls={}",
        start.elapsed().as_secs_f64() * 1_000.0 / walks.get() as f64,
        outcome.seen_entries,
        outcome.returned_entries,
        outcome.read_dir_calls,
    );
    Ok(())
}
