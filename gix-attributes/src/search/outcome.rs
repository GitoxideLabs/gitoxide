use bstr::{BString, ByteSlice};
use gix_glob::Pattern;
use gix_parallel::OwnShared;

use crate::{
    AssignmentRef, NameRef, StateRef,
    search::{
        Assignments, AttributeId, Attributes, MatchKind, Metadata, MetadataCollection, Outcome, TrackedAssignment,
        Value,
    },
    state::ValueRef,
};

/// Initialization
impl Outcome {
    /// Initialize this instance for the attributes and macros in `collection` and [reset](Self::reset) its matches.
    /// Any previous selection is retained. Call this after each change to `collection`.
    pub fn initialize(&mut self, collection: &MetadataCollection) {
        if self.metadata.len() != collection.by_id.len()
            || !OwnShared::ptr_eq(&self.metadata_version, &collection.version)
        {
            self.update_metadata(collection);
        }
        self.reset();
    }

    /// Like [`initialize()`][Self::initialize()], but limits the set of attributes to look for and fill in
    /// to `attribute_names`.
    /// Users of this instance should prefer to limit their search as this would allow it to finish earlier.
    ///
    /// Note that `attribute_names` aren't validated to be valid names here, as invalid names definitely will always be unspecified.
    pub fn initialize_with_selection(
        &mut self,
        collection: &MetadataCollection,
        attribute_names: impl IntoIterator<Item = impl AsRef<str>>,
    ) {
        self.selected.clear();
        self.selected
            .extend(attribute_names.into_iter().map(|name| (name.as_ref().into(), None)));
        self.update_metadata(collection);
        self.reset();
    }

    /// Prepare for a new search over the known set of attributes by resetting our state.
    pub fn reset(&mut self) {
        self.matches_by_id.fill(None);
        self.attrs_stack.clear();
        self.num_patterns = 0;
        self.values.clear();
        self.num_source_paths = 0;
        self.reset_remaining();
    }

    /// Refresh the cached names, macro definitions and selection. Between macro definitions the
    /// collection only appends new ids, so the existing prefix can be kept.
    fn update_metadata(&mut self, collection: &MetadataCollection) {
        if !OwnShared::ptr_eq(&self.metadata_version, &collection.version) {
            self.metadata.clear();
            self.metadata_version.clone_from(&collection.version);
        }
        self.metadata
            .extend_from_slice(&collection.by_id[self.metadata.len()..]);
        self.matches_by_id.resize(self.metadata.len(), None);
        for (name, id) in &mut self.selected {
            *id = collection.name_to_id.get(name.as_ref()).copied();
        }
        let mut relevant = if self.selected.is_empty() {
            u64::MAX
        } else {
            self.selected
                .iter()
                .filter_map(|(_name, id)| *id)
                .fold(0, |mask, id| mask | id.mask())
        };
        // A macro that assigns a relevant attribute must be relevant too. Each pass adds a bit
        // or terminates, even when macros refer back to themselves.
        while relevant != u64::MAX {
            let prev = relevant;
            for (_, meta) in &self.metadata {
                if meta.macro_attributes.iter().any(|attr| relevant & attr.id.mask() != 0) {
                    relevant |= meta.id.mask();
                }
            }
            if relevant == prev {
                break;
            }
        }
        self.irrelevant_attrs = !relevant;
    }

    fn reset_remaining(&mut self) {
        self.remaining = Some(if self.selected.is_empty() {
            self.matches_by_id.len()
        } else {
            self.selected.iter().filter(|(_name, id)| id.is_some()).count()
        });
    }

    /// Copy the current matches and completion state to `dest`, reusing its storage. `collection` must be the one
    /// used for these matches. The destination keeps its selection, so it can display a subset of the results.
    ///
    /// [Reset](Self::reset) the destination before a new search, in particular if its selection differs.
    pub fn copy_into(&self, collection: &MetadataCollection, dest: &mut Self) {
        dest.initialize(collection);
        dest.matches_by_id.clone_from(&self.matches_by_id);
        for pattern in &self.patterns[..self.num_patterns] {
            dest.insert_pattern(pattern);
        }
        for source in &self.source_paths[..self.num_source_paths] {
            dest.insert_source(Some(source));
        }
        dest.values.clone_from(&self.values);
        dest.remaining = self.remaining;
    }
}

/// Access
impl Outcome {
    /// Return an iterator over all filled attributes we were initialized with.
    ///
    /// ### Note
    ///
    /// If [`initialize_with_selection`][Self::initialize_with_selection()] was used,
    /// use [`iter_selected()`][Self::iter_selected()] instead as attributes that can't affect the selected ones may be skipped.
    ///
    /// ### Deviation
    ///
    /// It's possible that the order in which the attribute are returned (if not limited to a set of attributes) isn't exactly
    /// the same as what `git` provides.
    /// Ours is in order of declaration, whereas `git` seems to list macros first somehow. Since the values are the same, this
    /// shouldn't be an issue.
    pub fn iter(&self) -> impl Iterator<Item = crate::search::Match<'_>> {
        self.matches_by_id
            .iter()
            .enumerate()
            .filter_map(|(id, item)| item.as_ref().map(|m| m.to_outer(self, AttributeId(id))))
    }

    /// Iterate over all matches of the attribute selection in their original order.
    ///
    /// This only yields values if this instance was initialized with [`Outcome::initialize_with_selection()`].
    pub fn iter_selected(&self) -> impl Iterator<Item = crate::search::Match<'_>> {
        static DUMMY: Pattern = Pattern {
            text: BString::new(Vec::new()),
            mode: gix_glob::pattern::Mode::empty(),
            first_wildcard_pos: None,
        };
        self.selected.iter().map(|(name, id)| {
            id.and_then(|id| self.matches_by_id[id.0].as_ref().map(|m| m.to_outer(self, id)))
                .unwrap_or_else(|| crate::search::Match {
                    pattern: &DUMMY,
                    assignment: AssignmentRef {
                        name: NameRef::try_from(name.as_ref().as_bytes().as_bstr()).unwrap_or(NameRef("invalid")),
                        state: StateRef::Unspecified,
                    },
                    kind: MatchKind::Attribute { macro_id: None },
                    location: crate::search::MatchLocation {
                        source: None,
                        sequence_number: 0,
                    },
                })
        })
    }

    /// Obtain a match by the order of its attribute, if the order exists in our initialized attribute list and there was a match.
    pub fn match_by_id(&self, id: AttributeId) -> Option<crate::search::Match<'_>> {
        self.matches_by_id
            .get(id.0)
            .and_then(|m| m.as_ref().map(|m| m.to_outer(self, id)))
    }

    /// Return `true` if there is nothing more to be done as all attributes were filled.
    pub fn is_done(&self) -> bool {
        self.remaining() == 0
    }
}

/// Mutation
impl Outcome {
    /// Fill all `attrs` and resolve them recursively if they are macros. Return `true` if there is no attribute left to be resolved and
    /// we are totally done.
    /// `pattern` is what matched a patch and is passed for contextual information,
    /// providing `sequence_number` and `source` as well.
    pub(crate) fn fill_attributes(
        &mut self,
        attrs: &[TrackedAssignment],
        pattern: &gix_glob::Pattern,
        source: Option<usize>,
        sequence_number: usize,
    ) -> bool {
        let pattern = self.insert_pattern(pattern);
        self.attrs_stack.push((None, attrs.len()));
        while let Some((macro_id, remaining)) = self.attrs_stack.last_mut() {
            let Some(idx) = remaining.checked_sub(1) else {
                self.attrs_stack.pop();
                continue;
            };
            *remaining = idx;
            let macro_id = *macro_id;
            let attr = match macro_id {
                Some(id) => &self.metadata[id.0].1.macro_attributes[idx],
                None => &attrs[idx],
            };
            let id = attr.id;
            if self.matches_by_id[id.0].is_some() || self.irrelevant_attrs & id.mask() != 0 {
                continue;
            }
            // Let's be explicit - this is only non-empty for macros.
            let num_macro_attrs = self.metadata[id.0].1.macro_attributes.len();
            let is_macro = num_macro_attrs != 0;
            let expand_macro = is_macro && matches!(attr.inner.state, crate::State::Set);

            self.matches_by_id[id.0] = Some(Match {
                pattern,
                state: match &attr.inner.state {
                    crate::State::Set => State::Set,
                    crate::State::Unset => State::Unset,
                    crate::State::Value(value) => {
                        let start = self.values.len();
                        self.values.extend_from_slice(value.as_ref().as_bstr());
                        State::Value {
                            start,
                            end: self.values.len(),
                        }
                    }
                    crate::State::Unspecified => State::Unspecified,
                },
                kind: if is_macro {
                    MatchKind::Macro {
                        parent_macro_id: macro_id,
                    }
                } else {
                    MatchKind::Attribute { macro_id }
                },
                location: MatchLocation {
                    source,
                    sequence_number,
                },
            });
            if self.reduce_and_check_if_done(id) {
                self.attrs_stack.clear();
                return true;
            }

            if expand_macro {
                self.attrs_stack.push((Some(id), num_macro_attrs));
            }
        }
        false
    }
}

impl Outcome {
    /// Store `source` if there is one and return its index for use in [`Self::fill_attributes()`], reusing the memory
    /// of a source stored for a previous search if possible.
    pub(crate) fn insert_source(&mut self, source: Option<&std::path::PathBuf>) -> Option<usize> {
        let source = source?;
        match self.source_paths.get_mut(self.num_source_paths) {
            Some(reused) => reused.clone_from(source),
            None => self.source_paths.push(source.clone()),
        }
        self.num_source_paths += 1;
        Some(self.num_source_paths - 1)
    }
    /// Store `pattern` and return its index, reusing the memory of a pattern stored for a previous search if possible.
    fn insert_pattern(&mut self, pattern: &gix_glob::Pattern) -> usize {
        match self.patterns.get_mut(self.num_patterns) {
            Some(gix_glob::Pattern {
                text,
                mode,
                first_wildcard_pos,
            }) => {
                text.clear();
                text.extend_from_slice(&pattern.text);
                *mode = pattern.mode;
                *first_wildcard_pos = pattern.first_wildcard_pos;
            }
            None => self.patterns.push(pattern.clone()),
        }
        self.num_patterns += 1;
        self.num_patterns - 1
    }
    /// Given a list of `attrs` by order, return true if at least one of them is not set while being relevant.
    pub(crate) fn has_unspecified_attributes(&self, mut attrs: impl Iterator<Item = AttributeId>) -> bool {
        attrs.any(|order| self.matches_by_id[order.0].is_none() && self.irrelevant_attrs & order.mask() == 0)
    }
    /// Return the amount of attributes haven't yet been found.
    ///
    /// If this number reaches 0, then the search can be stopped as there is nothing more to fill in.
    pub(crate) fn remaining(&self) -> usize {
        self.remaining
            .expect("BUG: instance must be initialized for each search set")
    }

    fn reduce_and_check_if_done(&mut self, attr: AttributeId) -> bool {
        if self.selected.is_empty() || self.selected.iter().any(|(_name, id)| *id == Some(attr)) {
            *self.remaining.as_mut().expect("initialized") -= 1;
        }
        self.is_done()
    }
}

impl std::fmt::Debug for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct AsDisplay<'a>(&'a dyn std::fmt::Display);
        impl std::fmt::Debug for AsDisplay<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }

        let mut dbg = f.debug_tuple("Outcome");
        if self.selected.is_empty() {
            for match_ in self.iter() {
                dbg.field(&AsDisplay(&match_.assignment));
            }
        } else {
            for match_ in self.iter_selected() {
                dbg.field(&AsDisplay(&match_.assignment));
            }
        }
        dbg.finish()
    }
}

/// Mutation
impl MetadataCollection {
    /// Assign order ids to each attribute either in macros (along with macros themselves) or attributes of patterns, and store
    /// them in this collection.
    ///
    /// Must be called before querying matches.
    pub fn update_from_list(&mut self, list: &mut gix_glob::search::pattern::List<Attributes>) {
        for pattern in &mut list.patterns {
            match &mut pattern.value {
                Value::MacroAssignments { id: order, assignments } => {
                    *order = self.id_for_macro(
                        pattern
                            .pattern
                            .text
                            .to_str()
                            .expect("valid macro names are always UTF8 and this was verified"),
                        assignments,
                    );
                }
                Value::Assignments(assignments) => {
                    self.assign_order_to_attributes(assignments);
                }
            }
        }
    }
}

/// Access
impl MetadataCollection {
    /// Return attribute names and their metadata in id order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Metadata)> {
        self.by_id.iter().map(|(name, meta)| (name.as_str(), meta))
    }
}

impl MetadataCollection {
    pub(crate) fn id_for_macro(&mut self, name: &str, attrs: &mut Assignments) -> AttributeId {
        let order = self.id_for_attribute(name);

        self.assign_order_to_attributes(attrs);
        // Detach any initialized outcomes before changing an existing entry.
        OwnShared::make_mut(&mut self.version);
        self.by_id[order.0].1.macro_attributes.clone_from(attrs);

        order
    }
    pub(crate) fn id_for_attribute(&mut self, name: &str) -> AttributeId {
        match self.name_to_id.get(name) {
            Some(id) => *id,
            None => {
                let order = AttributeId(self.by_id.len());
                let name = NameRef(name).to_owned();
                self.by_id.push((name.clone(), order.into()));
                self.name_to_id.insert(name, order);
                order
            }
        }
    }
    pub(crate) fn assign_order_to_attributes(&mut self, attributes: &mut [TrackedAssignment]) {
        for TrackedAssignment {
            id: order,
            inner: crate::Assignment { name, .. },
        } in attributes
        {
            *order = self.id_for_attribute(name.as_str());
        }
    }
}

impl From<AttributeId> for Metadata {
    fn from(order: AttributeId) -> Self {
        Metadata {
            id: order,
            macro_attributes: Default::default(),
        }
    }
}

impl AttributeId {
    /// Return a mask with a single bit set to represent this id, which is shared with all other ids with the same remainder
    /// after dividing by 64.
    ///
    /// It allows to quickly see if any attribute of a set is of interest, with attributes sharing a bit seemingly being
    /// of interest even if only one of them is.
    pub(crate) fn mask(&self) -> u64 {
        1 << (self.0 % 64)
    }
}

impl MatchKind {
    /// return the id of the macro that resolved us, or `None` if that didn't happen.
    pub fn source_id(&self) -> Option<AttributeId> {
        match self {
            MatchKind::Attribute { macro_id: id } | MatchKind::Macro { parent_macro_id: id } => *id,
        }
    }
}

/// A version of `Match` without references.
#[derive(Clone, PartialEq, Eq, Debug, Hash, Ord, PartialOrd)]
pub struct Match {
    /// The glob pattern itself, like `/target/*`.
    pub pattern: usize,
    /// The state of the attribute that matched at the pattern, with its name being available by the id of the attribute.
    /// There can be multiple matches per pattern.
    pub state: State,
    /// Additional information about the kind of match.
    pub kind: MatchKind,
    /// Information about the location of the match.
    pub location: MatchLocation,
}

impl Match {
    fn to_outer<'a>(&self, out: &'a Outcome, id: AttributeId) -> crate::search::Match<'a> {
        crate::search::Match {
            pattern: &out.patterns[self.pattern],
            assignment: AssignmentRef {
                name: out.metadata[id.0].0.as_ref(),
                state: match self.state {
                    State::Set => StateRef::Set,
                    State::Unset => StateRef::Unset,
                    State::Value { start, end } => StateRef::Value(ValueRef::from_bytes(&out.values[start..end])),
                    State::Unspecified => StateRef::Unspecified,
                },
            },
            kind: self.kind,
            location: self.location.to_outer(out),
        }
    }
}

/// A version of `StateRef` without references.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Ord, PartialOrd)]
pub enum State {
    /// See [`StateRef::Set`].
    Set,
    /// See [`StateRef::Unset`].
    Unset,
    /// See [`StateRef::Value`], with the value being the given range in the values of the [`Outcome`].
    Value {
        /// The index of the first byte of the value.
        start: usize,
        /// The index of the byte past the last one of the value.
        end: usize,
    },
    /// See [`StateRef::Unspecified`].
    Unspecified,
}

/// A version of `MatchLocation` without references.
#[derive(Clone, PartialEq, Eq, Debug, Hash, Ord, PartialOrd)]
pub struct MatchLocation {
    /// The path to the source from which the pattern was loaded, or `None` if it was specified by other means.
    pub source: Option<usize>,
    /// The line at which the pattern was found in its `source` file, or the occurrence in which it was provided.
    pub sequence_number: usize,
}

impl MatchLocation {
    fn to_outer<'a>(&self, out: &'a Outcome) -> crate::search::MatchLocation<'a> {
        crate::search::MatchLocation {
            source: self.source.map(|source| out.source_paths[source].as_ref()),
            sequence_number: self.sequence_number,
        }
    }
}
