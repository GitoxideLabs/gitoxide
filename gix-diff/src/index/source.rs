use std::borrow::Cow;

use bstr::BStr;
use gix_error::{Result, bail, validation};

use super::{Action, Source};

/// An entry in a [`Source`], with a path that may borrow a temporary decoding buffer.
pub struct Entry<'a, 'path> {
    /// Position in the entire source, independent of prefix filtering.
    pub index: usize,
    /// Repository-relative Git path.
    pub path: Path<'a, 'path>,
    /// File mode.
    pub mode: gix_index::entry::Mode,
    /// Object named by this entry.
    pub id: &'a gix_hash::oid,
}

/// The lifetime of a source path determines whether a change can retain it without copying.
#[derive(Clone, Copy)]
pub enum Path<'a, 'path> {
    /// Backed by the source itself.
    Borrowed(&'a BStr),
    /// Valid only during this visit.
    Temporary(&'path BStr),
}

impl AsRef<BStr> for Path<'_, '_> {
    fn as_ref(&self) -> &BStr {
        match self {
            Self::Borrowed(path) => path,
            Self::Temporary(path) => path,
        }
    }
}

impl<'a> Path<'a, '_> {
    pub(super) fn retain(self) -> Cow<'a, BStr> {
        match self {
            Self::Borrowed(path) => Cow::Borrowed(path),
            Self::Temporary(path) => Cow::Owned(path.into()),
        }
    }
}

/// An implementation specifically for [`crate::index()`], when the baseline
/// is already an index, for example one built from the `HEAD` tree.
impl Source for gix_index::State {
    fn visit<'a>(&'a self, prefix: &BStr, cb: &mut dyn FnMut(Entry<'a, '_>) -> Result<Action>) -> Result<Action> {
        if self.is_sparse() {
            bail!(validation("Cannot diff indices that contain sparse entries"));
        }
        if self
            .entries()
            .iter()
            .any(|e| e.stage() != gix_index::entry::Stage::Unconflicted)
        {
            bail!(validation(
                "Unmerged entries aren't allowed in the left-hand index, only in the right-hand index"
            ));
        }
        for index in self.prefixed_entries_range(prefix).unwrap_or(0..0) {
            let entry = &self.entries()[index];
            let action = cb(Entry {
                index,
                path: Path::Borrowed(entry.path(self)),
                mode: entry.mode,
                id: entry.id.as_ref(),
            })?;
            if action.is_break() {
                return Ok(action);
            }
        }
        Ok(std::ops::ControlFlow::Continue(()))
    }
}
