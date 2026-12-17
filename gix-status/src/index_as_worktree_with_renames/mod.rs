//! Changes between the index and the worktree along with optional rename tracking.
mod types;
pub use types::{Context, DirwalkContext, Entry, Options, Outcome, RewriteSource, Sorting, Summary, VisitEntry};

mod recorder;
pub use recorder::Recorder;

pub(super) mod function {
    use gix_error::Result;
    use std::{
        borrow::Cow,
        ops::ControlFlow,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
    };

    use bstr::ByteSlice;
    use gix_error::{Class, Error, ErrorExt, Message, ResultExt, ThreadResultExt, bail, cancelled, message};
    use gix_worktree::stack::State;

    use crate::{
        index_as_worktree::traits::{CompareBlobs, SubmoduleStatus},
        index_as_worktree_with_renames::{
            Context, Entry, Options, Outcome, RewriteSource, VisitEntry, function::rewrite::ModificationOrDirwalkEntry,
        },
    };

    /// Similar to [`index_as_worktree(…)`](crate::index_as_worktree()), except that it will automatically
    /// track renames if enabled, while additionally providing information about untracked files
    /// (or more, depending on the configuration).
    /// On Windows, the ordinary status walk follows junctions, as Git for Windows does.
    /// Walks configured for deletion retain the supplied junction policy.
    ///
    /// Errors during rewrite similarity scoring fail the scan rather than calling [`VisitEntry::visit_entry_error`].
    /// Entries already delivered remain visible, but buffered entries awaiting sorted delivery are discarded.
    ///
    /// * `index`
    ///     - used for checking modifications, and also for knowing which files are tracked during
    ///       the working-dir traversal.
    /// * `worktree`
    ///     - The root of the worktree, in a format that respects `core.precomposeUnicode`.
    /// * `collector`
    ///     - Receives results and can cancel the scan and further delivery by returning [`ControlFlow::Break`].
    /// * `compare`
    ///     - An implementation to compare two blobs for equality, used during index modification checks.
    /// * `submodule`
    ///     - An implementation to determine the status of a submodule when encountered during
    ///       index modification checks.
    /// * `objects`
    ///     - A way to obtain objects from the git object database.
    /// * `progress`
    ///     - A way to send progress information for the index modification checks.
    /// * `ctx`
    ///    -  Additional information that will be accessed during index modification checks and traversal.
    /// * `should_interrupt`
    ///    - Requests scan cancellation when it returns `true`. Results already collected may still be delivered.
    ///      If the scan returns a cancellation error, it retains any concurrent failures as causes.
    /// * `options`
    ///    - a way to configure both paths of the operation.
    #[expect(clippy::too_many_arguments)]
    pub fn index_as_worktree_with_renames<'index, T, U, Find>(
        index: &'index gix_index::State,
        worktree: &Path,
        collector: &mut impl VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>,
        compare: impl CompareBlobs<Output = T> + Send + Clone,
        submodule: impl SubmoduleStatus<Output = U> + Send + Clone,
        objects: Find,
        progress: &mut dyn gix_utils::progress::Progress,
        mut ctx: Context<'_>,
        should_interrupt: impl Fn() -> bool + Sync,
        options: Options<'_>,
    ) -> Result<Outcome>
    where
        T: Send + Clone,
        U: Send + Clone,
        Find: gix_object::Find + gix_object::FindHeader + Send + Clone,
    {
        let collector_stopped = AtomicBool::new(false);
        let interrupted = || collector_stopped.load(Ordering::Relaxed) || should_interrupt();
        let visit_entry = |collector: &mut dyn VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>, entry| {
            let action = collector.visit_entry(entry);
            if action.is_break() {
                collector_stopped.store(true, Ordering::Relaxed);
            }
            action
        };
        let mut tracked_file_modifications = options.tracked_file_modifications;
        tracked_file_modifications.fscache = options.fscache;
        let mut excludes = options
            .dirwalk
            .and_then(|_| match ctx.resource_cache.attr_stack.state() {
                State::CreateDirectoryAndAttributesStack { .. } | State::AttributesStack(_) => None,
                State::AttributesAndIgnoreStack { .. } | State::IgnoreStack(_) => {
                    Some(ctx.resource_cache.attr_stack.clone())
                }
            });
        if let Some(stack) = excludes.as_mut() {
            let state = stack.state_mut();
            if let State::AttributesAndIgnoreStack { ignore, .. } = state {
                *state = State::IgnoreStack(std::mem::take(ignore));
            }
        }
        // Only the directory walk needs ignores; content filters and pathspecs need attributes.
        let state = ctx.resource_cache.attr_stack.state_mut();
        if let State::AttributesAndIgnoreStack { attributes, .. } = state {
            *state = State::AttributesStack(std::mem::take(attributes));
        }
        gix_parallel::threads(|scope| -> Result<Outcome> {
            let (tx, rx) = std::sync::mpsc::channel();
            let walk_outcome = options
                .dirwalk
                .map(|mut options| {
                    if options.for_deletion.is_none() {
                        options.junctions = gix_fs::symlink::Junctions::Allow;
                    }
                    gix_parallel::build_thread()
                        .name("gix_status::dirwalk".into())
                        .spawn_scoped(
                            scope,
                            gix_trace::in_thread({
                                let tx = tx.clone();
                                let mut collect = dirwalk::Delegate { tx, interrupted };
                                let dirwalk_ctx = ctx.dirwalk;
                                let objects = objects.clone();
                                let mut excludes = excludes;
                                let mut pathspec_attr_stack = ctx
                                    .pathspec
                                    .patterns()
                                    .any(|p| !p.attributes.is_empty())
                                    .then(|| ctx.resource_cache.attr_stack.clone());
                                let mut pathspec = ctx.pathspec.clone();
                                move || {
                                    gix_dir::walk(
                                        worktree,
                                        gix_dir::walk::Context {
                                            git_dir_realpath: dirwalk_ctx.git_dir_realpath,
                                            current_dir: dirwalk_ctx.current_dir,
                                            index,
                                            ignore_case_index_lookup: dirwalk_ctx.ignore_case_index_lookup,
                                            pathspec: &mut pathspec,
                                            pathspec_attributes: &mut |relative_path, _, is_dir, out| {
                                                let stack = pathspec_attr_stack
                                                    .as_mut()
                                                    .expect("can only be called if attributes are used in patterns");
                                                stack.collect_attributes(relative_path, is_dir, &objects, out)
                                            },
                                            excludes: excludes.as_mut(),
                                            objects: &objects,
                                            explicit_traversal_root: Some(worktree),
                                        },
                                        options,
                                        &mut collect,
                                    )
                                }
                            }),
                        )
                        .or_raise(|| message("Failed to spawn directory-walk thread"))
                })
                .transpose()?;

            let entries = &index.entries()[index
                .prefixed_entries_range(ctx.pathspec.common_prefix())
                .unwrap_or(0..index.entries().len())];

            let filter = options.rewrites.is_some().then(|| {
                (
                    ctx.resource_cache.filter.worktree_filter.clone(),
                    ctx.resource_cache.attr_stack.clone(),
                )
            });
            let tracked_modifications_outcome = gix_parallel::build_thread()
                .name("gix_status::index_as_worktree".into())
                .spawn_scoped(
                    scope,
                    gix_trace::in_thread({
                        let mut collect = tracked_modifications::Delegate { tx };
                        let objects = objects.clone();
                        let stack = ctx.resource_cache.attr_stack.clone();
                        let filter = ctx.resource_cache.filter.worktree_filter.clone();
                        move || {
                            crate::index_as_worktree(
                                index,
                                worktree,
                                &mut collect,
                                compare,
                                submodule,
                                objects,
                                progress,
                                crate::index_as_worktree::Context {
                                    pathspec: ctx.pathspec,
                                    stack,
                                    filter,
                                },
                                interrupted,
                                tracked_file_modifications,
                            )
                        }
                    }),
                )
                .or_raise(|| message("Failed to spawn index-worktree status thread"));
            let tracked_modifications_outcome = match tracked_modifications_outcome {
                Ok(handle) => handle,
                Err(err) => {
                    drop(rx);
                    // Join here so a directory worker panic is reported alongside the spawn error.
                    let walk_error =
                        walk_outcome.and_then(|handle| handle.join().or_panic_error("Directory walk worker").err());
                    return Err(combine_scan_errors([Some(err), walk_error, None], interrupted()));
                }
            };

            let tracker = options
                .rewrites
                .map(gix_diff::rewrites::Tracker::<ModificationOrDirwalkEntry<'index, T, U>>::new)
                .zip(filter);
            let rewrite_outcome: Result<_> = (|| match tracker {
                Some((mut tracker, (mut filter, mut attrs))) => {
                    let mut entries_for_sorting = options.sorting.map(|_| Vec::new());
                    let mut buf = Vec::new();
                    for event in rx {
                        let (change, location) = match event {
                            Event::EntryError(err) => {
                                if interrupted() {
                                    return Err(err.and_raise(cancelled("Interrupted")));
                                }
                                collector.visit_entry_error(err)?;
                                continue;
                            }
                            _ if interrupted() => bail!(cancelled("Interrupted")),
                            Event::IndexEntry(record) => {
                                let location = Cow::Borrowed(record.relative_path);
                                (ModificationOrDirwalkEntry::Modification(record), location)
                            }
                            Event::DirEntry(entry, collapsed_directory_status) => {
                                let id = match rewrite::calculate_worktree_id(
                                    index.object_hash(),
                                    worktree,
                                    entry.disk_kind,
                                    entry.rela_path.as_bstr(),
                                    &mut filter,
                                    &mut attrs,
                                    &objects,
                                    &mut buf,
                                    interrupted,
                                ) {
                                    Err(err)
                                        if err
                                            .downcast_any_ref::<gix_filter::driver::apply::CleanFilterError>()
                                            .is_some() =>
                                    {
                                        let path = worktree.join(gix_path::from_bstr(entry.rela_path.as_bstr())?);
                                        let err = err.and_raise(crate::EntryError::new(&path, "apply clean filter"));
                                        if interrupted() {
                                            return Err(err.and_raise(cancelled("Interrupted")));
                                        }
                                        collector.visit_entry_error(err)?;
                                        continue;
                                    }
                                    result => result?,
                                };
                                let location = Cow::Owned(entry.rela_path.clone());
                                (
                                    ModificationOrDirwalkEntry::DirwalkEntry {
                                        id,
                                        entry,
                                        collapsed_directory_status,
                                    },
                                    location,
                                )
                            }
                        };
                        if let Some(v) = entries_for_sorting.as_mut() {
                            v.push((change, location));
                        } else if let Some(change) = change.try_track(&mut tracker, location.as_ref())
                            && visit_entry(collector, rewrite::change_to_entry(change, entries)).is_break()
                        {
                            break;
                        }
                    }

                    if interrupted() {
                        bail!(cancelled("Interrupted"));
                    }

                    let mut entries_for_sorting = entries_for_sorting.map(|mut v| {
                        v.sort_by(|a, b| a.1.cmp(&b.1));
                        let mut remaining = Vec::new();
                        for (change, location) in v {
                            if let Some(change) = change.try_track(&mut tracker, location.as_ref()) {
                                remaining.push(rewrite::change_to_entry(change, entries));
                            }
                        }
                        remaining
                    });

                    let outcome = tracker
                        .emit(
                            |dest, src| {
                                let entry = match src {
                                    None => rewrite::change_to_entry(dest.change, entries),
                                    Some(src) => {
                                        let ModificationOrDirwalkEntry::DirwalkEntry {
                                            id,
                                            entry,
                                            collapsed_directory_status,
                                        } = dest.change
                                        else {
                                            unreachable!(
                                                "BUG: only possible destinations are dirwalk entries (additions)"
                                            );
                                        };
                                        let source = match src.change {
                                            ModificationOrDirwalkEntry::Modification(record) => {
                                                RewriteSource::RewriteFromIndex {
                                                    index_entries: entries,
                                                    source_entry: record.entry,
                                                    source_entry_index: record.entry_index,
                                                    source_rela_path: record.relative_path,
                                                    source_status: record.status.clone(),
                                                }
                                            }
                                            ModificationOrDirwalkEntry::DirwalkEntry {
                                                id,
                                                entry,
                                                collapsed_directory_status,
                                            } => RewriteSource::CopyFromDirectoryEntry {
                                                source_dirwalk_entry: entry.clone(),
                                                source_dirwalk_entry_collapsed_directory_status:
                                                    *collapsed_directory_status,
                                                source_dirwalk_entry_id: *id,
                                            },
                                        };

                                        Entry::Rewrite {
                                            source,
                                            dirwalk_entry: entry,
                                            dirwalk_entry_collapsed_directory_status: collapsed_directory_status,
                                            dirwalk_entry_id: id,
                                            similarity: src.similarity,
                                            copy: src.kind == gix_diff::rewrites::tracker::visit::SourceKind::Copy,
                                        }
                                    }
                                };
                                if let Some(v) = entries_for_sorting.as_mut() {
                                    v.push(entry);
                                    ControlFlow::Continue(())
                                } else {
                                    visit_entry(collector, entry)
                                }
                            },
                            &mut ctx.resource_cache,
                            &objects,
                            |_cb| {
                                // NOTE: to make this work, we'd want to wait the index modification check to complete.
                                //       Then it's possible to efficiently emit the tracked files along with what we already sent,
                                //       i.e. untracked and ignored files.
                                gix_trace::debug!("full-tree copy tracking isn't currently supported");
                                Ok::<_, std::io::Error>(())
                            },
                            Default::default(),
                            None,
                        )
                        .or_raise(|| message("Could not track worktree rewrites"))?;

                    Ok((Some(outcome), entries_for_sorting))
                }
                None => {
                    let mut entries_for_sorting = options.sorting.map(|_| Vec::new());
                    for event in rx {
                        let entry = match event {
                            Event::EntryError(err) => {
                                if interrupted() {
                                    return Err(err.and_raise(cancelled("Interrupted")));
                                }
                                collector.visit_entry_error(err)?;
                                continue;
                            }
                            Event::IndexEntry(record) => Entry::Modification {
                                entries,
                                entry: record.entry,
                                entry_index: record.entry_index,
                                rela_path: record.relative_path,
                                status: record.status,
                            },
                            Event::DirEntry(entry, collapsed_directory_status) => Entry::DirectoryContents {
                                entry,
                                collapsed_directory_status,
                            },
                        };

                        if let Some(v) = entries_for_sorting.as_mut() {
                            v.push(entry);
                        } else if visit_entry(collector, entry).is_break() {
                            break;
                        }
                    }

                    Ok((None, entries_for_sorting))
                }
            })();

            // Join both before returning an error so the scope cannot rethrow an unjoined worker panic.
            let walk_outcome = walk_outcome
                .map(|handle| handle.join().or_panic_error("Directory walk worker"))
                .transpose();
            let tracked_modifications_outcome = tracked_modifications_outcome
                .join()
                .or_panic_error("Tracked-file status worker");
            let ((rewrites, entries_for_sorting), walk_outcome, tracked_modifications_outcome) =
                match (rewrite_outcome, walk_outcome, tracked_modifications_outcome) {
                    (Ok(rewrite), Ok(walk), Ok(tracked)) => (rewrite, walk, tracked),
                    (rewrite, walk, tracked) => {
                        return Err(combine_scan_errors(
                            [rewrite.err(), walk.err(), tracked.err()],
                            interrupted(),
                        ));
                    }
                };

            if collector_stopped.load(Ordering::Relaxed) {
                bail!(cancelled("Interrupted"));
            }
            if let Some(mut entries) = entries_for_sorting {
                entries.sort_by(|a, b| a.destination_rela_path().cmp(b.destination_rela_path()));
                for entry in entries {
                    if visit_entry(collector, entry).is_break() {
                        bail!(cancelled("Interrupted"));
                    }
                }
            }

            Ok(Outcome {
                dirwalk: walk_outcome.map(|t| t.0),
                tracked_file_modification: tracked_modifications_outcome,
                rewrites,
            })
        })
    }

    fn combine_scan_errors(mut errors: [Option<Error>; 3], interrupted: bool) -> Error {
        if let Some(root) = errors
            .iter_mut()
            .find(|slot| {
                slot.as_ref()
                    .and_then(|err| err.error().downcast_ref::<Message>())
                    .is_some_and(|msg| msg.class == Some(Class::Cancelled))
            })
            .and_then(Option::take)
        {
            return root
                .into_exn()
                .chain_all(errors.into_iter().flatten().map(Error::into_exn))
                .into_error();
        }

        let interrupted = interrupted || errors.iter().flatten().any(Error::is_cancelled);
        let mut errors = errors.into_iter().flatten();
        let first = errors.next().expect("at least one part of worktree status failed");
        match (errors.next(), interrupted) {
            (None, false) => first,
            (None, true) => first.and_raise(cancelled("Interrupted")),
            (Some(second), interrupted) => {
                let root = if interrupted {
                    cancelled("Interrupted")
                } else {
                    message("Worktree status failed")
                };
                root.raise_all([first, second].into_iter().chain(errors).map(Error::into_exn))
                    .into_error()
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn simultaneous_scan_errors_are_all_retained() {
            let errors = || {
                ["rewrite failed", "directory walk failed", "tracked-file status failed"]
                    .map(|cause| Some(message(cause).raise()))
            };
            let err = combine_scan_errors(errors(), false);
            assert!(!err.is_cancelled(), "independent failures do not imply cancellation");
            insta::assert_debug_snapshot!(err.into_exn(), "independent failures share a neutral root", @"
            Worktree status failed

            Caused by:
                ├─0: rewrite failed
                ├─1: directory walk failed
                └─2: tracked-file status failed
            ");

            let err = combine_scan_errors(errors(), true);
            assert!(
                err.is_cancelled(),
                "the aggregate retains its cancellation classification"
            );
            insta::assert_debug_snapshot!(err.into_exn(), "cancellation is the root of all three failures", @"
            Interrupted

            Caused by:
                ├─0: rewrite failed
                ├─1: directory walk failed
                └─2: tracked-file status failed
            ");
        }

        #[test]
        fn existing_cancellation_remains_the_root_with_its_causes() {
            let rewrite = message("rewrite failed").and_raise(cancelled("rewrite interrupted"));
            let walk = message("directory walk failed").raise();
            let tracked = message("tracked-file status failed").raise();
            let err = combine_scan_errors([Some(rewrite), Some(walk), Some(tracked)], false);
            assert!(
                err.is_cancelled(),
                "reusing the root preserves the cancellation classification"
            );
            insta::assert_debug_snapshot!(err.into_exn(), "the existing cancellation root keeps its cause and gains the worker failures", @"
            rewrite interrupted

            Caused by:
                ├─0: rewrite failed
                ├─1: directory walk failed
                └─2: tracked-file status failed
            ");
        }
    }

    enum Event<'index, T, U> {
        EntryError(gix_error::Error),
        IndexEntry(crate::index_as_worktree::Record<'index, T, U>),
        DirEntry(gix_dir::Entry, Option<gix_dir::entry::Status>),
    }

    mod tracked_modifications {
        use bstr::BStr;
        use gix_index::Entry;

        use crate::{
            index_as_worktree::{EntryStatus, Record},
            index_as_worktree_with_renames::function::Event,
        };

        pub(super) struct Delegate<'index, T, U> {
            pub(super) tx: std::sync::mpsc::Sender<Event<'index, T, U>>,
        }

        impl<'index, T, U> crate::index_as_worktree::VisitEntry<'index> for Delegate<'index, T, U> {
            type ContentChange = T;
            type SubmoduleStatus = U;

            fn visit_entry_error(&mut self, error: gix_error::Error) -> gix_error::Result<()> {
                self.tx.send(Event::EntryError(error)).ok();
                Ok(())
            }

            fn visit_entry(
                &mut self,
                _entries: &'index [Entry],
                entry: &'index Entry,
                entry_index: usize,
                rela_path: &'index BStr,
                status: EntryStatus<Self::ContentChange, Self::SubmoduleStatus>,
            ) {
                self.tx
                    .send(Event::IndexEntry(Record {
                        entry,
                        entry_index,
                        relative_path: rela_path,
                        status,
                    }))
                    .ok();
            }
        }
    }

    mod dirwalk {
        use gix_dir::{EntryRef, entry::Status, walk::Action};

        use super::Event;

        pub(super) struct Delegate<'index, T, U, Interrupt> {
            pub(super) tx: std::sync::mpsc::Sender<Event<'index, T, U>>,
            pub(super) interrupted: Interrupt,
        }

        impl<T, U, Interrupt: Fn() -> bool> gix_dir::walk::Delegate for Delegate<'_, T, U, Interrupt> {
            fn should_interrupt(&self) -> bool {
                (self.interrupted)()
            }

            fn visit_error(
                &mut self,
                path: &std::path::Path,
                operation: gix_dir::walk::Operation,
                error: gix_error::Error,
            ) -> gix_error::Result<()> {
                use gix_error::ErrorExt;
                self.tx
                    .send(Event::EntryError(
                        error.and_raise(crate::EntryError::new(path, operation.as_str())),
                    ))
                    .ok();
                Ok(())
            }

            fn can_recurse(&mut self, _entry: EntryRef<'_>, default: bool) -> bool {
                default
            }

            fn emit(&mut self, entry: EntryRef<'_>, collapsed_directory_status: Option<Status>) -> Action {
                // Status never shows untracked entries of untrackable type
                if entry.disk_kind != Some(gix_dir::entry::Kind::Untrackable) {
                    let entry = entry.to_owned();
                    if self
                        .tx
                        .send(Event::DirEntry(entry, collapsed_directory_status))
                        .is_err()
                    {
                        return std::ops::ControlFlow::Break(());
                    }
                }

                std::ops::ControlFlow::Continue(())
            }
        }
    }

    mod rewrite {
        use gix_error::{ErrorExt, Result, ResultExt, message};

        use crate::{
            index_as_worktree::{Change, EntryStatus},
            index_as_worktree_with_renames::Entry,
        };
        use bstr::BStr;
        use gix_diff::rewrites::tracker::ChangeKind;
        use gix_dir::entry::Kind;
        use gix_filter::pipeline::convert::ToGitOutcome;
        use gix_hash::oid;
        use gix_object::tree::EntryMode;
        use std::io::ErrorKind;
        use std::{io::Read, path::Path};

        #[derive(Clone)]
        pub enum ModificationOrDirwalkEntry<'index, T, U>
        where
            T: Clone,
            U: Clone,
        {
            Modification(crate::index_as_worktree::Record<'index, T, U>),
            DirwalkEntry {
                /// The blob ID of the file's filtered contents or the symlink target. The blob need not exist
                /// in the object database. If hashing is inapplicable or a failure to access the file can be skipped,
                /// this is `None` and the entry is reported without rewrite tracking.
                id: Option<gix_hash::ObjectId>,
                entry: gix_dir::Entry,
                collapsed_directory_status: Option<gix_dir::entry::Status>,
            },
        }

        impl<T: Clone, U: Clone> ModificationOrDirwalkEntry<'_, T, U> {
            pub(super) fn try_track(
                self,
                tracker: &mut gix_diff::rewrites::Tracker<Self>,
                location: &BStr,
            ) -> Option<Self> {
                if matches!(self, Self::DirwalkEntry { id: None, .. }) {
                    // Similarity scoring would reopen a file we could not hash.
                    return Some(self);
                }
                tracker.try_push_change(self, location)
            }
        }

        impl<T, U> gix_diff::rewrites::tracker::Change for ModificationOrDirwalkEntry<'_, T, U>
        where
            T: Clone,
            U: Clone,
        {
            fn id(&self) -> Option<&oid> {
                match self {
                    ModificationOrDirwalkEntry::Modification(m) => {
                        (!m.entry.id.is_null()).then_some(m.entry.id.as_ref())
                    }
                    ModificationOrDirwalkEntry::DirwalkEntry { id, .. } => id.as_deref(),
                }
            }

            fn kind(&self) -> ChangeKind {
                match self {
                    ModificationOrDirwalkEntry::Modification(m) => match &m.status {
                        EntryStatus::Conflict { .. } | EntryStatus::IntentToAdd | EntryStatus::NeedsUpdate(_) => {
                            ChangeKind::Modification
                        }
                        EntryStatus::Change(c) => match c {
                            Change::Removed => ChangeKind::Deletion,
                            Change::Type { .. } | Change::Modification { .. } | Change::SubmoduleModification(_) => {
                                ChangeKind::Modification
                            }
                        },
                    },
                    ModificationOrDirwalkEntry::DirwalkEntry { .. } => ChangeKind::Addition,
                }
            }

            fn entry_mode(&self) -> EntryMode {
                match self {
                    ModificationOrDirwalkEntry::Modification(c) => c.entry.mode.to_tree_entry_mode(),
                    ModificationOrDirwalkEntry::DirwalkEntry { entry, .. } => entry.disk_kind.map(|kind| {
                        match kind {
                            Kind::Untrackable => {
                                // Trees are never tracked for rewrites, so we 'pretend'.
                                gix_object::tree::EntryKind::Tree
                            }
                            Kind::File => gix_object::tree::EntryKind::Blob,
                            Kind::Symlink => gix_object::tree::EntryKind::Link,
                            Kind::Repository | Kind::Directory => gix_object::tree::EntryKind::Tree,
                        }
                        .into()
                    }),
                }
                .unwrap_or(gix_object::tree::EntryKind::Blob.into())
            }
        }

        /// `None` means hashing was unavailable or inapplicable. It cannot establish identity;
        /// blob similarity still requires available content from the worktree.
        #[expect(clippy::too_many_arguments)]
        pub(super) fn calculate_worktree_id(
            object_hash: gix_hash::Kind,
            worktree_root: &Path,
            disk_kind: Option<gix_dir::entry::Kind>,
            rela_path: &BStr,
            filter: &mut gix_filter::Pipeline,
            attrs: &mut gix_worktree::Stack,
            objects: &dyn gix_object::Find,
            buf: &mut Vec<u8>,
            interrupted: impl Fn() -> bool,
        ) -> Result<Option<gix_hash::ObjectId>> {
            let Some(kind) = disk_kind else {
                return Ok(None);
            };

            Ok(Some(match kind {
                Kind::Untrackable => {
                    // Go along with unreadable files, they are passed along without rename tracking.
                    return Ok(None);
                }
                Kind::File => {
                    let platform = attrs.at_entry(rela_path, None, objects).or_raise(|| {
                        message!("Failed to change the attribute context for worktree path {rela_path:?}")
                    })?;
                    let rela_path = gix_path::from_bstr(rela_path)?;
                    let file_path = worktree_root.join(rela_path.as_ref());
                    let file = match std::fs::File::open(&file_path) {
                        Ok(f) => f,
                        Err(err)
                            if matches!(
                                err.kind(),
                                ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::Interrupted
                            ) =>
                        {
                            gix_trace::debug!(
                                ?file_path,
                                ?err,
                                "ignoring worktree file as it can't be read for hashing"
                            );
                            return Ok(None);
                        }
                        Err(err) => {
                            return Err(err.and_raise(message!(
                                "Could not open worktree file \"{}\" for reading",
                                file_path.display()
                            )));
                        }
                    };
                    let out = filter
                        .convert_to_git(
                            file,
                            rela_path.as_ref(),
                            &mut |_path, attrs| {
                                platform.matching_attributes(attrs);
                            },
                            &mut |_buf| Ok(None),
                        )
                        .or_raise(|| message!("Could not convert worktree file {rela_path:?} to Git format"))?;
                    match out {
                        ToGitOutcome::Unchanged(mut file) => {
                            // The path may have been removed or replaced since opening the file.
                            let file_size = match file.metadata() {
                                Ok(metadata) => metadata.len(),
                                // `ERROR_INVALID_FUNCTION`: opening a file named `nul` opens the `NUL` device instead,
                                // which has no metadata. Git lists such a file as untracked as well.
                                Err(err) if cfg!(windows) && err.raw_os_error() == Some(1) => {
                                    gix_trace::debug!(
                                        ?file_path,
                                        ?err,
                                        "ignoring worktree file as it can't be read for hashing"
                                    );
                                    return Ok(None);
                                }
                                Err(err) => {
                                    return Err(err.and_raise(message!(
                                        "Could not read metadata for worktree file \"{}\"",
                                        file_path.display()
                                    )));
                                }
                            };
                            gix_object::compute_stream_hash(
                                object_hash,
                                gix_object::Kind::Blob,
                                &mut file,
                                file_size,
                                &mut gix_utils::progress::Discard,
                                interrupted,
                            )
                            .or_raise(|| message!("Could not hash worktree file \"{}\"", file_path.display()))?
                        }
                        ToGitOutcome::Buffer(buf) => gix_object::compute_hash(object_hash, gix_object::Kind::Blob, buf)
                            .or_raise(|| message!("Could not hash worktree file \"{}\"", file_path.display()))?,
                        ToGitOutcome::Process(mut stream) => {
                            buf.clear();
                            stream.read_to_end(buf).or_raise(|| {
                                message!("Could not read filtered worktree file \"{}\"", file_path.display())
                            })?;
                            gix_object::compute_hash(object_hash, gix_object::Kind::Blob, buf)
                                .or_raise(|| message!("Could not hash worktree file \"{}\"", file_path.display()))?
                        }
                    }
                }
                Kind::Symlink => {
                    let path = worktree_root.join(gix_path::from_bstr(rela_path)?);
                    let target = gix_path::into_bstr(
                        std::fs::read_link(&path)
                            .or_raise(|| message!("Could not read worktree link \"{}\"", path.display()))?,
                    )?;
                    gix_object::compute_hash(object_hash, gix_object::Kind::Blob, &target)
                        .or_raise(|| message!("Could not hash worktree link \"{}\"", path.display()))?
                }
                Kind::Directory | Kind::Repository => return Ok(None),
            }))
        }

        #[inline]
        pub(super) fn change_to_entry<'index, T, U>(
            change: ModificationOrDirwalkEntry<'index, T, U>,
            entries: &'index [gix_index::Entry],
        ) -> Entry<'index, T, U>
        where
            T: Clone,
            U: Clone,
        {
            match change {
                ModificationOrDirwalkEntry::Modification(r) => Entry::Modification {
                    entries,
                    entry: r.entry,
                    entry_index: r.entry_index,
                    rela_path: r.relative_path,
                    status: r.status,
                },
                ModificationOrDirwalkEntry::DirwalkEntry {
                    id: _,
                    entry,
                    collapsed_directory_status,
                } => Entry::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                },
            }
        }
    }
}
