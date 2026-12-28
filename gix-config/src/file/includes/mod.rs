use std::path::{Path, PathBuf};

use bstr::{BStr, BString, ByteSlice, ByteVec};
use gix_error::{OptionExt, Result, ResultExt, message, not_found};
use gix_ref::Category;

use crate::{
    File, file,
    file::{Metadata, SectionId, includes, init},
};

impl File {
    /// Traverse all `include` and `includeIf` directives found in this instance and follow them, loading the
    /// referenced files from their location and adding their content right past the value that included them.
    /// `gitdir` and `gitdir/i` conditions match the strictly resolved Git directory first, then its absolute spelling
    /// without resolving symlinks. A relative Git directory requires a working directory in
    /// [`conditional::Context`]. On Windows, drive-less rooted include paths use the current drive.
    /// `hasconfig:remote.*.url` sees URLs from all active includes regardless of order, except for
    /// files included directly or indirectly by another `hasconfig` condition.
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
    /// - included values are added after the _section_ that included them, not directly after the value. This is
    ///   a deviation from how git does it, as it technically adds new value right after the include path itself,
    ///   technically 'splitting' the section. This can only make a difference if the `include` section also has values
    ///   which later overwrite portions of the included file, which seems unusual as these would be related to `includes`.
    ///   We can fix this by 'splitting' the include section if needed so the included sections are put into the right place.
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
        if options.includes.max_depth == 0 {
            return Ok(());
        }
        resolve_includes(self, options, &mut State::new(&mut Vec::new(), &mut observe))
    }
}

pub(crate) fn resolve(config: &mut File, buf: &mut Vec<u8>, options: init::Options<'_>) -> Result {
    resolve_includes(config, options, &mut State::new(buf, &mut |_| {}))
}

struct State<'a> {
    buf: &'a mut Vec<u8>,
    observe: &'a mut dyn FnMut(&Path),
    hostname: Option<Result<BString>>,
    needs_remote_urls: bool,
}

impl<'a> State<'a> {
    fn new(buf: &'a mut Vec<u8>, observe: &'a mut dyn FnMut(&Path)) -> Self {
        State {
            buf,
            observe,
            hostname: None,
            needs_remote_urls: false,
        }
    }
}

enum Include {
    Files(SectionId, Vec<(File, Vec<Include>)>),
    HasConfig(SectionId, BString),
}

fn resolve_includes(config: &mut File, options: init::Options<'_>, state: &mut State<'_>) -> Result {
    // Keep files separate until URLs are known so each include retains its position and trailing comments.
    let includes = collect_includes(config, 0, options, state)?;
    let mut urls = Vec::new();
    if state.needs_remote_urls {
        collect_remote_urls(config, &includes, &mut urls);
    }
    insert_includes(config, includes, 0, &urls, options, state)
}

fn collect_remote_urls(config: &File, includes: &[Include], urls: &mut Vec<BString>) {
    let name = crate::parse::section::Name::from_str_unchecked("remote");
    if let Some(remotes) = config.section_lookup_tree.get(&name) {
        for id in remotes.by_subsection.values().flatten() {
            let remote = &config.sections[id];
            urls.extend(remote.body.values_implicit_in(&config.backing, "url").flatten());
        }
    }
    for include in includes {
        if let Include::Files(_, files) = include {
            for (file, children) in files {
                collect_remote_urls(file, children, urls);
            }
        }
    }
}

fn collect_includes(
    config: &File,
    depth: u8,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result<Vec<Include>> {
    if depth == options.includes.max_depth {
        return if options.includes.err_on_max_depth_exceeded {
            Err(message!(
                "The maximum allowed length {} of the file include chain built by following nested resolve_includes is exceeded",
                options.includes.max_depth
            ).validation_error())
        } else {
            Ok(Vec::new())
        };
    }

    let mut includes = Vec::new();
    for &id in &config.section_order {
        let section = &config.sections[&id];
        let header = &section.header;
        let name = header.name.as_bstr_in(&config.backing);
        if name.eq_ignore_ascii_case(b"includeIf")
            && let Some(condition) = &header.subsection_name
        {
            let condition = condition.value_in(&config.backing);
            if let Some(pattern) = condition.strip_prefix(b"hasconfig:remote.*.url:") {
                state.needs_remote_urls = true;
                includes.push(Include::HasConfig(id, pattern.into()));
                continue;
            }
            if !include_condition_match(
                condition,
                section.meta.path.as_deref(),
                options.includes,
                &mut state.hostname,
            )? {
                continue;
            }
        } else if !name.eq_ignore_ascii_case(b"include") || header.subsection_name.is_some() {
            continue;
        }
        includes.push(Include::Files(id, load_files(config, id, depth, options, state)?));
    }
    Ok(includes)
}

fn load_files(
    config: &File,
    id: SectionId,
    depth: u8,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result<Vec<(File, Vec<Include>)>> {
    let section = &config.sections[&id];
    let meta = &section.meta;
    let mut files = Vec::new();
    for config_path in gather_paths(section, &config.backing) {
        let target_config_path = meta.path.as_deref();
        let config_path = match resolve_path(config_path, target_config_path, options.includes)? {
            Some(p) => p,
            None => continue,
        };
        (state.observe)(&config_path);
        if !config_path.is_file() {
            continue;
        }

        let buf = &mut *state.buf;
        buf.clear();
        std::io::copy(
            &mut std::fs::File::open(&config_path).or_raise(|| {
                message!(
                    "Could not read included configuration file at \"{}\"",
                    config_path.display()
                )
            })?,
            buf,
        )
        .or_raise(|| message("Failed to copy configuration file into buffer"))?;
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

        let file = File::from_bytes_owned(buf, config_meta, no_follow_options)
            .or_raise(|| message("Could not parse included configuration file"))?;
        let children = collect_includes(&file, depth + 1, options, state)?;
        files.push((file, children));
    }
    Ok(files)
}

fn insert_includes(
    config: &mut File,
    includes: Vec<Include>,
    depth: u8,
    urls: &[BString],
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result {
    for include in includes {
        let (id, files) = match include {
            Include::Files(id, files) => (id, files),
            Include::HasConfig(id, pattern) => {
                if !urls.iter().any(|url| {
                    gix_glob::wildmatch(
                        pattern.as_bstr(),
                        url.as_ref(),
                        gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
                    )
                }) {
                    continue;
                }
                (id, load_files(config, id, depth, options, state)?)
            }
        };
        let mut insert_after = Some(id);
        for (mut file, children) in files {
            insert_includes(&mut file, children, depth + 1, urls, options, state)?;
            insert_after = config
                .append_or_insert(file, insert_after)
                .or_raise(|| message("Could not append included configuration"))?;
        }
    }
    Ok(())
}

fn gather_paths(section: &file::SectionData, backing: &[u8]) -> Vec<crate::Path> {
    section
        .body
        .values_in(backing, "path")
        .into_iter()
        .map(crate::Path::from)
        .collect()
}

fn include_condition_match(
    condition: &BStr,
    target_config_path: Option<&Path>,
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

    if let Some(relative_pattern_path) = pattern_path.strip_prefix(b"./") {
        if !err_on_missing_config_path && target_config_path.is_none() {
            return Ok(false);
        }
        let parent_dir = target_config_path
            .ok_or_raise(|| {
                not_found("Include paths from environment variables must not be relative as no config file path exists as root")
            })?
            .parent()
            .expect("config path can never be /");
        let mut joined_path = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(parent_dir)?).into_owned();
        joined_path.push(b'/');
        joined_path.extend_from_slice(relative_pattern_path);
        pattern_path = joined_path;
    }

    // NOTE: this special handling of leading backslash is needed to do it like git does
    if pattern_path.iter().next() != Some(&(std::path::MAIN_SEPARATOR as u8))
        && !gix_path::from_bstr(pattern_path.clone())?.is_absolute()
    {
        pattern_path.insert_str(0, "**/");
    }
    if pattern_path.ends_with(b"/") {
        pattern_path.push_str("**");
    }

    let match_mode = gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL | wildmatch_mode;
    if gix_glob::wildmatch(pattern_path.as_bstr(), expanded_git_dir.as_ref(), match_mode) {
        return Ok(true);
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
    Ok(gix_glob::wildmatch(
        pattern_path.as_bstr(),
        absolute_git_dir.as_ref(),
        match_mode,
    ))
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
