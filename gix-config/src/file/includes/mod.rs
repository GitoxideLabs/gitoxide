use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice, ByteVec};
use gix_error::{ErrorExt, OptionExt, Result, ResultExt, bail, message, not_found, validation};
use gix_parallel::OwnShared;
use gix_ref::Category;

use crate::{
    File, file,
    file::{Metadata, SectionId, includes, init},
    parse::Event,
};

impl File {
    /// Traverse all `include` and `includeIf` directives found in this instance and follow them, loading the
    /// referenced files from their location and adding their content right past the value that included them.
    /// A section is split when inserted sections are followed by more values in the including section.
    /// `gitdir` and `gitdir/i` conditions match the strictly resolved Git directory first, then its absolute spelling
    /// without resolving symlinks. Patterns starting with `./` use the real parent of the including config file as a
    /// literal prefix. A relative Git directory requires a working directory in
    /// [`conditional::Context`]. On Windows, drive-less rooted include paths use the current drive.
    /// `hostname:<glob>` matches the hostname provided by [`conditional::Context::hostname`] case-sensitively,
    /// even outside a repository.
    ///
    /// # Limitations
    ///
    /// - Note that this method is _not idempotent_ and calling it multiple times will resolve includes multiple
    ///   times. It's recommended use is as part of a multi-step bootstrapping which needs fine-grained control,
    ///   and unless that's given one should prefer one of the other ways of initialization that resolve includes
    ///   at the right time.
    ///
    /// # Deviation
    ///
    /// - `hasconfig:remote.*.url` will not prevent itself to include files with `[remote "name"]\nurl = x` values, but it also
    ///   won't match them, i.e. one cannot include something that will cause the condition to match or to always be true.
    pub fn resolve_includes(&mut self, options: init::Options<'_>) -> Result {
        self.resolve_includes_with_observer(options, |_| {})
    }

    /// Like [`resolve_includes()`][Self::resolve_includes()], calling `observe` with each resolved include path before
    /// checking whether the file exists or reading it.
    ///
    /// This also reports missing and empty files, which lets callers observe dependencies that are not represented by
    /// configuration sections. Only active conditional includes are reported. Paths that cannot be resolved with
    /// `options` are not reported, and root configuration paths are the caller's responsibility.
    pub fn resolve_includes_with_observer(
        &mut self,
        options: init::Options<'_>,
        mut observe: impl FnMut(&Path),
    ) -> Result {
        resolve_includes_recursive(None, self, 0, options, &mut State::new(&mut Vec::new(), &mut observe))
    }
}

pub(crate) fn resolve(config: &mut File, buf: &mut Vec<u8>, options: init::Options<'_>) -> Result {
    resolve_includes_recursive(None, config, 0, options, &mut State::new(buf, &mut |_| {}))
}

struct State<'a> {
    buf: &'a mut Vec<u8>,
    observe: &'a mut dyn FnMut(&Path),
    hostname: Option<Result<BString>>,
}

impl<'a> State<'a> {
    fn new(buf: &'a mut Vec<u8>, observe: &'a mut dyn FnMut(&Path)) -> Self {
        State {
            buf,
            observe,
            hostname: None,
        }
    }
}

fn resolve_includes_recursive(
    search_config: Option<&File>,
    target_config: &mut File,
    depth: u8,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result {
    if depth == options.includes.max_depth && !options.includes.err_on_max_depth_exceeded {
        return Ok(());
    }

    for id in target_config.section_order.clone().into_iter() {
        let section = &target_config.sections[&id];
        let header = &section.header;
        let backing = &target_config.backing;
        let header_name = header.name.as_bstr_in(backing);
        let mut paths = None;
        if header_name.eq_ignore_ascii_case(b"include") && header.subsection_name.is_none() {
            paths = Some(gather_paths(section, backing));
        } else if header_name.eq_ignore_ascii_case(b"includeIf")
            && let Some(condition) = &header.subsection_name
        {
            let target_config_path = section.meta.path.as_deref();
            if include_condition_match(
                condition.value_in(backing),
                target_config_path,
                search_config.unwrap_or(target_config),
                options.includes,
                &mut state.hostname,
            )? {
                paths = Some(gather_paths(section, backing));
            }
        }
        if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
            insert_includes_recursively(id, paths, target_config, depth, options, state)?;
        }
    }
    Ok(())
}

fn insert_includes_recursively(
    mut section_id: SectionId,
    include_paths: Vec<(usize, Option<BString>)>,
    target_config: &mut File,
    depth: u8,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result {
    let meta = OwnShared::clone(&target_config.sections[&section_id].meta);
    let mut events = std::mem::take(
        &mut target_config
            .sections
            .get_mut(&section_id)
            .expect("include section is present")
            .body
            .0,
    )
    .into_iter();
    let mut consumed_events = 0;
    let result = (|| {
        for (value_end, config_path) in include_paths {
            let config_path =
                crate::Path::from(config_path.ok_or_raise(|| validation("Missing value for include path"))?);
            let target_config_path = meta.path.as_deref();
            let config_path = match resolve_path(config_path, target_config_path, options.includes)? {
                Some(p) => p,
                None => continue,
            };
            (state.observe)(&config_path);
            match std::fs::metadata(&config_path) {
                Ok(meta) if meta.is_file() => {}
                Ok(meta) if meta.is_dir() => bail!(validation(format!(
                    "Included configuration is a directory: {}",
                    config_path.display()
                ))),
                Ok(_) => continue,
                Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => continue,
                Err(_) if options.ignore_io_errors => continue,
                Err(err) => {
                    return Err(err.and_raise(message!(
                        "Could not inspect included configuration at {}",
                        config_path.display()
                    )));
                }
            }
            if depth == options.includes.max_depth {
                bail!(validation(format!(
                    "The maximum allowed length {} of the file include chain built by following nested resolve_includes is exceeded",
                    options.includes.max_depth
                )));
            }

            let buf = &mut *state.buf;
            buf.clear();
            if let Err(err) = std::fs::File::open(&config_path).and_then(|mut file| std::io::copy(&mut file, buf)) {
                if options.ignore_io_errors {
                    continue;
                }
                return Err(err.and_raise(message!(
                    "Could not read included configuration file at {}",
                    config_path.display()
                )));
            }
            let config_meta = Metadata {
                path: Some(config_path),
                trust: meta.trust,
                level: meta.level + 1,
                source: meta.source,
            };
            let no_follow_options = init::Options {
                includes: includes::Options::no_follow(),
                ..options
            };

            let mut include_config = File::from_bytes_owned(buf, config_meta, no_follow_options)
                .or_raise(|| message("Could not parse included configuration file"))?;
            resolve_includes_recursive(Some(target_config), &mut include_config, depth + 1, options, state)?;

            if include_config.section_order.is_empty() && include_config.frontmatter_events.is_empty() {
                continue;
            }
            let anchor = section_id;
            if !include_config.section_order.is_empty()
                && let Some(split_at) = split_after_directive(events.as_slice(), value_end - consumed_events)
            {
                let section = target_config
                    .sections
                    .get_mut(&anchor)
                    .expect("include section is present");
                section.body.0.extend(events.by_ref().take(split_at));
                let continuation = file::SectionData {
                    header: section.header.clone(),
                    body: Default::default(),
                    meta: OwnShared::clone(&meta),
                    id: anchor,
                };
                section_id = target_config.insert_section_after(continuation, anchor);
                if let Some(postmatter) = target_config.frontmatter_post_section.remove(&anchor) {
                    target_config.frontmatter_post_section.insert(section_id, postmatter);
                }
                consumed_events += split_at;
            }
            target_config
                .append_or_insert(include_config, Some(anchor))
                .or_raise(|| message("Could not append included configuration"))?;
        }
        Ok(())
    })();
    target_config
        .sections
        .get_mut(&section_id)
        .expect("include section is present")
        .body
        .0
        .extend(events);
    result
}

fn split_after_directive(events: &[Event], value_end: usize) -> Option<usize> {
    let rest = &events[value_end..];
    let next_key = rest
        .iter()
        .position(|event| matches!(event, Event::SectionValueName(_)))?;
    // Keep the inline comment with its directive and the next newline with the continuation header.
    Some(
        value_end
            + rest[..next_key]
                .iter()
                .position(|event| matches!(event, Event::Newline(_)))
                .unwrap_or(next_key),
    )
}

fn gather_paths(section: &file::SectionData, backing: &[u8]) -> Vec<(usize, Option<BString>)> {
    section.body.values_with_end_in(backing, "path").collect()
}

fn include_condition_match(
    condition: &BStr,
    target_config_path: Option<&Path>,
    search_config: &File,
    options: Options<'_>,
    hostname: &mut Option<Result<BString>>,
) -> Result<bool> {
    let mut tokens = condition.splitn(2, |b| *b == b':');
    let (prefix, condition) = match (tokens.next(), tokens.next()) {
        (Some(a), Some(b)) => (a, b),
        _ => return Ok(false),
    };
    let condition = condition.as_bstr();
    match prefix {
        b"gitdir" => gitdir_matches(
            condition,
            target_config_path,
            options,
            gix_glob::wildmatch::Mode::empty(),
        ),
        b"gitdir/i" => gitdir_matches(
            condition,
            target_config_path,
            options,
            gix_glob::wildmatch::Mode::IGNORE_CASE,
        ),
        b"onbranch" => Ok(onbranch_matches(condition, options.conditional).is_some()),
        b"hostname" => {
            let Some(lookup) = options.conditional.hostname else {
                return Ok(false);
            };
            Ok(hostname.get_or_insert_with(lookup).as_ref().is_ok_and(|hostname| {
                gix_glob::wildmatch(condition, hostname.as_bstr(), gix_glob::wildmatch::Mode::empty())
            }))
        }
        b"hasconfig" => {
            let mut tokens = condition.splitn(2, |b| *b == b':');
            let (key_glob, value_glob) = match (tokens.next(), tokens.next()) {
                (Some(a), Some(b)) => (a, b),
                _ => return Ok(false),
            };
            if key_glob.as_bstr() != "remote.*.url" {
                return Ok(false);
            }
            let Some(sections) = search_config.sections_by_name("remote") else {
                return Ok(false);
            };
            for remote in sections {
                for url in remote.values("url") {
                    let glob_matches = gix_glob::wildmatch(
                        value_glob.as_bstr(),
                        url.as_ref(),
                        gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
                    );
                    if glob_matches {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn read_hostname(hostname: &mut [u8; 256]) -> Result<()> {
    use gix_error::ErrorExt;

    // SAFETY: The buffer is writable for the supplied length.
    if unsafe { libc::gethostname(hostname.as_mut_ptr().cast(), hostname.len()) } != 0 {
        return Err(std::io::Error::last_os_error().and_raise(message("Could not obtain the hostname")));
    }
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn read_hostname(hostname: &mut [u8; 256]) -> Result<()> {
    use gix_error::ErrorExt;
    use windows_sys::Win32::Networking::WinSock::{WSACleanup, WSADATA, WSAGetLastError, WSAStartup, gethostname};

    let mut data = WSADATA::default();
    let len = i32::try_from(hostname.len()).expect("the fixed hostname buffer length fits in i32");
    // SAFETY: Both output buffers are valid, and each successful startup is paired with cleanup.
    unsafe {
        let status = WSAStartup(0x0202, &mut data);
        if status != 0 {
            return Err(std::io::Error::from_raw_os_error(status).and_raise(message("Could not initialize Winsock")));
        }
        let result = if gethostname(hostname.as_mut_ptr(), len) == 0 {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(WSAGetLastError())
                .and_raise(message("Could not obtain the hostname")))
        };
        WSACleanup();
        result
    }
}

#[cfg(not(any(unix, windows)))]
fn read_hostname(_hostname: &mut [u8; 256]) -> Result<()> {
    use gix_error::ErrorExt;

    Err(gix_error::unsupported("Hostname lookup is not supported on this platform").raise())
}

fn onbranch_matches(
    condition: &BStr,
    conditional::Context { branch_name, .. }: conditional::Context<'_>,
) -> Option<()> {
    let branch_name = branch_name?;
    let (_, branch_name) = branch_name
        .category_and_short_name()
        .filter(|(cat, _)| *cat == Category::LocalBranch)?;

    let condition: BString = if condition.ends_with(b"/") {
        let mut condition: BString = condition.into();
        condition.push_str("**");
        condition
    } else {
        condition.into()
    };

    gix_glob::wildmatch(
        condition.as_bstr(),
        branch_name,
        gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
    )
    .then_some(())
}

fn gitdir_matches(
    condition_path: &BStr,
    target_config_path: Option<&Path>,
    Options {
        conditional: conditional::Context {
            git_dir, current_dir, ..
        },
        interpolate: context,
        err_on_interpolation_failure,
        err_on_missing_config_path,
        allow_missing_git_dir_parents,
        ..
    }: Options<'_>,
    wildmatch_mode: gix_glob::wildmatch::Mode,
) -> Result<bool> {
    if !err_on_interpolation_failure && git_dir.is_none() {
        return Ok(false);
    }
    let git_dir = git_dir
        .ok_or_raise(|| not_found("The git directory must be provided to support `gitdir:` conditional includes"))?;
    let cwd = if git_dir.is_relative() {
        current_dir.filter(|cwd| cwd.is_absolute()).ok_or_raise(|| {
            gix_error::validation("An absolute current directory must be provided for a relative git directory")
        })?
    } else {
        Path::new("")
    };
    let resolve = if allow_missing_git_dir_parents {
        gix_path::realpath_opts
    } else {
        gix_path::realpath_strict
    };
    let expanded_git_dir = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(
        resolve(git_dir, cwd, gix_path::realpath::MAX_SYMLINKS)
            .or_raise(|| message("Could not resolve the git directory to its real path"))?,
    )?);

    let mut pattern_path = match check_interpolation_result(
        err_on_interpolation_failure,
        crate::Path::from(condition_path.to_owned()).interpolate(context),
    )
    .or_raise(|| message("Could not interpolate conditional include path"))?
    {
        Some(path) => gix_path::into_bstr(path)?.into_owned(),
        // Git keeps the original condition pattern when interpolation fails.
        None => condition_path.to_owned(),
    };
    // NOTE: yes, only if we do path interpolation will the slashes be forced to unix separators on windows
    if pattern_path != condition_path {
        pattern_path = gix_path::to_unix_separators_on_windows(pattern_path).into_owned();
    }

    let match_descendants = pattern_path.ends_with(b"/");
    let mut literal_prefix = BString::default();
    if let Some(relative_pattern_path) = pattern_path.strip_prefix(b"./") {
        if !err_on_missing_config_path && target_config_path.is_none() {
            return Ok(false);
        }
        let target_config_path = target_config_path.ok_or_raise(|| {
            not_found(
                "Include paths from environment variables must not be relative as no config file path exists as root",
            )
        })?;
        let real_config_path = if cfg!(unix) {
            match target_config_path.canonicalize() {
                Err(err) if err.kind() == ErrorKind::NotFound => gix_path::realpath(target_config_path),
                path => path.or_error(),
            }
        } else {
            gix_path::realpath(target_config_path)
        }
        .or_raise(|| message("Could not resolve the including configuration file to its real path"))?;
        let parent_dir = real_config_path
            .parent()
            .ok_or_raise(|| validation("The including configuration path must have a parent directory"))?;
        literal_prefix = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(parent_dir)?).into_owned();
        if !literal_prefix.ends_with(b"/") {
            literal_prefix.push(b'/');
        }
        pattern_path = relative_pattern_path.into();
    } else if pattern_path.iter().next() != Some(&(std::path::MAIN_SEPARATOR as u8))
        && !gix_path::from_bstr(pattern_path.clone())?.is_absolute()
    {
        // A leading backslash anchors a pattern on Windows.
        pattern_path.insert_str(0, "**/");
    }
    if match_descendants {
        pattern_path.push_str("**");
    }

    let match_mode = gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL | wildmatch_mode;
    let matches = |path: &BStr| {
        let (prefix, path) = path.split_at_checked(literal_prefix.len())?;
        let prefix_matches = if match_mode.contains(gix_glob::wildmatch::Mode::IGNORE_CASE) {
            prefix.eq_ignore_ascii_case(&literal_prefix)
        } else {
            prefix == literal_prefix.as_slice()
        };
        prefix_matches.then(|| gix_glob::wildmatch(pattern_path.as_bstr(), path.as_bstr(), match_mode))
    };
    match matches(expanded_git_dir.as_ref()) {
        Some(false) => {}
        result => return Ok(result.unwrap_or(false)),
    }

    let git_dir_spelling = gix_path::into_bstr(git_dir)?;
    // Git also leaves drive-qualified Windows spellings as-is during the fallback.
    let absolute_git_dir = gix_path::to_unix_separators_on_windows(
        if git_dir.is_absolute() || cfg!(windows) && gix_path::windows_drive_prefix(&git_dir_spelling).is_some() {
            git_dir_spelling
        } else {
            gix_path::into_bstr(cwd.join(git_dir))?
        },
    );
    Ok(matches(absolute_git_dir.as_ref()).unwrap_or(false))
}

fn check_interpolation_result(disable: bool, res: Result<impl Into<PathBuf>>) -> Result<Option<PathBuf>> {
    if disable {
        return res.map(|path| Some(path.into()));
    }
    match res {
        Ok(good) => Ok(Some(good.into())),
        Err(err) if err.is_validation() => Err(err),
        Err(_) => Ok(None),
    }
}

fn resolve_path(
    path: crate::Path,
    target_config_path: Option<&Path>,
    includes::Options {
        interpolate: context,
        err_on_interpolation_failure,
        err_on_missing_config_path,
        ..
    }: includes::Options<'_>,
) -> Result<Option<PathBuf>> {
    let path = match check_interpolation_result(err_on_interpolation_failure, path.interpolate(context))
        .or_raise(|| message("Could not interpolate include path"))?
    {
        Some(p) => p,
        None => return Ok(None),
    };
    let path: PathBuf = if !path.has_root() {
        if !err_on_missing_config_path && target_config_path.is_none() {
            return Ok(None);
        }
        target_config_path
            .ok_or_raise(|| {
                not_found("Include paths from environment variables must not be relative as no config file path exists as root")
            })?
            .parent()
            .expect("path is a config file which naturally lives in a directory")
            .join(path)
    } else {
        path
    };
    Ok(Some(path))
}

mod types;
pub use types::{Options, conditional};
