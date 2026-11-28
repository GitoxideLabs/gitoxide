use std::path::{Path, PathBuf};

use bstr::{BStr, ByteSlice};
use gix_glob::pattern::Case;
use gix_object::FindExt;

use crate::{
    PathIdMapping, Stack,
    stack::state::{AttributeMatchGroup, Attributes},
};

/// Various aggregate numbers related [`Attributes`].
#[derive(Default, Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Statistics {
    /// Amount of patterns buffers read from the index.
    pub patterns_buffers: usize,
    /// Amount of pattern files read from disk.
    pub pattern_files: usize,
    /// Amount of pattern files we tried to find on disk.
    pub tried_pattern_files: usize,
}

/// Decide where to read `.gitattributes` files from.
///
/// To Retrieve attribute files from id mappings, see
/// [State::id_mappings_from_index()][crate::stack::State::id_mappings_from_index()].
///
/// These mappings are typically produced from an index.
/// If a tree should be the source, build an attribute list from a tree instead, or convert a tree to an index.
///
#[derive(Default, Debug, Clone, Copy)]
pub enum Source {
    /// Use this when no worktree checkout is available, like in bare repositories, during clones, or when accessing blobs from
    /// other parts of the history which aren't checked out.
    #[default]
    IdMapping,
    /// Read from an id mappings and if not present, read from the worktree.
    ///
    /// This us typically used when *checking out* files.
    IdMappingThenWorktree,
    /// Read from the worktree and if not present, read them from the id mappings.
    ///
    /// This is typically used when *checking in* files, and it's possible for sparse worktrees not to have a `.gitattribute` file
    /// checked out even though it's available in the index.
    WorktreeThenIdMapping,
}

impl Source {
    /// Returns non-worktree variants of `self` if `is_bare` is true.
    pub fn adjust_for_bare(self, is_bare: bool) -> Self {
        if is_bare { Source::IdMapping } else { self }
    }
}

/// Initialization
impl Attributes {
    /// Create a new instance from an attribute match group that represents `globals`. It can more easily be created with
    /// [`AttributeMatchGroup::new_globals()`].
    ///
    /// * `globals` contribute first and consist of all globally available, static files.
    /// * `info_attributes` is a path that should refer to `.git/info/attributes`, and it's not an error if the file doesn't exist.
    /// * `source` specifies from where the directory-based attribute files should be loaded from.
    pub fn new(
        globals: AttributeMatchGroup,
        info_attributes: Option<PathBuf>,
        source: Source,
        collection: gix_attributes::search::MetadataCollection,
    ) -> Self {
        Attributes {
            globals,
            stack: Default::default(),
            info: Default::default(),
            info_attributes,
            source,
            collection,
        }
    }
}

type PatternList = gix_glob::search::pattern::List<gix_attributes::search::Attributes>;

pub(crate) struct Directory {
    patterns: PatternList,
    info: Option<PatternList>,
    is_root: bool,
}

impl Attributes {
    pub(crate) fn pop_directory(&mut self) {
        self.stack.pop_pattern_list().expect("something to pop");
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn read_directory(
        &self,
        root: &Path,
        dir: &Path,
        rela_dir: &BStr,
        buf: &mut Vec<u8>,
        id_mappings: &[PathIdMapping],
        objects: &dyn gix_object::Find,
        stats: &mut Statistics,
    ) -> std::io::Result<Directory> {
        use gix_attributes::search::Attributes as Parse;

        let mut from_index = |buf: &mut Vec<u8>| -> std::io::Result<_> {
            let path = gix_path::join_bstr_unix_pathsep(rela_dir, ".gitattributes");
            let Ok(idx) = id_mappings.binary_search_by(|t| t.0.as_bstr().cmp(path.as_ref())) else {
                return Ok(None);
            };
            let blob = objects
                .find_blob(&id_mappings[idx].1, buf)
                .map_err(std::io::Error::other)?;
            let path = gix_path::from_bstring(path.into_owned()).map_err(std::io::Error::other)?;
            let list = PatternList::from_bytes(blob.data, path, Some(Path::new("")), Parse)?;
            stats.patterns_buffers += 1;
            Ok(Some(list))
        };
        let mut from_file = |buf: &mut Vec<u8>| -> std::io::Result<_> {
            let list = PatternList::from_file(dir.join(".gitattributes"), Some(root), false, buf, Parse)?;
            stats.pattern_files += usize::from(list.is_some());
            stats.tried_pattern_files += 1;
            Ok(list)
        };
        let patterns = match self.source {
            Source::IdMapping => from_index(buf)?,
            Source::IdMappingThenWorktree => match from_index(buf)? {
                None => from_file(buf)?,
                list => list,
            },
            Source::WorktreeThenIdMapping => match from_file(buf)? {
                None => from_index(buf)?,
                list => list,
            },
        };
        let info = match self.info_attributes.as_ref() {
            Some(path) => {
                let list = PatternList::from_file(path, None, true, buf, Parse)?;
                stats.pattern_files += usize::from(list.is_some());
                stats.tried_pattern_files += 1;
                list
            }
            None => None,
        };
        Ok(Directory {
            // Even directories without a file need a stack entry for the matching pop.
            patterns: patterns.unwrap_or(PatternList {
                patterns: Vec::new(),
                source: None,
                base: None,
            }),
            info,
            is_root: rela_dir.is_empty(),
        })
    }

    /// Register names and macro definitions only after all reads for this directory have succeeded.
    pub(crate) fn push_directory(&mut self, directory: Directory) {
        self.stack
            .add_pattern_list(directory.patterns, &mut self.collection, directory.is_root);
        if let Some(info) = directory.info {
            self.info.add_pattern_list(info, &mut self.collection, true);
        }
        self.info_attributes = None;
    }

    pub(crate) fn matching_attributes(
        &self,
        relative_path: &BStr,
        case: Case,
        is_dir: Option<bool>,
        out: &mut gix_attributes::search::Outcome,
    ) -> bool {
        out.initialize(&self.collection);

        let groups = [&self.globals, &self.stack, &self.info];
        let mut has_match = false;
        groups.iter().rev().any(|group| {
            has_match |= group.pattern_matching_relative_path(relative_path, case, is_dir, out);
            out.is_done()
        });
        has_match
    }
}

/// Attribute matching specific methods
impl Stack {
    /// Creates a new container to store match outcomes for all attribute matches.
    ///
    /// ### Panics
    ///
    /// If attributes aren't configured.
    pub fn attribute_matches(&self) -> gix_attributes::search::Outcome {
        let mut out = gix_attributes::search::Outcome::default();
        out.initialize(&self.state.attributes_or_panic().collection);
        out
    }

    /// Creates a new container to store match outcomes for the given attributes.
    ///
    /// ### Panics
    ///
    /// If attributes aren't configured.
    pub fn selected_attribute_matches<'a>(
        &self,
        given: impl IntoIterator<Item = impl Into<&'a str>>,
    ) -> gix_attributes::search::Outcome {
        let mut out = gix_attributes::search::Outcome::default();
        out.initialize_with_selection(
            &self.state.attributes_or_panic().collection,
            given.into_iter().map(Into::into),
        );
        out
    }

    /// Return the metadata collection that enables initializing attribute match outcomes as done in
    /// [`attribute_matches()`][Stack::attribute_matches()] or [`selected_attribute_matches()`][Stack::selected_attribute_matches()]
    ///
    /// ### Panics
    ///
    /// If attributes aren't configured.
    pub fn attributes_collection(&self) -> &gix_attributes::search::MetadataCollection {
        &self.state.attributes_or_panic().collection
    }
}
