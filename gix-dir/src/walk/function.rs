use gix_error::{Result, validation};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{ErrorExt, OptionExt, ResultExt, bail, cancelled, message};
use gix_fs::symlink::Junctions;
use gix_path::Canonical;

use crate::{
    EntryRef, entry,
    walk::{Action, Context, Delegate, IgnoredDirectories, Options, Outcome, classify, readdir},
};

/// A function to perform a git-style, unsorted, directory walk.
///
/// * `worktree_root` - the top-most root of the worktree, which must be a prefix to `root`.
///     - If [`Options::precompose_unicode`] is enabled, this path must be precomposed.
///     - The starting point of the traversal (traversal root) is calculated from by doing `worktree_root + pathspec.common_prefix()`.
///     - A skipped traversal root or its ignored ancestor is considered for emission as a single entry.
///     - If [`Options::precompose_unicode`] is enabled, all involved paths must be precomposed.
///     - Must be contained in `worktree_root`.
/// * `ctx` - everything needed to classify the paths seen during the traversal.
/// * `options` - controls traversal, classification and which entries to emit.
/// * `delegate` - an implementation of [`Delegate`] to control details of the traversal and receive its results.
///
/// Returns `(outcome, traversal_root)`, with the `traversal_root` actually being used for the traversal,
/// useful to transform the paths returned for the user. It starts with `worktree_root`, but it can resolve
/// outside of it when [`Options::junctions`] allows following junctions.
/// A pathspec-derived root that crosses a symlink returns an empty walk with `worktree_root` as the root.
///
/// Directory-open and iteration errors abort walks configured with [`Options::for_deletion`].
/// Other walks pass listing and entry classification failures to [`Delegate::visit_error`]. If it continues,
/// the walk retains entries already seen and counts the skipped failure in [`Outcome::read_dir_errors`].
/// An unreadable directory and its ancestors won't be collapsed, even if no entries could be read.
/// These errors carry the native entry or directory as `path` metadata, including when a deletion walk
/// returns the error directly without calling the delegate.
///
/// Deletion walks require absolute paths for `worktree_root`, [`Context::git_dir_realpath`],
/// [`Context::current_dir`] and any [`Context::explicit_traversal_root`]. A relative worktree is
/// rejected before any filesystem access. Ordinary walks still accept a relative worktree.
/// Deletion walks resolve the worktree and starting path for protection checks, then extend that
/// resolved path using the on-disk names of discovered entries.
///
/// Traversal-root normalization failures attach the requested root as `path` metadata. A failed symlink
/// check, rejected symlink, or encoding failure attaches the native path through the offending component,
/// which can be shorter than the requested root. Canonicalization failures during a deletion walk attach
/// the native path being resolved.
///
/// ### Performance Notes
///
/// Parallel traversal is abandoned as it's not worth managing a thread-pool over this, also given that
/// traversal is rare in typical Git usage.
///
/// Thus the decision was made to start out with something akin to the Git implementation, get all tests and
/// baseline comparison to pass, and see if an iterator with just `filter_entry` would be capable of dealing with
/// it. Note that `filter_entry` is the only just-in-time traversal control that `walkdir` offers, even though
/// one could consider switching to `jwalk` and just use its single-threaded implementation if a unified interface
/// is necessary to make this work - `jwalk` has a more powerful API for this to work.
///
/// If that was the case, we are talking about 0.5s for single-threaded traversal (without doing any extra work)
/// or 0.25s for optimal multi-threaded performance, all in the WebKit directory with 388k items to traverse.
/// Thus, the speedup could easily be 2x or more and thus worth investigating in due time.
pub fn walk(
    worktree_root: &Path,
    ctx: Context<'_>,
    options: Options<'_>,
    delegate: &mut dyn Delegate,
) -> Result<(Outcome, PathBuf)> {
    let roots = options
        .for_deletion
        .map(|_| DeletionRoots::new(worktree_root, ctx.git_dir_realpath))
        .transpose()?;
    walk_inner(worktree_root, ctx, options, delegate, roots.as_ref())
}

/// Canonical worktree and Git directory paths for one deletion walk.
///
/// Deletion walks must recognize protected directories even when reached through a different path
/// spelling. Callers preparing additional protected paths can reuse these roots in [`Self::walk()`]
/// so both steps compare paths against the same roots without canonicalizing them twice.
/// Ordinary walks don't need these protection checks and skip the extra filesystem lookups.
pub struct DeletionRoots<'a> {
    worktree_root: &'a Path,
    git_dir_realpath: &'a Path,
    worktree: Canonical,
    git_dir: Option<Canonical>,
}

impl<'a> DeletionRoots<'a> {
    /// Resolve the absolute `worktree_root` and `git_dir_realpath` for deletion protection.
    /// A relative worktree is rejected before any filesystem access. The Git directory may be missing.
    pub fn new(worktree_root: &'a Path, git_dir_realpath: &'a Path) -> Result<Self> {
        Ok(Self {
            worktree_root,
            git_dir_realpath,
            worktree: gix_path::canonicalize(worktree_root)
                .or_raise(|| message("Could not resolve the worktree").with("path", worktree_root))?,
            git_dir: optional_canonical(git_dir_realpath, "Could not resolve the Git directory")?,
        })
    }

    /// The physical worktree used for traversal and removal.
    pub fn worktree(&self) -> &Canonical {
        &self.worktree
    }

    /// The physical Git directory, if it exists.
    pub fn git_dir(&self) -> Option<&Canonical> {
        self.git_dir.as_ref()
    }

    /// The Git-style path for [`Context::git_dir_realpath`], distinct from the physical spelling.
    pub fn git_dir_realpath(&self) -> &Path {
        self.git_dir_realpath
    }

    /// Like [`crate::walk()`] with `ctx`, deletion `options` and `delegate`, reusing this scan's roots.
    /// The Git directory must match the one used for preparation. Keep both roots stable during the scan.
    pub fn walk(
        &self,
        ctx: Context<'_>,
        options: Options<'_>,
        delegate: &mut dyn Delegate,
    ) -> Result<(Outcome, PathBuf)> {
        if options.for_deletion.is_none() || ctx.git_dir_realpath != self.git_dir_realpath {
            bail!(validation("Expected a deletion walk with the prepared Git directory"));
        }
        walk_inner(self.worktree_root, ctx, options, delegate, Some(self))
    }
}

fn optional_canonical(path: &Path, context: &'static str) -> Result<Option<Canonical>> {
    match gix_path::canonicalize(path) {
        Ok(path) => Ok(Some(path)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.and_raise(message(context).with("path", path))),
    }
}

fn walk_inner(
    worktree_root: &Path,
    ctx: Context<'_>,
    options: Options<'_>,
    delegate: &mut dyn Delegate,
    roots: Option<&DeletionRoots<'_>>,
) -> Result<(Outcome, PathBuf)> {
    let cwd;
    let protected_current_dir = match roots {
        Some(roots) if ctx.current_dir == worktree_root => Some(roots.worktree()),
        Some(roots) => {
            cwd = optional_canonical(ctx.current_dir, "Could not resolve the current directory")?;
            cwd.as_ref().filter(|cwd| cwd.starts_with(roots.worktree()))
        }
        None => None,
    };
    let root = match ctx.explicit_traversal_root {
        Some(root) => root.to_owned(),
        None => match ctx.pathspec.longest_common_directory()?.and_then(|candidate| {
            let candidate = worktree_root.join(candidate);
            candidate.is_dir().then_some(candidate)
        }) {
            Some(root) => root,
            None => worktree_root.to_owned(),
        },
    };
    let Some((current, worktree_root_relative)) = validate_traversal_root(
        worktree_root,
        &root,
        options.junctions,
        ctx.explicit_traversal_root.is_none(),
    )?
    else {
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        return Ok((Outcome::default(), worktree_root.to_owned()));
    };
    let _span = gix_trace::coarse!("walk", root = ?root, worktree_root = ?worktree_root, options = ?options);

    let mut ctx = classify::Context {
        walk: ctx,
        resolved_worktree_root: roots.map(DeletionRoots::worktree),
        protected_git_dir: roots.and_then(|roots| roots.git_dir().filter(|dir| dir.starts_with(roots.worktree()))),
        protected_current_dir,
    };
    let mut out = Outcome::default();
    let mut buf = BString::default();
    let (mut root_info, worktree_root_is_repository, mut classified_path) = classify::root(
        worktree_root,
        &mut buf,
        worktree_root_relative.as_ref(),
        options,
        &mut ctx,
        delegate,
    )?;

    let can_recurse = can_recurse(
        buf.as_bstr(),
        buf.is_empty().then_some(worktree_root),
        &mut root_info,
        options,
        worktree_root_is_repository && (options.for_deletion.is_none() || buf.is_empty()),
        delegate,
    );
    if !can_recurse {
        if buf.is_empty() && !worktree_root.is_dir() {
            bail!(
                "Worktree root at \"{}\" is not a directory".validation(),
                root.display()
            );
        }
        if options.precompose_unicode {
            buf = gix_path::into_bstr(gix_utils::str::precompose_path(gix_path::from_bstr(buf)?))?.into_owned();
        }
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        if let Some(root_info) = readdir::inspect_opaque_directory(
            &mut classified_path,
            &mut buf,
            root_info,
            options,
            &mut ctx,
            &mut out,
            delegate,
        )? {
            let _ = emit_entry(
                Cow::Borrowed(buf.as_bstr()),
                root_info,
                None,
                options,
                &mut out,
                delegate,
            )?;
        }
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        return Ok((out, root.to_owned()));
    }

    let mut current = if options.for_deletion.is_some() {
        classified_path
    } else {
        current
    };
    let mut state = readdir::State::default();
    let may_collapse = root != worktree_root && !root_info.is_current_dir;
    let (action, _) = readdir::recursive(
        may_collapse,
        &mut current,
        &mut buf,
        root_info,
        &mut ctx,
        options,
        delegate,
        &mut out,
        &mut state,
    )?;
    if action.is_continue() {
        state.emit_remaining(may_collapse, options, &mut out, delegate)?;
    }
    if delegate.should_interrupt() {
        bail!(cancelled("Interrupted"));
    }
    gix_trace::debug!(statistics = ?out);
    Ok((out, root.to_owned()))
}

/// Note that we only check symlinks on the way from `worktree_root` to `root`,
/// so `worktree_root` may go through a symlink.
/// Returns the traversal root and its normalized worktree-relative path.
/// `inferred` means the walk chose `root` instead of receiving an explicit traversal root.
/// If `root` crosses a symlink, returns `None` when `inferred` is true and an error otherwise.
fn validate_traversal_root<'root>(
    worktree_root: &Path,
    root: &'root Path,
    junctions: Junctions,
    inferred: bool,
) -> Result<Option<(PathBuf, Cow<'root, Path>)>> {
    let mut current = worktree_root.to_owned();
    let worktree_relative = root
        .strip_prefix(worktree_root)
        .ok()
        .ok_or_raise(|| validation("Traversal root must be within the worktree").with("path", root))?;
    let worktree_relative = gix_path::normalize(worktree_relative.into(), Path::new(""))
        .ok_or_raise(|| validation("Traversal root could not be normalized within the worktree").with("path", root))?;

    for component in worktree_relative.components() {
        current.push(component);
        let is_symlink = junctions
            .is_symlink(&current)
            .or_raise(|| message("Could not obtain symlink metadata").with("path", current.as_path()))?;
        if is_symlink {
            if inferred {
                return Ok(None);
            }
            bail!(validation("A symlink was found in the traversal root").with("path", current.as_path()));
        }
    }
    Ok(Some((current, worktree_relative)))
}

pub(super) fn can_recurse(
    rela_path: &BStr,
    worktree_root: Option<&Path>,
    info: &mut classify::Outcome,
    options: Options<'_>,
    worktree_root_is_repository: bool,
    delegate: &mut dyn Delegate,
) -> bool {
    if options.for_deletion.is_some() && info.status.is_pruned() {
        return false;
    }
    let mut recursion_info = *info;
    if recursion_info.disk_kind == Some(entry::Kind::Symlink) && worktree_root.is_some_and(Path::is_dir) {
        recursion_info.disk_kind = Some(entry::Kind::Directory);
    }
    if !recursion_info.disk_kind.is_some_and(|kind| kind.is_dir()) {
        return false;
    }
    let default = recursion_info.can_recurse(worktree_root_is_repository);
    let recurse = delegate.can_recurse(
        EntryRef::from_outcome(Cow::Borrowed(rela_path), recursion_info),
        default,
    );
    if options.for_deletion.is_none() {
        return recurse
            && (options.ignored_directories != IgnoredDirectories::Opaque
                || !matches!(info.status, entry::Status::Ignored(_)));
    }
    if default && !recurse {
        info.status = entry::Status::Pruned;
    }
    default && recurse
}

/// Possibly emit an entry to `for_each` in case the provided information makes that possible.
pub(super) fn emit_entry(
    rela_path: Cow<'_, BStr>,
    info: classify::Outcome,
    dir_status: Option<entry::Status>,
    Options {
        emit_pruned,
        emit_tracked,
        emit_ignored,
        emit_empty_directories,
        ..
    }: Options<'_>,
    out: &mut Outcome,
    delegate: &mut dyn Delegate,
) -> Result<Action> {
    out.seen_entries += 1;

    if (!emit_empty_directories && info.property == Some(entry::Property::EmptyDirectory)
        || !emit_tracked && info.status == entry::Status::Tracked)
        || emit_ignored.is_none() && matches!(info.status, entry::Status::Ignored(_))
        || !emit_pruned
            && (info.status.is_pruned() || info.pathspec_match.is_none_or(|m| m == entry::PathspecMatch::Excluded))
    {
        return Ok(std::ops::ControlFlow::Continue(()));
    }

    if delegate.should_interrupt() {
        bail!(cancelled("Interrupted"));
    }
    out.returned_entries += 1;
    Ok(delegate.emit(EntryRef::from_outcome(rela_path, info), dir_status))
}
