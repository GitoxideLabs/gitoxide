use gix_error::{Error, Result, ResultExt, message};

use gix_object::bstr::ByteSlice;
use gix_path::RelativePath;
use std::{
    borrow::Cow,
    cmp::Ordering,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
};

use crate::{
    BStr, BString, FullNameRef, Namespace, Reference,
    file::loose::{self, iter::SortedLoosePaths, reference::decode::DecodedTarget},
    store_impl::{file, packed},
};

/// An iterator stepping through sorted input of loose references and packed references, preferring loose refs over otherwise
/// equivalent packed references.
///
/// Packed iteration errors are yielded before the pending loose entry.
/// This iterator is `Send` and `Sync` only when `gix-parallel/parallel` is enabled.
pub struct LooseThenPacked<'p, 's> {
    /// Strip this prefix from reference names and matching symbolic target names after merging.
    namespace: Option<&'s Namespace>,
    /// A loose entry with a known name shadows the packed entry of the same name, even if it holds an error.
    loose: LooseRefs<'s>,
    /// Keep one packed record pending so earlier loose refs can be yielded without decoding it again.
    packed: Option<PackedRefs<'p>>,
}

/// A platform for creating iterators over the store's references.
#[must_use = "Iterators should be obtained from this platform"]
pub struct Platform<'s> {
    store: &'s file::Store,
}

impl LooseThenPacked<'_, '_> {
    /// Like [`Iterator::next()`], but reuse storage for the returned reference's name and symbolic target name.
    ///
    /// On success, the iterator clears `name_buf` and moves its allocation into the reference name.
    /// It calls `symbolic_target_buf` only after validating a symbolic target name and moves the returned
    /// buffer's allocation into that name. Recover either allocation with
    /// [`FullName::into_inner()`](crate::FullName::into_inner()).
    pub fn next_with_buffers(
        &mut self,
        name_buf: &mut Vec<u8>,
        symbolic_target_buf: impl FnOnce() -> Vec<u8>,
    ) -> Option<Result<Reference>> {
        let loose = self.loose.peek_name();
        if let Some(packed) = &mut self.packed
            && let Some(reference) = packed.next_before_loose(loose, name_buf)
        {
            return Some(reference.map(|reference| self.strip_namespace(reference)));
        }
        let _ = loose?;
        let reference = self.loose.next_with_buffers(name_buf, symbolic_target_buf);
        Some(reference.map(|reference| self.strip_namespace(reference)))
    }

    fn strip_namespace(&self, mut reference: Reference) -> Reference {
        if let Some(namespace) = self.namespace {
            reference.strip_namespace(namespace);
        }
        reference
    }
}

impl Iterator for LooseThenPacked<'_, '_> {
    type Item = Result<Reference>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_with_buffers(&mut Vec::new(), Vec::new)
    }
}

impl<'repo> Platform<'repo> {
    /// Return an iterator over all references, loose or packed, sorted by their name.
    ///
    /// An error loading the `packed-refs` snapshot is returned when creating the iterator. Errors encountered while
    /// iterating individual references are yielded as items.
    ///
    /// The iterator reads loose references before checking the `packed-refs` snapshot. This keeps references visible
    /// if they are packed and pruned during construction. It can still yield a reference deleted after it was read.
    pub fn all<'p>(&'p self) -> std::io::Result<LooseThenPacked<'p, 'repo>> {
        self.store.iter_all(PackedInput::OnDisk)
    }

    /// As [`iter(…)`](file::Store::iter()), but filters by `prefix`, i.e. "refs/heads/" or
    /// "refs/heads/feature-".
    ///
    /// Note that if a prefix isn't using a trailing `/`, like in `refs/heads/foo`, it will effectively
    /// start the traversal in the parent directory, e.g. `refs/heads/` and list everything inside that
    /// starts with `foo`, like `refs/heads/foo` and `refs/heads/foobar`.
    ///
    /// Prefixes are relative paths with slash-separated components.
    /// Like [`all()`](Self::all), this reads the matching loose references before checking the `packed-refs` snapshot
    /// and returns any error loading that snapshot when creating the iterator.
    pub fn prefixed<'p>(&'p self, prefix: &RelativePath) -> std::io::Result<LooseThenPacked<'p, 'repo>> {
        self.store.iter_prefixed(prefix, PackedInput::OnDisk)
    }

    /// Return an iterator over the pseudo references, like `HEAD` or `FETCH_HEAD`, or anything else suffixed with `HEAD`
    /// in the root of the `.git` directory, sorted by name.
    pub fn pseudo<'p>(&'p self) -> std::io::Result<LooseThenPacked<'p, 'repo>> {
        self.store.iter_pseudo()
    }
}

impl file::Store {
    /// Return a platform to obtain iterators over all references, or prefixed ones, loose or packed, sorted by name.
    ///
    /// This does not read references. Each call to [`Platform::all()`] or [`Platform::prefixed()`] takes its own loose
    /// and packed snapshots and returns any error loading the packed snapshot.
    ///
    /// Note that since packed-refs are storing refs as precomposed unicode if [`Self::precompose_unicode`] is true, for consistency
    /// we also return loose references as precomposed unicode.
    pub fn iter(&self) -> Result<Platform<'_>> {
        Ok(Platform { store: self })
    }

    /// Return an iterator over all references, loose or `packed`, sorted by their name.
    ///
    /// Errors are returned similarly to what would happen when loose and packed refs were iterated by themselves.
    pub fn iter_packed<'s, 'p>(
        &'s self,
        packed: Option<&'p packed::Buffer>,
    ) -> std::io::Result<LooseThenPacked<'p, 's>> {
        self.iter_all(PackedInput::Provided(packed))
    }

    /// As [`iter(…)`](file::Store::iter()), but filters by `prefix`, i.e. `refs/heads/` or
    /// `refs/heads/feature-`.
    /// Note that if a prefix isn't using a trailing `/`, like in `refs/heads/foo`, it will effectively
    /// start the traversal in the parent directory, e.g. `refs/heads/` and list everything inside that
    /// starts with `foo`, like `refs/heads/foo` and `refs/heads/foobar`.
    ///
    /// Prefixes are relative paths with slash-separated components.
    pub fn iter_prefixed_packed<'s, 'p>(
        &'s self,
        prefix: &RelativePath,
        packed: Option<&'p packed::Buffer>,
    ) -> std::io::Result<LooseThenPacked<'p, 's>> {
        self.iter_prefixed(prefix, PackedInput::Provided(packed))
    }

    /// Return an iterator over the pseudo references, like `HEAD` or `FETCH_HEAD`, or anything else suffixed with `HEAD`
    /// in the root of the `.git` directory, sorted by name.
    ///
    /// Errors are returned similarly to what would happen when loose refs were iterated by themselves.
    pub fn iter_pseudo<'p>(&'_ self) -> std::io::Result<LooseThenPacked<'p, '_>> {
        self.iter_from_info(
            IterInfo::Pseudo {
                base: self.git_dir(),
                precompose_unicode: self.precompose_unicode,
            },
            None,
            PackedInput::Provided(None),
        )
    }
}

impl file::Store {
    fn iter_all<'s, 'p>(&'s self, packed: PackedInput<'p>) -> std::io::Result<LooseThenPacked<'p, 's>> {
        match self.namespace.as_ref() {
            Some(namespace) => {
                let prefix = namespace
                    .to_path()
                    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
                self.iter_from_info(
                    IterInfo::PrefixAndBase {
                        base: self.git_dir(),
                        prefix,
                        precompose_unicode: self.precompose_unicode,
                    },
                    self.common_dir().map(|base| IterInfo::PrefixAndBase {
                        base,
                        prefix,
                        precompose_unicode: self.precompose_unicode,
                    }),
                    packed,
                )
            }
            None => self.iter_from_info(
                IterInfo::Base {
                    base: self.git_dir(),
                    precompose_unicode: self.precompose_unicode,
                },
                self.common_dir().map(|base| IterInfo::Base {
                    base,
                    precompose_unicode: self.precompose_unicode,
                }),
                packed,
            ),
        }
    }

    fn iter_prefixed<'s, 'p>(
        &'s self,
        prefix: &RelativePath,
        packed: PackedInput<'p>,
    ) -> std::io::Result<LooseThenPacked<'p, 's>> {
        let namespaced_prefix;
        let prefix = match &self.namespace {
            None => prefix,
            Some(namespace) => {
                namespaced_prefix = namespace.to_owned().into_namespaced_prefix(prefix);
                namespaced_prefix.as_bstr().try_into().map_err(std::io::Error::other)?
            }
        };
        let git_dir_info = IterInfo::from_prefix(self.git_dir(), prefix, self.precompose_unicode)?;
        let common_dir_info = self
            .common_dir()
            .map(|base| IterInfo::from_prefix(base, prefix, self.precompose_unicode))
            .transpose()?;
        self.iter_from_info(git_dir_info, common_dir_info, packed)
    }

    fn iter_from_info<'s, 'p>(
        &'s self,
        git_dir_info: IterInfo<'_>,
        common_dir_info: Option<IterInfo<'_>>,
        packed: PackedInput<'p>,
    ) -> std::io::Result<LooseThenPacked<'p, 's>> {
        let prefix = match packed {
            PackedInput::Provided(None) => None,
            _ => git_dir_info
                .prefix()
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?
                .map(Cow::into_owned),
        };
        let loose = LooseWalk {
            git_dir: self.git_dir(),
            common_dir: self.common_dir(),
            object_hash: self.object_hash,
            iter_git_dir: git_dir_info.into_iter(),
            iter_common_dir: common_dir_info.map(IterInfo::into_iter),
            buf: Vec::new(),
        };
        let (loose, packed) = match packed {
            PackedInput::Provided(packed) => (LooseRefs::Walk(Box::new(loose)), packed.map(PackedBuffer::Borrowed)),
            PackedInput::OnDisk => {
                let loose = LooseRefs::Snapshot(loose.into_snapshot());
                let packed = self.cached_packed_buffer().map_err(std::io::Error::other)?;
                (loose, packed.map(PackedBuffer::Snapshot))
            }
        };
        let packed = packed
            .map(|buffer| {
                let cursor = buffer
                    .buffer()
                    .iter_cursor(prefix.as_ref().map(|prefix| prefix.as_bstr()))
                    .map_err(std::io::Error::other)?;
                Ok::<_, std::io::Error>(PackedRefs {
                    source: buffer,
                    cursor,
                    prefix,
                    pending: None,
                })
            })
            .transpose()?;
        Ok(LooseThenPacked {
            namespace: self.namespace.as_ref(),
            loose,
            packed,
        })
    }
}

#[derive(Debug)]
pub(crate) enum IterInfo<'a> {
    Base {
        base: &'a Path,
        precompose_unicode: bool,
    },
    BaseAndIterRoot {
        base: &'a Path,
        iter_root: PathBuf,
        prefix: PathBuf,
        precompose_unicode: bool,
    },
    PrefixAndBase {
        base: &'a Path,
        prefix: &'a Path,
        precompose_unicode: bool,
    },
    ComputedIterationRoot {
        /// The root to iterate over
        iter_root: PathBuf,
        /// The top-level directory as boundary of all references, used to create their short-names after iteration.
        base: &'a Path,
        /// The original prefix.
        prefix: Cow<'a, BStr>,
        /// If `true`, we will convert decomposed into precomposed unicode.
        precompose_unicode: bool,
    },
    Pseudo {
        base: &'a Path,
        precompose_unicode: bool,
    },
}

impl<'a> IterInfo<'a> {
    fn prefix(&self) -> Result<Option<Cow<'_, BStr>>> {
        match self {
            IterInfo::Base { .. } => None,
            IterInfo::PrefixAndBase { prefix, .. } => Some(gix_path::into_bstr(*prefix)),
            IterInfo::BaseAndIterRoot { prefix, .. } => Some(gix_path::into_bstr(prefix.clone())),
            IterInfo::ComputedIterationRoot { prefix, .. } => Some(Ok(prefix.clone())),
            IterInfo::Pseudo { .. } => None,
        }
        .transpose()
    }

    fn into_iter(self) -> SortedLoosePaths {
        match self {
            IterInfo::Base {
                base,
                precompose_unicode,
            } => SortedLoosePaths::at(base.join("refs"), base, None, None, precompose_unicode),
            IterInfo::BaseAndIterRoot {
                base,
                iter_root,
                prefix: _,
                precompose_unicode,
            } => SortedLoosePaths::at(iter_root, base, None, None, precompose_unicode),
            IterInfo::PrefixAndBase {
                base,
                prefix,
                precompose_unicode,
            } => SortedLoosePaths::at(base.join(prefix), base, None, None, precompose_unicode),
            IterInfo::ComputedIterationRoot {
                iter_root,
                base,
                prefix,
                precompose_unicode,
            } => SortedLoosePaths::at(iter_root, base, Some(prefix.into_owned()), None, precompose_unicode),
            IterInfo::Pseudo {
                base,
                precompose_unicode,
            } => SortedLoosePaths::at(base.into(), base, None, Some("HEAD".into()), precompose_unicode),
        }
    }

    fn from_prefix(base: &'a Path, prefix: &'a RelativePath, precompose_unicode: bool) -> std::io::Result<Self> {
        let prefix_path = gix_path::from_bstr(prefix.as_ref().as_bstr())
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
        let iter_root = base.join(&prefix_path);
        if prefix.as_ref().ends_with(b"/") {
            Ok(IterInfo::BaseAndIterRoot {
                base,
                iter_root,
                prefix: prefix_path.into_owned(),
                precompose_unicode,
            })
        } else {
            let iter_root = iter_root
                .parent()
                .expect("a parent is always there unless empty")
                .to_owned();
            Ok(IterInfo::ComputedIterationRoot {
                base,
                prefix: prefix.as_ref().as_bstr().into(),
                iter_root,
                precompose_unicode,
            })
        }
    }
}

/// The loose side of a sorted reference merge.
enum LooseRefs<'s> {
    /// Read loose refs on demand when the packed buffer is supplied by the caller or omitted.
    ///
    /// Reading loose refs up front only closes the pack-and-prune race if we can then check the
    /// current `packed-refs`. Here the packed view is fixed or absent, so avoid buffering loose
    /// refs the caller may never consume.
    Walk(Box<LooseWalk<'s>>),
    /// Read matching loose refs before checking the on-disk `packed-refs` snapshot.
    ///
    /// Git publishes `packed-refs` before pruning loose files. Skip loose files that vanish
    /// before they can be read so their packed entries can be yielded instead. Keep other errors.
    Snapshot(LooseSnapshot),
}

impl LooseRefs<'_> {
    fn peek_name(&mut self) -> Option<std::result::Result<&FullNameRef, ()>> {
        match self {
            LooseRefs::Walk(walk) => walk.peek().map(|(name, _)| name),
            LooseRefs::Snapshot(LooseSnapshot { names, entries }) => entries.as_slice().first().map(|entry| {
                entry
                    .name
                    .clone()
                    .map(|range| LooseSnapshot::name_at(names, range))
                    .ok_or(())
            }),
        }
    }

    fn next_with_buffers(
        &mut self,
        name_buf: &mut Vec<u8>,
        symbolic_target_buf: impl FnOnce() -> Vec<u8>,
    ) -> Result<Reference> {
        match self {
            LooseRefs::Walk(walk) => {
                let (_, kind) = walk.peek().expect("a loose entry was peeked");
                walk.read_peeked(kind).into_reference(name_buf, symbolic_target_buf)
            }
            LooseRefs::Snapshot(LooseSnapshot { names, entries }) => entries
                .next()
                .expect("a loose entry was peeked")
                .map_names(|range| LooseSnapshot::name_at(names, range))
                .into_reference(name_buf, symbolic_target_buf),
        }
    }
}

enum IterKind {
    Git,
    GitAndConsumeCommon,
    Common,
}

struct LooseWalk<'s> {
    git_dir: &'s Path,
    common_dir: Option<&'s Path>,
    object_hash: gix_hash::Kind,
    iter_git_dir: SortedLoosePaths,
    iter_common_dir: Option<SortedLoosePaths>,
    buf: Vec<u8>,
}

impl LooseWalk<'_> {
    fn peek(&mut self) -> Option<(std::result::Result<&FullNameRef, ()>, IterKind)> {
        let git = self.iter_git_dir.peek_name(false);
        match &mut self.iter_common_dir {
            Some(common_dir) => match (git, common_dir.peek_name(true)) {
                (None, None) => None,
                (None, Some(res)) | (Some(_), Some(res @ Err(_))) => Some((res, IterKind::Common)),
                (Some(res), None) | (Some(res @ Err(_)), Some(_)) => Some((res, IterKind::Git)),
                (Some(r_gitdir @ Ok(git_name)), Some(r_cd @ Ok(common_name))) => match git_name.cmp(common_name) {
                    Ordering::Less => Some((r_gitdir, IterKind::Git)),
                    Ordering::Equal => Some((r_gitdir, IterKind::GitAndConsumeCommon)),
                    Ordering::Greater => Some((r_cd, IterKind::Common)),
                },
            },
            None => git.map(|r| (r, IterKind::Git)),
        }
    }

    fn read_peeked(&mut self, kind: IterKind) -> LooseEntry<&FullNameRef> {
        let iter = match kind {
            IterKind::GitAndConsumeCommon => {
                drop(self.iter_common_dir.as_mut().and_then(SortedLoosePaths::take_peeked));
                &mut self.iter_git_dir
            }
            IterKind::Git => &mut self.iter_git_dir,
            IterKind::Common => self.iter_common_dir.as_mut().expect("peeked a common ref"),
        };
        let entry = match iter
            .take_peeked()
            .expect("the loose ref was peeked")
            .or_raise(|| message("Could not traverse reference directory"))
        {
            Ok(entry) => entry,
            Err(err) => {
                return LooseEntry {
                    name: None,
                    target: Err(err),
                };
            }
        };
        let buf = &mut self.buf;
        let read = if entry.is_symlink
            && let Some(contents) = file::find::symbolic_link_ref_contents(entry.path)
        {
            *buf = contents;
            Ok(())
        } else {
            std::fs::File::open(entry.path).and_then(|mut f| {
                buf.clear();
                f.read_to_end(buf).map(|_| ())
            })
        };
        let target = read
            .or_raise(|| file::find::read_reference_error(entry.path))
            .and_then(|_| {
                loose::Reference::decode_target(buf, self.object_hash).or_raise(|| {
                    let relative_path = entry
                        .path
                        .strip_prefix(self.git_dir)
                        .ok()
                        .or_else(|| {
                            self.common_dir
                                .and_then(|common_dir| entry.path.strip_prefix(common_dir).ok())
                        })
                        .expect("one of our bases contains the path");
                    file::find::ReferenceDecode {
                        relative_path: relative_path.into(),
                    }
                })
            });
        LooseEntry {
            name: Some(entry.name),
            target,
        }
    }

    fn into_snapshot(mut self) -> LooseSnapshot {
        let mut names = Vec::new();
        let mut entries = Vec::new();
        while let Some((_, kind)) = self.peek() {
            let entry = self.read_peeked(kind);
            if entry.target.as_ref().is_err_and(Error::is_not_found) {
                continue;
            }
            entries.push(entry.map_names(|name| {
                let start = names.len();
                names.extend_from_slice(name.as_bstr());
                start..names.len()
            }));
        }
        LooseSnapshot {
            names,
            entries: entries.into_iter(),
        }
    }
}

struct LooseSnapshot {
    // Both reference names and symbolic target names are stored here.
    names: Vec<u8>,
    /// Remaining entries in ref-name order. Reference and symbolic target names are ranges into `names`.
    /// The merge uses `as_slice()` to peek without consuming the next entry.
    entries: std::vec::IntoIter<LooseEntry<Range<usize>>>,
}

impl LooseSnapshot {
    fn name_at(names: &[u8], range: Range<usize>) -> &FullNameRef {
        FullNameRef::new_unchecked(names[range].as_bstr())
    }
}

struct LooseEntry<Name> {
    // Keep the name on read and decode errors so the loose entry still shadows a packed ref.
    name: Option<Name>,
    target: Result<DecodedTarget<Name>>,
}

impl<Name> LooseEntry<Name> {
    fn map_names<T>(self, mut map: impl FnMut(Name) -> T) -> LooseEntry<T> {
        LooseEntry {
            name: self.name.map(&mut map),
            target: self.target.map(|target| target.map_symbolic(map)),
        }
    }
}

impl LooseEntry<&FullNameRef> {
    fn into_reference(
        self,
        name_buf: &mut Vec<u8>,
        symbolic_target_buf: impl FnOnce() -> Vec<u8>,
    ) -> Result<Reference> {
        self.target.map(|target| Reference {
            name: self
                .name
                .expect("a decoded loose reference has a name")
                .to_owned_with_buffer(name_buf),
            target: target.into_target(symbolic_target_buf),
            peeled: None,
        })
    }
}

enum PackedInput<'p> {
    /// Use the caller's buffer as-is, without checking `packed-refs` on disk.
    /// `None` means iterate only loose refs, even if `packed-refs` exists.
    Provided(Option<&'p packed::Buffer>),
    /// After taking a [`LooseRefs::Snapshot`], reuse the cached packed buffer if it is current
    /// or load it from disk. If `packed-refs` is missing, iterate only loose refs.
    OnDisk,
}

struct PackedRefs<'p> {
    source: PackedBuffer<'p>,
    cursor: packed::iter::Cursor,
    prefix: Option<BString>,
    pending: Option<PackedRecord>,
}

impl PackedRefs<'_> {
    /// Yield the next packed result if it takes precedence over the peeked loose entry, or if no loose entry remains.
    ///
    /// A packed error takes precedence over any loose entry. An unnamed loose error (`Some(Err(()))`)
    /// takes precedence over a valid packed record. Otherwise, compare the names of the two entries.
    ///
    /// Returning `None` lets the caller consume the loose entry, if any. A loose entry shadows a packed
    /// record with the same name, so discard that packed record. Keep a packed record that comes later
    /// pending so the next call can use it without decoding it again.
    fn next_before_loose(
        &mut self,
        loose: Option<std::result::Result<&FullNameRef, ()>>,
        name_buf: &mut Vec<u8>,
    ) -> Option<Result<Reference>> {
        let buffer = self.source.buffer();
        let next = match &self.pending {
            Some(record) => Ok(record.reference(buffer.as_ref())),
            None => buffer.next_at(&mut self.cursor, self.prefix.as_ref().map(|prefix| prefix.as_bstr()))?,
        };
        if let (Some(loose), Ok(reference)) = (loose, &next) {
            match loose.map_or(Ordering::Less, |name| name.cmp(reference.name)) {
                Ordering::Less => {
                    if self.pending.is_none() {
                        self.pending = Some(PackedRecord::from_reference(reference, buffer.as_ref()));
                    }
                    return None;
                }
                Ordering::Equal => {
                    self.pending = None;
                    return None;
                }
                Ordering::Greater => {}
            }
        }
        self.pending = None;
        Some(next.map(|reference| reference.into_reference(name_buf)))
    }
}

enum PackedBuffer<'p> {
    Borrowed(&'p packed::Buffer),
    Snapshot(file::packed::SharedBufferSnapshot),
}

impl PackedBuffer<'_> {
    fn buffer(&self) -> &packed::Buffer {
        match self {
            Self::Borrowed(buffer) => buffer,
            Self::Snapshot(snapshot) => snapshot,
        }
    }
}

struct PackedRecord {
    // Keep the validated fields without borrowing from the iterator's own buffer.
    name: Range<usize>,
    target: Range<usize>,
    peeled: Option<Range<usize>>,
}

impl PackedRecord {
    fn from_reference(reference: &packed::Reference<'_>, data: &[u8]) -> Self {
        let range = |bytes: &BStr| {
            let start = bytes.as_ptr().addr() - data.as_ptr().addr();
            start..start + bytes.len()
        };
        Self {
            name: range(reference.name.as_bstr()),
            target: range(reference.target),
            peeled: reference.object.map(range),
        }
    }

    fn reference<'a>(&self, data: &'a [u8]) -> packed::Reference<'a> {
        packed::Reference {
            name: FullNameRef::new_unchecked(data[self.name.clone()].as_bstr()),
            target: data[self.target.clone()].as_bstr(),
            object: self.peeled.clone().map(|range| data[range].as_bstr()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PackedBuffer, PackedRefs, packed};

    #[test]
    fn packed_record_waits_for_earlier_loose_refs() -> gix_testtools::TestResult {
        let hash = gix_testtools::object_hash();
        let tag_id = hash.empty_blob();
        let peeled_id = hash.empty_tree();
        let data = format!(
            "# pack-refs with: sorted
{tag_id} refs/tags/a
^{peeled_id}
{tag_id} refs/tags/b
{tag_id} refs/tags/c
"
        );
        let buffer = packed::Buffer::from_bytes(data.as_bytes(), hash)?;
        let mut iter = PackedRefs {
            source: PackedBuffer::Borrowed(&buffer),
            cursor: buffer.iter_cursor(None)?,
            prefix: None,
            pending: None,
        };
        let mut name_buf = Vec::new();
        for name in ["refs/heads/one", "refs/heads/two"] {
            assert!(
                iter.next_before_loose(Some(Ok(name.try_into()?)), &mut name_buf)
                    .is_none(),
                "the loose ref sorts before the packed tag"
            );
            let pending = iter.pending.as_ref().expect("the tag stays buffered");
            assert_eq!(
                &buffer.as_ref()[pending.name.clone()],
                b"refs/tags/a",
                "both comparisons leave the same packed name pending"
            );
        }

        let loose_name = "refs/tags/b".try_into()?;
        let tag = iter
            .next_before_loose(Some(Ok(loose_name)), &mut name_buf)
            .expect("the pending tag sorts first")?;
        assert_eq!(tag.name, "refs/tags/a", "the pending tag is yielded first");
        assert_eq!(tag.target, crate::Target::Object(tag_id), "the tag ID is retained");
        assert_eq!(tag.peeled, Some(peeled_id), "the tag's peeled ID is retained");
        assert!(
            iter.next_before_loose(Some(Ok("refs/tags/aa".try_into()?)), &mut name_buf)
                .is_none(),
            "the packed b waits for the loose aa"
        );
        assert!(
            iter.next_before_loose(Some(Ok(loose_name)), &mut name_buf).is_none(),
            "the loose b shadows the packed b"
        );
        let last = iter.next_before_loose(None, &mut name_buf).expect("one last tag")?;
        assert_eq!(last.name, "refs/tags/c", "the merge continues past the shadowed tag");
        Ok(())
    }
}
