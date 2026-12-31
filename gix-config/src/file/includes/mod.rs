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
    parse::{Event, Span},
};

impl File {
    /// Traverse all `include` and `includeIf` directives found in this instance and follow them, loading the
    /// referenced files from their location and adding their content right past the value that included them.
    /// A section is split when inserted sections are followed by more values in the including section.
    /// `gitdir` and `gitdir/i` conditions match the strictly resolved Git directory first, then its absolute spelling
    /// without resolving symlinks. Patterns starting with `./` use the real parent of the including config file as a
    /// literal prefix. A relative Git directory requires a working directory in
    /// [`conditional::Context`]. On Windows, drive-less rooted include paths use the current drive.
    /// `hasconfig:remote.*.url` looks ahead for URLs across the input sources and their includes.
    /// During that scan, files reached through conditional includes cannot declare remote URLs.
    /// `hostname:<glob>` matches the hostname provided by [`conditional::Context::hostname`] case-sensitively,
    /// even outside a repository.
    /// `options` controls path interpolation, condition matching, and include depth.
    ///
    /// # Limitations
    ///
    /// - Note that this method is _not idempotent_ and calling it multiple times will resolve includes multiple
    ///   times. It's recommended use is as part of a multi-step bootstrapping which needs fine-grained control,
    ///   and unless that's given one should prefer one of the other ways of initialization that resolve includes
    ///   at the right time.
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
    scanning_remote_urls: bool,
}

impl<'a> State<'a> {
    fn new(buf: &'a mut Vec<u8>, observe: &'a mut dyn FnMut(&Path)) -> Self {
        State {
            buf,
            observe,
            hostname: None,
            needs_remote_urls: false,
            scanning_remote_urls: false,
        }
    }
}

enum Include {
    Files {
        id: SectionId,
        conditional: bool,
        files: Vec<IncludedFile>,
    },
    HasConfig(SectionId, BString),
}

struct IncludedFile {
    value_end: usize,
    file: File,
    children: Vec<Include>,
}

fn resolve_includes(config: &mut File, options: init::Options<'_>, state: &mut State<'_>) -> Result {
    // Keep files separate until URLs are known so each include retains its position and trailing comments.
    let includes = collect_includes(config, 0, options, state)?;
    let mut urls = Vec::new();
    if state.needs_remote_urls {
        // Read deferred branches without reporting them as active includes.
        state.scanning_remote_urls = true;
        collect_remote_urls(config, &includes, 0, false, &mut urls, options, state)?;
        state.scanning_remote_urls = false;
    }
    insert_includes(config, includes, 0, &urls, options, state)
}

fn collect_remote_urls(
    config: &File,
    includes: &[Include],
    depth: u8,
    forbid_urls: bool,
    urls: &mut Vec<BString>,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result {
    let name = crate::parse::section::Name::from_str_unchecked("remote");
    if let Some(remotes) = config.section_lookup_tree.get(&name) {
        for id in remotes.by_subsection.values().flatten() {
            let remote = &config.sections[id];
            let mut values = remote.body.values_implicit_in(&config.backing, "url");
            if forbid_urls && values.next().is_some() {
                bail!(validation(format!(
                    "Conditional includes cannot define remote URLs while resolving hasconfig: {}",
                    remote
                        .meta
                        .path
                        .as_deref()
                        .map_or_else(|| "configuration".into(), |path| path.display().to_string())
                )));
            }
            urls.extend(values.flatten());
        }
    }
    for include in includes {
        let deferred;
        let (files, conditional) = match include {
            Include::Files { conditional, files, .. } => (files.as_slice(), *conditional),
            Include::HasConfig(id, _) => {
                deferred = load_files(config, *id, depth, options, state)?;
                (deferred.as_slice(), true)
            }
        };
        for IncludedFile { file, children, .. } in files {
            collect_remote_urls(
                file,
                children,
                depth + 1,
                forbid_urls || conditional,
                urls,
                options,
                state,
            )?;
        }
    }
    Ok(())
}

fn collect_includes(
    config: &File,
    depth: u8,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result<Vec<Include>> {
    if depth == options.includes.max_depth && !options.includes.err_on_max_depth_exceeded {
        return Ok(Vec::new());
    }

    let mut includes = Vec::new();
    for &id in &config.section_order {
        let section = &config.sections[&id];
        let header = &section.header;
        let name = header.name.as_bstr_in(&config.backing);
        let conditional = name.eq_ignore_ascii_case(b"includeIf");
        if conditional && let Some(condition) = &header.subsection_name {
            if section.body.num_values() == 0 {
                continue;
            }
            let condition = condition.value_in(&config.backing);
            if let Some(pattern) = condition.strip_prefix(b"hasconfig:remote.*.url:") {
                if !state.scanning_remote_urls {
                    state.needs_remote_urls = true;
                    includes.push(Include::HasConfig(id, pattern.into()));
                    continue;
                }
            } else if !include_condition_match(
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
        includes.push(Include::Files {
            id,
            conditional,
            files: load_files(config, id, depth, options, state)?,
        });
    }
    Ok(includes)
}

fn load_files(
    config: &File,
    id: SectionId,
    depth: u8,
    options: init::Options<'_>,
    state: &mut State<'_>,
) -> Result<Vec<IncludedFile>> {
    let section = &config.sections[&id];
    let meta = &section.meta;
    let mut files = Vec::new();
    for (value_end, path) in section.body.values_with_end_in(&config.backing, "path") {
        let path = crate::Path::from(path.ok_or_raise(|| validation("Missing value for include path"))?);
        let Some(config_path) = resolve_path(path, meta.path.as_deref(), options.includes)? else {
            continue;
        };
        if !state.scanning_remote_urls {
            (state.observe)(&config_path);
        }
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
        let file = File::from_bytes_no_includes(buf, config_meta, options)
            .or_raise(|| message("Could not parse included configuration file"))?;
        let children = collect_includes(&file, depth + 1, options, state)?;
        files.push(IncludedFile {
            value_end,
            file,
            children,
        });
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
            Include::Files { id, files, .. } => (id, files),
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
        let mut insertions = Vec::new();
        for IncludedFile {
            value_end,
            mut file,
            children,
        } in files
        {
            insert_includes(&mut file, children, depth + 1, urls, options, state)?;
            if !file.section_order.is_empty() || !file.frontmatter_events.is_empty() {
                insertions.push((value_end, file));
            }
        }
        if !insertions.is_empty() {
            insert_into_section(config, id, insertions.into_iter())?;
        }
    }
    Ok(())
}

fn insert_into_section(
    config: &mut File,
    mut id: SectionId,
    insertions: impl Iterator<Item = (usize, File)>,
) -> Result {
    let section = config.sections.get_mut(&id).expect("include section is present");
    let mut events = std::mem::take(&mut section.body.0).into_iter();
    let meta = OwnShared::clone(&section.meta);
    let mut consumed_events = 0;
    let result = (|| {
        for (value_end, included) in insertions {
            let anchor = id;
            if (!included.section_order.is_empty() || !included.has_unsectioned_keys())
                && let Some(split_at) = split_after_directive(events.as_slice(), value_end - consumed_events)
            {
                let section = config.sections.get_mut(&anchor).expect("include section is present");
                section.body.0.extend(events.by_ref().take(split_at));
                consumed_events += split_at;
                if included.section_order.is_empty() {
                    // Comments can stay in the body without manufacturing a continuation header.
                    if matches!(events.as_slice().first(), Some(Event::Newline(_))) {
                        section.body.0.extend(events.next());
                        consumed_events += 1;
                    }
                    insert_comments(config, anchor, included)?;
                    continue;
                }
                let continuation = file::SectionData {
                    header: section.header.clone(),
                    body: Default::default(),
                    meta: OwnShared::clone(&meta),
                    id: anchor,
                };
                id = config.insert_section_after(continuation, anchor);
                if let Some(postmatter) = config.frontmatter_post_section.remove(&anchor) {
                    config.frontmatter_post_section.insert(id, postmatter);
                }
            }
            config
                .append_or_insert(included, Some(anchor))
                .or_raise(|| message("Could not append included configuration"))?;
        }
        Ok(())
    })();
    config
        .sections
        .get_mut(&id)
        .expect("include section is present")
        .body
        .0
        .extend(events);
    result
}

fn insert_comments(config: &mut File, id: SectionId, included: File) -> Result {
    let nl = config.detect_newline_style_smallvec();
    let body = &mut config.sections.get_mut(&id).expect("include section is present").body.0;
    if !matches!(body.last(), Some(Event::Newline(_))) {
        body.push(Event::Newline(Span::append(&mut config.backing, &nl)?));
    }
    for event in included.frontmatter_events {
        body.push(event.copy_to_backing_in(&included.backing, &mut config.backing)?);
    }
    if !matches!(body.last(), Some(Event::Newline(_))) {
        body.push(Event::Newline(Span::append(&mut config.backing, &nl)?));
    }
    Ok(())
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
    let expanded_git_dir = gix_path::realpath::Options::default()
        .with_allow_missing_parents(allow_missing_git_dir_parents)
        .resolve_relative(git_dir, current_dir)
        .or_raise(|| message("Could not resolve the git directory to its real path"))?;
    let expanded_git_dir = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(expanded_git_dir)?);

    let mut pattern_path =
        match interpolate_path(condition_path.to_owned().into(), context, err_on_interpolation_failure)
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
        let process_cwd = (target_config_path.is_relative() && current_dir.is_none())
            .then(std::env::current_dir)
            .transpose()
            .or_error()?;
        let cwd = current_dir.or(process_cwd.as_deref());
        let resolve_config = || gix_path::realpath::Options::default().resolve_relative(target_config_path, cwd);
        let real_config_path = if cfg!(unix) {
            let canonical = cwd.map_or_else(
                || target_config_path.canonicalize(),
                |cwd| cwd.join(target_config_path).canonicalize(),
            );
            match canonical {
                Err(err) if err.kind() == ErrorKind::NotFound => resolve_config(),
                path => path.or_error(),
            }
        } else {
            resolve_config()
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
    // Git checks the trailing slash after adding the implicit `**/` or expanding `./`.
    if pattern_path.ends_with(b"/") || (pattern_path.is_empty() && !literal_prefix.is_empty()) {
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
            let cwd = current_dir.ok_or_raise(|| {
                validation("An absolute current directory must be provided for a relative git directory")
            })?;
            gix_path::into_bstr(cwd.join(git_dir))?
        },
    );
    Ok(matches(absolute_git_dir.as_ref()).unwrap_or(false))
}

fn interpolate_path(
    path: crate::Path,
    context: crate::path::interpolate::Context<'_>,
    strict: bool,
) -> Result<Option<PathBuf>> {
    // Git treats an explicit empty path or pattern as relative, not as a failed interpolation.
    if path.is_empty() {
        return Ok(Some(PathBuf::new()));
    }
    match path.interpolate(context) {
        Ok(path) => Ok(Some(path)),
        Err(err) if strict || err.is_validation() => Err(err),
        Err(_) => Ok(None),
    }
}

fn resolve_path(
    path: crate::Path,
    target_config_path: Option<&Path>,
    includes::Options {
        interpolate: context,
        conditional,
        err_on_interpolation_failure,
        err_on_missing_config_path,
        ..
    }: includes::Options<'_>,
) -> Result<Option<PathBuf>> {
    let Some(path) = interpolate_path(path, context, err_on_interpolation_failure)
        .or_raise(|| message("Could not interpolate include path"))?
    else {
        return Ok(None);
    };
    let path: PathBuf = if !path.has_root() {
        if !err_on_missing_config_path && target_config_path.is_none() {
            return Ok(None);
        }
        let parent = target_config_path
            .ok_or_raise(|| {
                not_found("Include paths from environment variables must not be relative as no config file path exists as root")
            })?
            .parent()
            .expect("path is a config file which naturally lives in a directory");
        if parent.is_relative()
            && let Some(cwd) = conditional.current_dir
        {
            cwd.join(parent).join(path)
        } else {
            parent.join(path)
        }
    } else {
        path
    };
    Ok(Some(path))
}

mod types;
pub use types::{Options, conditional};
