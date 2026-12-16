use std::sync::atomic::{AtomicBool, Ordering};

use crate::{
    Repository, Result,
    bstr::{BStr, BString, ByteSlice},
    config::{
        cache::util::ApplyLeniency,
        tree::{Core, gitoxide::FsMonitor},
    },
};
use gix_index::{entry::Flags, extension::fs_monitor::Token};

mod daemon;
mod hook;
pub(super) mod untracked;

#[derive(Default)]
pub(super) struct Refresh {
    /// False for untracked-cache updates that leave any existing checkpoint alone.
    pub(super) update_monitor: bool,
    token: Option<Token>,
    pub(super) valid: Vec<AtomicBool>,
    untracked: Option<gix_index::extension::UntrackedCache>,
    use_untracked: bool,
    recheck_non_ascii_tracked: bool,
    fresh_untracked: bool,
    pub(super) changed: AtomicBool,
}

impl Refresh {
    pub(super) fn set_untracked(refresh: &mut Option<Self>, cache: gix_index::extension::UntrackedCache) {
        let refresh = refresh.get_or_insert_default();
        refresh.untracked = Some(cache);
        refresh.fresh_untracked = true;
        *refresh.changed.get_mut() = true;
    }

    pub(super) fn has_changes(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
    }

    pub(super) fn status(&self) -> Option<gix_status::index_as_worktree::FsMonitor<'_>> {
        self.token.as_ref()?;
        Some(gix_status::index_as_worktree::FsMonitor {
            valid: &self.valid,
            changed: &self.changed,
        })
    }

    pub(super) fn apply(self, index: &mut gix_index::State) -> bool {
        if self.update_monitor {
            for (entry, valid) in index.entries_mut().iter_mut().zip(self.valid) {
                entry.flags.set(Flags::FSMONITOR_VALID, valid.into_inner());
            }
            index.set_fs_monitor_token(self.token);
        }
        index.set_untracked(self.untracked);
        self.fresh_untracked
    }

    pub(super) fn prepare_untracked_writeback(&mut self) {
        // A new checkpoint cannot vouch for listings that predate an unusable monitor response.
        if self.token.is_some()
            && !self.use_untracked
            && let Some(cache) = &mut self.untracked
        {
            *self.changed.get_mut() |= cache.invalidate_all();
        }
    }
}

pub(super) fn refresh<'a>(
    repo: &Repository,
    index: &'a gix_index::State,
    lookup: Option<&gix_index::AccelerateLookup<'a>>,
    precompose_unicode: bool,
    progress: &dyn gix_utils::progress::Progress,
) -> Result<Option<Refresh>> {
    let _span = gix_trace::coarse!("gix::status::fsmonitor::refresh", index_entries = index.entries().len());
    let configured = repo
        .config
        .resolved
        .string_implicit_filter(Core::FS_MONITOR, repo.filter_config_section());
    let discard_untracked = repo
        .config
        .resolved
        .boolean_filter(Core::UNTRACKED_CACHE, repo.filter_config_section())
        .is_ok_and(|value| value == Some(false));
    let configured_bool = configured
        .as_ref()
        .and_then(|value| value.as_ref())
        .and_then(|value| gix_config::Boolean::try_from(value.as_bstr()).ok())
        .map(|enabled| enabled.0);
    if configured_bool == Some(false) {
        // Explicit opt-out must not consult the monitor or displace ordinary cache validation.
        return Ok((discard_untracked && index.untracked().is_some()).then(|| Refresh {
            changed: AtomicBool::new(true),
            ..Default::default()
        }));
    }
    let previous = index.fs_monitor().map(gix_index::extension::FsMonitor::token);
    let allow_external_commands = FsMonitor::ALLOW_EXTERNAL_COMMANDS
        .enrich_error(
            repo.config
                .resolved
                .boolean_filter(FsMonitor::ALLOW_EXTERNAL_COMMANDS, repo.filter_config_section()),
        )
        .with_leniency(repo.config.lenient_config)?
        .unwrap_or(true);
    let discovered = if cfg!(any(unix, windows))
        && configured.is_none()
        && repo.git_dir_trust() == gix_sec::Trust::Full
        && repo.config.resolved.string_implicit(Core::FS_MONITOR).is_none()
    {
        let checkpoint = previous.and_then(daemon::checkpoint);
        daemon::query(repo, checkpoint.unwrap_or_else(|| b"builtin:fake".as_bstr()), false)?
            .and_then(parse_v2)
            .map(|response| (response, checkpoint.is_some()))
    } else {
        None
    };
    let enabled = match configured.as_ref() {
        None => discovered.is_some(),
        Some(None) => true,
        Some(Some(_)) => configured_bool.unwrap_or(allow_external_commands),
    };
    if !enabled && index.fs_monitor().is_none() && !(discard_untracked && index.untracked().is_some()) {
        return Ok(None);
    }
    let mut untracked = if discard_untracked {
        None
    } else {
        index.untracked().cloned()
    };
    let mut changed = discard_untracked && index.untracked().is_some();
    if !enabled {
        gix_trace::debug!("filesystem monitor disabled");
        // Retain an unused Windows daemon checkpoint if there are no other updates to write.
        let has_unused_daemon_checkpoint = cfg!(windows)
            && repo.config.resolved.string_implicit(Core::FS_MONITOR).is_none()
            && previous.and_then(daemon::checkpoint).is_some();
        return Ok(Some(Refresh {
            update_monitor: true,
            token: None,
            valid: (0..index.entries().len()).map(|_| AtomicBool::new(false)).collect(),
            untracked,
            use_untracked: false,
            recheck_non_ascii_tracked: false,
            fresh_untracked: false,
            changed: AtomicBool::new(changed || (previous.is_some() && !has_unused_daemon_checkpoint)),
        }));
    }

    let force_update_threshold = FsMonitor::FORCE_UPDATE_THRESHOLD
        .try_into_usize(
            repo.config
                .resolved
                .integer_filter(FsMonitor::FORCE_UPDATE_THRESHOLD, repo.filter_config_section()),
        )
        .with_leniency(repo.config.lenient_config)?
        .unwrap_or(FsMonitor::FORCE_UPDATE_THRESHOLD_DEFAULT);
    let command = configured.flatten();
    let builtin = command.is_none() || configured_bool == Some(true);
    gix_trace::debug!(
        kind = if builtin { "daemon" } else { "hook" },
        automatic = discovered.is_some(),
        has_previous_token = previous.is_some(),
        "selected filesystem monitor"
    );
    let reuse_checkpoint = discovered.as_ref().map_or_else(
        || allow_external_commands || previous.and_then(daemon::checkpoint).is_some(),
        |(_, reuse_checkpoint)| *reuse_checkpoint,
    );
    let response = if let Some((response, _)) = discovered {
        Some(response)
    } else if builtin {
        let token = previous
            .filter(|_| reuse_checkpoint)
            .map_or_else(|| "builtin:fake".into(), |token| token_bytes(Some(token)));
        daemon::query(repo, token.as_bstr(), allow_external_commands)?.and_then(parse_v2)
    } else {
        let version = repo
            .config
            .resolved
            .integer_filter(Core::FS_MONITOR_HOOK_VERSION, repo.filter_config_section());
        let version = match version? {
            None => None,
            Some(version @ (1 | 2)) => Some(version),
            Some(version) => {
                let warning = format!("Invalid core.fsmonitorHookVersion {version}, trying protocol 2 then 1");
                gix_trace::warn!("{warning}");
                progress.info(format!("warning: {warning}"));
                None
            }
        };
        hook::query(
            repo,
            command.as_ref().expect("a hook has a command").as_bstr(),
            previous,
            version,
        )
        .ok()
        .flatten()
    };
    let previous_valid = index
        .fs_monitor()
        .filter(|_| reuse_checkpoint)
        .and_then(|monitor| monitor.valid_entries(index.entries().len()));
    let has_checkpoint = previous_valid.is_some();
    let mut use_untracked = has_checkpoint;
    let mut valid = previous_valid.unwrap_or_else(|| {
        gix_trace::debug!("no usable filesystem monitor bitmap; scanning all entries");
        vec![false; index.entries().len()]
    });
    gix_trace::debug!(
        valid_entries = valid.iter().filter(|valid| **valid).count(),
        "restored filesystem monitor bitmap"
    );
    let had_valid_entries = valid.iter().any(|valid| *valid);
    let reported_paths = response
        .as_ref()
        .and_then(|(_, paths)| invalidate(index, &mut valid, paths, lookup, untracked.as_mut(), &mut changed));
    if let Some(count) = reported_paths {
        changed |= count > force_update_threshold;
        gix_trace::debug!(
            reported_paths = count,
            force_update_threshold,
            "received filesystem monitor changes"
        );
    } else {
        gix_trace::debug!("filesystem monitor requires a full scan");
        changed |= had_valid_entries;
        valid.fill(false);
        use_untracked = false;
    }
    let token = response.map(|(token, _)| token).or_else(|| {
        builtin.then(|| Token::V2 {
            token: "builtin:fake".into(),
        })
    });
    changed |= if token.is_some() {
        !has_checkpoint
    } else {
        previous.is_some()
    };
    let mut recheck_non_ascii_tracked = false;
    if use_untracked && let Some(cache) = &untracked {
        let ascii_index_paths = index.path_backing().is_ascii();
        let ascii_cache_names = untracked::has_ascii_names(cache);
        // Native Windows monitors use literal names. If only tracked filenames are non-ASCII,
        // read the directories containing them and keep the unrelated ASCII listings.
        recheck_non_ascii_tracked = !ascii_index_paths
            && ascii_cache_names
            && cfg!(windows)
            && builtin
            && !precompose_unicode
            && untracked::non_ascii_paths_are_regular_entries_in_ascii_directories(index);
        if !ascii_cache_names || !(ascii_index_paths || recheck_non_ascii_tracked) {
            gix_trace::debug!("untracked cache filename composition is uncertain; scanning directories");
            use_untracked = false;
        }
    }
    for (entry, valid) in index.entries().iter().zip(&mut valid) {
        if entry.mode.is_submodule() || entry.stage_raw() != 0 || entry.flags.contains(Flags::INTENT_TO_ADD) {
            changed |= *valid;
            *valid = false;
        }
    }
    gix_trace::debug!(
        valid_entries = valid.iter().filter(|valid| **valid).count(),
        "refreshed filesystem monitor bitmap"
    );
    Ok(Some(Refresh {
        update_monitor: true,
        token,
        valid: valid.into_iter().map(AtomicBool::new).collect(),
        untracked,
        use_untracked,
        recheck_non_ascii_tracked,
        fresh_untracked: false,
        changed: AtomicBool::new(changed),
    }))
}

fn invalidate<'a>(
    index: &'a gix_index::State,
    valid: &mut [bool],
    data: &[u8],
    lookup: Option<&gix_index::AccelerateLookup<'a>>,
    mut untracked: Option<&mut gix_index::extension::UntrackedCache>,
    changed: &mut bool,
) -> Option<usize> {
    if data.is_empty() {
        return Some(0);
    }
    let mut count = 0;
    for reported_path in data.strip_suffix(b"\0").unwrap_or(data).split(|byte| *byte == 0) {
        if reported_path == b"/" {
            gix_trace::debug!("filesystem monitor requested a full scan");
            return None;
        }
        let path = reported_path.strip_suffix(b"/").unwrap_or(reported_path);
        if path.is_empty()
            || path.starts_with(b"/")
            || path
                .split(|byte| *byte == b'/')
                .any(|part| part == b".." || part == b".")
        {
            gix_trace::warn!("filesystem monitor returned an invalid path; scanning all entries");
            return None;
        }
        let path = path.as_bstr();
        if let Some(cache) = &mut untracked {
            let ignore_case = lookup.is_some();
            let basename = path.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
            if ignore_case && !path.is_ascii() {
                *changed |= cache.invalidate_all();
            } else if basename == b".gitignore" || (ignore_case && basename.eq_ignore_ascii_case(b".gitignore")) {
                let parent = path.rfind_byte(b'/').map_or(&b""[..], |pos| &path[..pos]);
                *changed |= cache.invalidate_path(parent.as_bstr(), ignore_case);
            } else {
                *changed |= cache.invalidate_path(path, ignore_case);
            }
        }
        if !invalidate_path(index, valid, path)
            && let Some(lookup) = lookup
        {
            if let Some(entry) = index.entry_by_path_icase(path, true, lookup) {
                invalidate_path(index, valid, entry.path(index));
            } else if let Some(entry) = index.entry_closest_to_directory_or_directory_icase(path, true, lookup) {
                invalidate_path(index, valid, entry.path(index)[..path.len()].as_bstr());
            }
        }
        count += 1;
    }
    Some(count)
}

fn invalidate_path(index: &gix_index::State, valid: &mut [bool], path: &BStr) -> bool {
    let entry = index.entry_index_by_path(path).ok();
    if let Some(entry) = entry {
        valid[entry] = false;
    }
    let mut directory = path.to_owned();
    directory.push(b'/');
    let range = index.prefixed_entries_range(directory.as_bstr());
    let found = entry.is_some() || range.is_some();
    if let Some(range) = range {
        valid[range].fill(false);
    }
    found
}

fn token_bytes(token: Option<&Token>) -> BString {
    match token {
        Some(Token::V1 { nanos_since_1970 }) => nanos_since_1970.to_string().into(),
        Some(Token::V2 { token }) => token.clone(),
        None => "0".into(),
    }
}

fn parse_v2(data: Vec<u8>) -> Option<(Token, Vec<u8>)> {
    let Some(end) = data.find_byte(0).filter(|end| *end != 0) else {
        gix_trace::warn!("filesystem monitor response has a missing or empty v2 token; scanning files");
        return None;
    };
    Some((
        Token::V2 {
            token: data[..end].into(),
        },
        data[end + 1..].to_vec(),
    ))
}
