use gix_error::{ErrorExt, Message, Result, ResultExt, message};

use std::{
    borrow::Cow,
    io::{self, Read},
    path::{Path, PathBuf},
};

use crate::{
    BStr, BString, FullNameRef, PartialName, PartialNameRef, Reference, file,
    file::ReferenceExt,
    name::is_pseudo_ref,
    store_impl::{file::loose, packed},
};

/// ### Finding References - notes about precomposed unicode.
///
/// Generally, ref names and the target of symbolic refs are stored as-is if [`Self::precompose_unicode`] is `false`.
/// If `true`, refs are stored as precomposed unicode in `packed-refs`, but stored as is on disk as it is then assumed
/// to be indifferent, i.e. `"a\u{308}"` is the same as `"ä"`.
///
/// This also means that when refs are packed for transmission to another machine, both their names and the target of
/// symbolic references need to be precomposed.
///
/// Namespaces are left as is as they never get past the particular repository that uses them.
impl file::Store {
    /// Find a single reference by the given `path` which is required to be a valid reference name.
    ///
    /// Returns `Ok(None)` if no such ref exists.
    ///
    /// ### Note
    ///
    /// * The lookup algorithm follows the one in [the git documentation][git-lookup-docs].
    /// * The packed buffer is checked for modifications each time the method is called. See [`file::Store::try_find_packed()`]
    ///   for a version with more control.
    ///
    /// [git-lookup-docs]: https://github.com/git/git/blob/5d5b1473453400224ebb126bf3947e0a3276bdf5/Documentation/revisions.txt#L34-L46
    pub fn try_find<'a, Name, E>(&self, partial: Name) -> Result<Option<Reference>>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        let packed = self.assure_packed_refs_uptodate()?;
        self.find_one_with_verified_input(
            partial
                .try_into()
                .or_raise(|| message("The ref name or path is not a valid ref name"))?,
            packed.as_ref().map(|b| &***b),
        )
    }

    /// Like [`file::Store::try_find()`], returning `None` for a non-existing reference.
    ///
    /// Find only loose references, that is references that aren't in the packed-refs buffer.
    /// All symbolic references are loose references.
    /// `HEAD` is always a loose reference.
    pub fn try_find_loose<'a, Name, E>(&self, partial: Name) -> Result<Option<loose::Reference>>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        self.find_one_with_verified_input(
            partial
                .try_into()
                .or_raise(|| message("The ref name or path is not a valid ref name"))?,
            None,
        )
        .map(|r| r.map(Into::into))
    }

    /// Similar to [`file::Store::find()`], but allows to pass a snapshotted packed buffer instead.
    pub fn try_find_packed<'a, Name, E>(
        &self,
        partial: Name,
        packed: Option<&packed::Buffer>,
    ) -> Result<Option<Reference>>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        self.find_one_with_verified_input(
            partial
                .try_into()
                .or_raise(|| message("The ref name or path is not a valid ref name"))?,
            packed,
        )
    }

    /// Find a reference whose symbolic targets can be resolved, skipping dangling or cyclic DWIM candidates.
    ///
    /// Return `None` if no reference exists. If candidates exist but none resolve, return the first resolution
    /// error, including [`NotFound`] for a missing symbolic referent. Validation and lookup failures also remain errors.
    /// The returned reference retains its original name and target. Object existence is not checked.
    pub fn try_find_resolved<'a, Name, E>(&self, partial: Name) -> Result<Option<Reference>>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        let packed = self.assure_packed_refs_uptodate()?;
        let packed = packed.as_ref().map(|b| &***b);
        let partial = partial
            .try_into()
            .or_raise(|| message("The ref name or path is not a valid ref name"))?;
        let mut resolution_error = None;
        let found = self.find_one_with_verified_input_filtered(partial, packed, |r| {
            match r.clone().follow_to_object_packed(self, packed) {
                Ok(_) => true,
                Err(err) => {
                    resolution_error.get_or_insert(err);
                    false
                }
            }
        })?;
        match found {
            Some(reference) => Ok(Some(reference)),
            None => resolution_error.map_or(Ok(None), Err),
        }
    }

    /// Like [`Self::try_find_resolved()`], but return [`NotFound`] if no reference exists.
    pub fn find_resolved<'a, Name, E>(&self, partial: Name) -> Result<Reference>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        let partial = partial
            .try_into()
            .or_raise(|| message("The ref name or path is not a valid ref name"))?;
        self.try_find_resolved::<_, std::convert::Infallible>(partial)?
            .ok_or_else(|| {
                NotFound {
                    name: partial.as_bstr().to_owned(),
                }
                .raise()
            })
    }

    pub(crate) fn find_one_with_verified_input(
        &self,
        partial_name: &PartialNameRef,
        packed: Option<&packed::Buffer>,
    ) -> Result<Option<Reference>> {
        self.find_one_with_verified_input_filtered(partial_name, packed, |_| true)
    }

    fn find_one_with_verified_input_filtered(
        &self,
        partial_name: &PartialNameRef,
        packed: Option<&packed::Buffer>,
        mut accept: impl FnMut(&Reference) -> bool,
    ) -> Result<Option<Reference>> {
        let mut buf = BString::default();
        let mut precomposed_partial_name_storage = packed
            .filter(|_| self.precompose_unicode)
            .and_then(|_| {
                use gix_object::bstr::ByteSlice;
                let precomposed = partial_name.0.to_str().ok()?;
                let precomposed = gix_utils::str::precompose_path(Path::new(precomposed).into());
                match precomposed {
                    Cow::Owned(precomposed) => {
                        Some(gix_path::into_bstr(precomposed).map(|name| PartialName(name.into_owned())))
                    }
                    Cow::Borrowed(_) => None,
                }
            })
            .transpose()?;
        let precomposed_partial_name = precomposed_partial_name_storage
            .as_ref()
            .map(std::convert::AsRef::as_ref);
        for consider_pseudo_ref in [true, false] {
            if !consider_pseudo_ref && !is_pseudo_ref(partial_name.as_bstr()) {
                break;
            }
            'try_directories: for inbetween in &["", "tags", "heads", "remotes"] {
                match self.find_inner(
                    inbetween,
                    partial_name,
                    precomposed_partial_name,
                    packed,
                    &mut buf,
                    consider_pseudo_ref,
                ) {
                    Ok(Some(r)) if accept(&r) => return Ok(Some(r)),
                    Ok(Some(_)) => continue,
                    Ok(None) => {
                        if consider_pseudo_ref && is_pseudo_ref(partial_name.as_bstr()) {
                            break 'try_directories;
                        }
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        if partial_name.as_bstr() != "HEAD" {
            if let Some(mut precomposed) = precomposed_partial_name_storage {
                precomposed = precomposed.join("HEAD".into()).expect("HEAD is valid name");
                precomposed_partial_name_storage = Some(precomposed);
            }
            self.find_inner(
                "remotes",
                partial_name
                    .to_owned()
                    .join("HEAD".into())
                    .expect("HEAD is valid name")
                    .as_ref(),
                precomposed_partial_name_storage
                    .as_ref()
                    .map(std::convert::AsRef::as_ref),
                None,
                &mut buf,
                true, /* consider-pseudo-ref */
            )
            .map(|r| r.filter(|r| accept(r)))
        } else {
            Ok(None)
        }
    }

    /// Resolve and read a candidate. Read failures include [metadata](gix_error::Error::metadata()) `path` (native path),
    /// the file that failed.
    fn find_inner(
        &self,
        inbetween: &str,
        partial_name: &PartialNameRef,
        precomposed_partial_name: Option<&PartialNameRef>,
        packed: Option<&packed::Buffer>,
        path_buf: &mut BString,
        consider_pseudo_ref: bool,
    ) -> Result<Option<Reference>> {
        let full_name = precomposed_partial_name
            .unwrap_or(partial_name)
            .construct_full_name_ref(inbetween, path_buf, consider_pseudo_ref);
        // Canonicalization can turn a Kelvin sign into the ASCII name of a pseudo-ref.
        let restore_spelling = precomposed_partial_name.is_some()
            && !matches!(
                full_name.category(),
                Some(
                    crate::Category::PseudoRef
                        | crate::Category::MainPseudoRef
                        | crate::Category::LinkedPseudoRef { .. }
                )
            );
        let content_buf = match self.ref_contents(full_name) {
            Ok(content_buf) => content_buf,
            Err(err) if err.kind() == io::ErrorKind::NotADirectory => return Ok(None),
            Err(err)
                if cfg!(windows)
                    && err.kind() == io::ErrorKind::InvalidInput
                    && std::str::from_utf8(full_name.as_bstr()).is_err() =>
            {
                // The byte name can exist in packed-refs even when it cannot name a loose file.
                None
            }
            Err(err) => {
                return Err(err.and_raise(read_reference_error(self.reference_path(full_name)?)));
            }
        };

        match content_buf {
            None => {
                if let Some(packed) = packed
                    && let Some(full_name) = packed::find::transform_full_name_for_lookup(full_name)
                {
                    let full_name_backing;
                    let full_name = match &self.namespace {
                        Some(namespace) => {
                            full_name_backing = namespace.to_owned().into_namespaced_name(full_name);
                            full_name_backing.as_ref()
                        }
                        None => full_name,
                    };
                    if let Some(packed_ref) = packed.try_find_full_name(full_name)? {
                        let mut res: Reference = packed_ref.into();
                        if let Some(namespace) = &self.namespace {
                            res.strip_namespace(namespace);
                        }
                        if restore_spelling {
                            let original =
                                partial_name.construct_full_name_ref(inbetween, path_buf, consider_pseudo_ref);
                            res.name = packed::find::transform_full_name_for_lookup(original)
                                .expect("precomposition does not change the reference category")
                                .to_owned();
                        }
                        return Ok(Some(res));
                    }
                }
                Ok(None)
            }
            Some(content) => {
                let full_name = if restore_spelling {
                    partial_name.construct_full_name_ref(inbetween, path_buf, consider_pseudo_ref)
                } else {
                    full_name
                };
                let relative_path = full_name.to_path()?;
                Ok(Some(
                    loose::Reference::try_from_path(full_name.to_owned(), &content, self.object_hash)
                        .map(Into::into)
                        .map(|mut r: Reference| {
                            if let Some(namespace) = &self.namespace {
                                r.strip_namespace(namespace);
                            }
                            r
                        })
                        .or_raise(|| ReferenceDecode {
                            relative_path: relative_path.to_owned(),
                        })?,
                ))
            }
        }
    }
}

impl file::Store {
    pub(crate) fn to_base_dir_and_relative_name<'a>(
        &self,
        name: &'a FullNameRef,
        is_reflog: bool,
    ) -> Result<(Cow<'_, Path>, &'a FullNameRef)> {
        let commondir = self.common_dir_resolved();
        let linked_git_dir = |worktree_name: &BStr| -> Result<PathBuf> {
            Ok(commondir.join("worktrees").join(gix_path::from_bstr(worktree_name)?))
        };
        name.category_and_short_name().map_or_else(
            || Ok((commondir.into(), name)),
            |(c, sn)| {
                use crate::Category::*;
                let sn = FullNameRef::new_unchecked(sn);
                Ok(match c {
                    LinkedPseudoRef { name: worktree_name } => {
                        if is_reflog {
                            (linked_git_dir(worktree_name)?.into(), sn)
                        } else {
                            (commondir.into(), name)
                        }
                    }
                    Tag | LocalBranch | RemoteBranch | Note => (commondir.into(), name),
                    MainRef | MainPseudoRef => (commondir.into(), sn),
                    LinkedRef { name: worktree_name } => {
                        if sn.category().is_some_and(|cat| cat.is_worktree_private()) {
                            if is_reflog {
                                (linked_git_dir(worktree_name)?.into(), sn)
                            } else {
                                (commondir.into(), name)
                            }
                        } else {
                            (commondir.into(), sn)
                        }
                    }
                    PseudoRef | Bisect | Rewritten | WorktreePrivate => (self.git_dir.as_path().into(), name),
                })
            },
        )
    }

    /// Implements the logic required to transform a fully qualified refname into a filesystem path
    pub(crate) fn reference_path_with_base<'b>(&self, name: &'b FullNameRef) -> Result<(Cow<'_, Path>, Cow<'b, Path>)> {
        let (base, name) = self.to_base_dir_and_relative_name(name, false)?;
        Ok((
            base,
            match &self.namespace {
                None => gix_path::to_native_path_on_windows(name.as_bstr()),
                Some(namespace) => {
                    gix_path::to_native_path_on_windows(namespace.to_owned().into_namespaced_name(name).into_inner())
                }
            }?,
        ))
    }

    /// Implements the logic required to transform a fully qualified refname into a filesystem path
    pub(crate) fn reference_path(&self, name: &FullNameRef) -> Result<PathBuf> {
        let (base, relative_path) = self.reference_path_with_base(name)?;
        Ok(base.join(relative_path))
    }

    /// If `prohibit_windows_device_names` is set, check that `name` does not
    /// contain a path component that matches a reserved Windows device name.
    pub(crate) fn check_windows_device_name(&self, name: &FullNameRef) -> io::Result<()> {
        if !self.prohibit_windows_device_names {
            return Ok(());
        }
        let (_, relative_path) = self
            .reference_path_with_base(name)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        if relative_path
            .components()
            .filter_map(|c| gix_path::try_os_str_into_bstr(c.as_os_str().into()).ok())
            .any(|c| gix_validate::path::component_is_windows_device(c.as_ref()))
        {
            Err(std::io::Error::other(format!(
                "Illegal use of reserved Windows device name in \"{}\"",
                name.as_bstr()
            )))
        } else {
            Ok(())
        }
    }

    /// Read the file contents with a verified full reference path and return it in the given vector if possible.
    pub(crate) fn ref_contents(&self, name: &FullNameRef) -> io::Result<Option<Vec<u8>>> {
        self.check_windows_device_name(name)?;
        let (base, relative_path) = self
            .reference_path_with_base(name)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        let ref_path = base.join(&relative_path);
        if let Some(contents) = symbolic_link_ref_contents(&ref_path) {
            return Ok(Some(contents));
        }
        match std::fs::File::open(&ref_path) {
            Ok(mut file) => {
                let mut buf = Vec::with_capacity(128);
                if let Err(err) = file.read_to_end(&mut buf) {
                    return if ref_path.is_dir() { Ok(None) } else { Err(err) };
                }
                Ok(buf.into())
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                #[cfg(windows)]
                if path_has_file_prefix(base.as_ref(), relative_path.as_ref()) {
                    return Err(io::Error::new(io::ErrorKind::NotADirectory, err));
                }
                Ok(None)
            }
            #[cfg(windows)]
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                if path_has_file_prefix(base.as_ref(), relative_path.as_ref()) {
                    Err(io::Error::new(io::ErrorKind::NotADirectory, err))
                } else {
                    Ok(None)
                }
            }
            Err(err) => Err(err),
        }
    }
}

/// Normalized ref-name links encode symbolic refs; other links expose their file contents.
pub(super) fn symbolic_link_ref_contents(path: &Path) -> Option<Vec<u8>> {
    let target = std::fs::read_link(path).ok()?;
    let target = gix_path::into_bstr(&target).ok()?;
    if !target.starts_with(b"refs/") || gix_validate::reference::name(target.as_ref()).is_err() {
        return None;
    }
    let mut contents = b"ref: ".to_vec();
    contents.extend_from_slice(target.as_ref());
    Some(contents)
}

#[cfg(windows)]
fn path_has_file_prefix(base: &Path, relative_path: &Path) -> bool {
    let mut path = base.to_owned();
    let mut components = relative_path.components().peekable();
    while let Some(component) = components.next() {
        if components.peek().is_none() {
            break;
        }
        path.push(component.as_os_str());
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => return true,
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => {}
        }
    }
    false
}

impl file::Store {
    /// Similar to [`file::Store::try_find()`] but a non-existing ref is treated as error.
    pub fn find<'a, Name, E>(&self, partial: Name) -> Result<Reference>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        let packed = self.assure_packed_refs_uptodate()?;
        self.find_existing_inner(partial, packed.as_ref().map(|b| &***b))
    }

    /// Similar to [`file::Store::find()`], but supports a stable packed buffer.
    pub fn find_packed<'a, Name, E>(&self, partial: Name, packed: Option<&packed::Buffer>) -> Result<Reference>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        self.find_existing_inner(partial, packed)
    }

    /// Similar to [`file::Store::find()`] won't handle packed-refs.
    pub fn find_loose<'a, Name, E>(&self, partial: Name) -> Result<loose::Reference>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        self.find_existing_inner(partial, None).map(Into::into)
    }

    /// Similar to [`file::Store::find()`] but a non-existing ref is treated as error.
    pub(crate) fn find_existing_inner<'a, Name, E>(
        &self,
        partial: Name,
        packed: Option<&packed::Buffer>,
    ) -> Result<Reference>
    where
        Name: TryInto<&'a PartialNameRef, Error = E>,
        std::result::Result<&'a PartialNameRef, E>: ResultExt<Success = &'a PartialNameRef>,
    {
        let path = partial
            .try_into()
            .or_raise(|| message("The ref name or path is not a valid ref name"))?;
        match self.find_one_with_verified_input(path, packed) {
            Ok(Some(r)) => Ok(r),
            Ok(None) => Err(NotFound {
                name: path.as_bstr().to_owned(),
            }
            .raise()),
            Err(err) => Err(err),
        }
    }
}

/// The raised error's [metadata](gix_error::Error::metadata()) `path` (native path) identifies the reference file that
/// could not be read.
pub(super) fn read_reference_error(path: impl Into<PathBuf>) -> Message {
    Message::new("Could not read reference").with("path", path.into())
}

/// A reference lookup found no matching name, including a missing symbolic referent.
#[derive(Debug)]
pub struct NotFound {
    /// The name whose lookup failed. It may have been discovered while following symbolic references.
    pub name: BString,
}

impl std::fmt::Display for NotFound {
    #[allow(clippy::unnecessary_debug_formatting)]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The ref partially named {:?} could not be found", self.name)
    }
}

impl std::error::Error for NotFound {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(const { &gix_error::ClassificationMarker::NOT_FOUND })
    }
}

/// A loose reference was found at this path, but its contents could not be decoded.
/// The decoding error is retained as a cause in the exception.
#[derive(Debug)]
pub struct ReferenceDecode {
    /// The resolved reference path, relative to the Git directory.
    pub relative_path: PathBuf,
}

impl std::fmt::Display for ReferenceDecode {
    #[allow(clippy::unnecessary_debug_formatting)]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The reference at {:?} could not be decoded", self.relative_path)
    }
}

impl std::error::Error for ReferenceDecode {}
