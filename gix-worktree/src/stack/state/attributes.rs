use std::path::{Path, PathBuf};

use bstr::{BStr, ByteSlice};
use gix_error::{Result, ResultExt, message};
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
    /// * `info_attributes` is a path that should refer to `.git/info/attributes`. Missing files or permission denials
    ///   do not prevent attribute matching.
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
            index_only_paths: Default::default(),
        }
    }

    /// Use [`Source::WorktreeThenIdMapping`] and add the supplied repository-relative `.gitattributes`
    /// `paths` to the set of paths read only from ID mappings.
    ///
    /// Use this before an incremental checkout to honor local attributes and apply the target
    /// contents of selected `.gitattributes` files, even before their worktree copies are updated.
    pub fn use_worktree_except_for<'a>(&mut self, paths: impl IntoIterator<Item = &'a BStr>) {
        self.source = Source::WorktreeThenIdMapping;
        self.index_only_paths.extend(
            paths
                .into_iter()
                .filter(|path| path.rsplit_str(b"/").next() == Some(b".gitattributes"))
                .map(ToOwned::to_owned),
        );
    }
}

type PatternList = gix_glob::search::pattern::List<gix_attributes::search::Attributes>;

impl Attributes {
    pub(crate) fn pop_directory(&mut self) {
        self.stack.pop_pattern_list().expect("something to pop");
    }

    pub(crate) fn push_directory(
        &mut self,
        directory: crate::stack::delegate::PatternDirectory<'_>,
        rela_dir: &BStr,
        buf: &mut Vec<u8>,
        id_mappings: &[PathIdMapping],
        objects: &dyn gix_object::Find,
        stats: &mut Statistics,
    ) -> std::io::Result<()> {
        use gix_attributes::search::Attributes as Parse;

        let root = directory.stack.root();
        let dir = directory.stack.current();
        let is_root = root == dir;
        let attribute_path = || gix_path::join_bstr_unix_pathsep(rela_dir, ".gitattributes");
        let mut from_index = |buf: &mut Vec<u8>| -> std::io::Result<_> {
            let path = attribute_path();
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
            let mut list = Parse::from_file(dir.join(".gitattributes"), Some(root), false, buf)?;
            if let Some(list) = &mut list {
                directory.set_source(list);
            }
            stats.pattern_files += usize::from(list.is_some());
            stats.tried_pattern_files += 1;
            Ok(list)
        };
        let patterns = match self.source {
            Source::IdMapping => from_index(buf)?,
            Source::WorktreeThenIdMapping
                if !self.index_only_paths.is_empty() && self.index_only_paths.contains(attribute_path().as_ref()) =>
            {
                from_index(buf)?
            }
            Source::IdMappingThenWorktree => match from_index(buf)? {
                None => from_file(buf)?,
                list => list,
            },
            Source::WorktreeThenIdMapping => match from_file(buf)? {
                None => from_index(buf)?,
                list => list,
            },
        };
        // Read both lists before registering either, but register info macros last so they take precedence.
        let info_patterns = if is_root && let Some(info_attr) = &self.info_attributes {
            let list = Parse::from_file(info_attr, None, true, buf)?;
            self.info_attributes = None;
            stats.pattern_files += usize::from(list.is_some());
            stats.tried_pattern_files += 1;
            list
        } else {
            None
        };

        // Even directories without a file need a stack entry for the matching pop.
        self.stack.add_pattern_list(
            patterns.unwrap_or(PatternList {
                patterns: Vec::new(),
                source: None,
                base: None,
            }),
            &mut self.collection,
            is_root,
        );
        if let Some(list) = info_patterns {
            self.info.add_pattern_list(list, &mut self.collection, true);
        }
        Ok(())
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
    /// Fill `out` with the attributes for the repository-relative `relative_path`, using the stack's
    /// case rules and treating the path as a directory if `is_dir` is `true`.
    /// Any unmatched attributes in the selection are unspecified.
    /// Use `objects` to load rules from the object database as needed, and return any rule-loading errors.
    ///
    /// # Panics
    /// If attributes aren't configured.
    pub fn collect_attributes(
        &mut self,
        relative_path: &BStr,
        is_dir: bool,
        objects: &dyn gix_object::Find,
        out: &mut gix_attributes::search::Outcome,
    ) -> Result<()> {
        let mode = if is_dir {
            gix_index::entry::Mode::DIR
        } else {
            gix_index::entry::Mode::FILE
        };
        self.at_entry(relative_path, Some(mode), objects)
            .or_raise(|| message!("Could not load attributes for {relative_path:?}"))?
            .matching_attributes(out);
        Ok(())
    }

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
