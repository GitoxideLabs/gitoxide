use gix_error::{Exn, ExnResult, Result};
use std::ops::ControlFlow;

use crate::index_as_worktree_with_renames::{Entry, VisitEntry};

/// Convenience implementation of [`VisitEntry`] that collects all changes into a `Vec`.
#[derive(Debug, Default)]
pub struct Recorder<'index, T = (), U = ()> {
    /// Entries and errors in visitor order. Each failed check produces one `Err` and the scan continues.
    /// With sorting enabled, errors arrive before the buffered, sorted entries.
    pub records: Vec<ExnResult<Entry<'index, T, U>, crate::EntryError>>,
}

impl<'index, T: Send, U: Send> VisitEntry<'index> for Recorder<'index, T, U> {
    type ContentChange = T;
    type SubmoduleStatus = U;

    fn visit_entry_error(&mut self, error: Exn<crate::EntryError>) -> Result<()> {
        self.records.push(Err(error));
        Ok(())
    }

    fn visit_entry(&mut self, entry: Entry<'index, Self::ContentChange, Self::SubmoduleStatus>) -> ControlFlow<()> {
        self.records.push(Ok(entry));
        ControlFlow::Continue(())
    }
}
