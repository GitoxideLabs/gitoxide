//! Changes between the index and the worktree along with optional rename tracking.
mod types;
pub use types::{Context, DirwalkContext, Entry, Options, Outcome, RewriteSource, Sorting, Summary, VisitEntry};

#[doc(hidden)]
pub use function::index_as_worktree_with_dirwalk_preparation;
pub use function::track_rewrites;
mod recorder;
pub use recorder::Recorder;

pub(super) mod function {
    use gix_error::{Exn, ExnResult, Result};
    use std::{
        borrow::Cow,
        ops::ControlFlow,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
    };

    use bstr::ByteSlice;
    use gix_dir::walk::DirectoryCache;
    use gix_error::{
        Class, Error, ErrorExt, Message, ResultExt, ThreadResultExt, bail, cancelled, message, validation,
    };
    use gix_worktree::stack::State;

    use crate::{
        index_as_worktree::traits::{CompareBlobs, SubmoduleStatus},
        index_as_worktree_with_renames::{
            Context, DirwalkContext, Entry, Options, Outcome, RewriteSource, VisitEntry,
            function::rewrite::ModificationOrDirwalkEntry,
        },
    };

    /// Similar to [`index_as_worktree(…)`](crate::index_as_worktree()), except that it will automatically
    /// track renames if enabled, while additionally providing information about untracked files
    /// (or more, depending on the configuration).
    /// On Windows, the ordinary status walk follows junctions, as Git for Windows does.
    /// Walks configured for deletion retain the supplied junction policy.
    ///
    /// Failures when checking a path, hashing a rewrite candidate or scoring its similarity go to
    /// [`VisitEntry::visit_entry_error`]. Continuing omits that entry from the results.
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
    ///     - Supplies resources for index modification checks and traversal. If its cache combines
    ///       attributes and ignores, an enabled directory walk gets an ignore-only copy. The owned
    ///       cache is converted to attributes-only to avoid loading ignore rules during attribute lookups.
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
        ctx: Context<'_>,
        should_interrupt: impl Fn() -> bool + Sync,
        options: Options<'_>,
    ) -> Result<Outcome>
    where
        T: Send + Clone,
        U: Send + Clone,
        Find: gix_object::Find + gix_object::FindHeader + Send + Clone,
    {
        index_as_worktree_with_dirwalk_preparation(
            index,
            worktree,
            collector,
            compare,
            submodule,
            objects,
            progress,
            ctx,
            should_interrupt,
            options,
            None,
        )
    }

    /// Like [`index_as_worktree_with_renames()`], with optional directory listing preparation after the tracked scan.
    #[expect(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn index_as_worktree_with_dirwalk_preparation<'index, T, U, Find>(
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
        prepare_cached_listing: Option<
            &mut (dyn FnMut(&crate::DirectoryStats) -> Result<Option<Box<dyn DirectoryCache + Sync>>> + Send),
        >,
    ) -> Result<Outcome>
    where
        T: Send + Clone,
        U: Send + Clone,
        Find: gix_object::Find + gix_object::FindHeader + Send + Clone,
    {
        let collector_stopped = AtomicBool::new(false);
        let interrupted = || collector_stopped.load(Ordering::Relaxed) || should_interrupt();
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
        // The directory walk has its own ignore stack, so attribute lookups on the owned cache
        // can skip loading ignore rules without changing which paths the walk reports.
        let state = ctx.resource_cache.attr_stack.state_mut();
        if let State::AttributesAndIgnoreStack { attributes, .. } = state {
            *state = State::AttributesStack(std::mem::take(attributes));
        }
        gix_parallel::threads(|scope| -> Result<Outcome> {
            let (tx, rx) = std::sync::mpsc::channel();
            let (stats_tx, stats_rx) = (options.dirwalk.is_some() && prepare_cached_listing.is_some())
                .then(std::sync::mpsc::channel)
                .unzip();
            let entries = &index.entries()[index
                .prefixed_entries_range(ctx.pathspec.common_prefix())
                .unwrap_or(0..index.entries().len())];
            let walk_pathspec = options.dirwalk.is_some().then(|| ctx.pathspec.clone());

            let tracked_modifications_outcome = gix_parallel::build_thread()
                .name("gix_status::index_as_worktree".into())
                .spawn_scoped(
                    scope,
                    gix_trace::in_thread({
                        let mut collect = tracked_modifications::Delegate { tx: tx.clone() };
                        let objects = objects.clone();
                        let stack = ctx.resource_cache.attr_stack.clone();
                        let filter = ctx.resource_cache.filter.worktree_filter.clone();
                        move || {
                            let stats = stats_tx
                                .as_ref()
                                .map(|_| gix_parallel::Mutable::<crate::DirectoryStats>::default());
                            let outcome = crate::index_as_worktree::function::index_as_worktree_inner(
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
                                    fsmonitor: ctx.fsmonitor,
                                },
                                interrupted,
                                tracked_file_modifications,
                                stats.as_ref(),
                            )?;
                            if let Some((tx, stats)) = stats_tx.zip(stats) {
                                let stats = stats.into_inner();
                                gix_trace::debug!(
                                    observed_directories = stats.0.len(),
                                    "collected live directory metadata during tracked status"
                                );
                                let _ = tx.send(stats);
                            }
                            Ok(outcome)
                        }
                    }),
                )
                .or_raise(|| message("Failed to spawn index-worktree status thread"))?;

            let walk_outcome = options
                .dirwalk
                .map(|mut dirwalk_options| {
                    if dirwalk_options.for_deletion.is_none() {
                        dirwalk_options.junctions = gix_fs::symlink::Junctions::Allow;
                    }
                    dirwalk_options.allow_untyped_untracked &=
                        options.rewrites.is_none() || options.rewrites_tracked_only;
                    gix_parallel::build_thread()
                        .name("gix_status::dirwalk".into())
                        .spawn_scoped(
                            scope,
                            gix_trace::in_thread({
                                let tx = tx.clone();
                                let DirwalkContext {
                                    git_dir_realpath,
                                    current_dir,
                                    ignore_case_index_lookup,
                                    cached_listing,
                                    observer,
                                } = ctx.dirwalk;
                                let mut collect = dirwalk::Delegate {
                                    tx,
                                    interrupted,
                                    observer,
                                };
                                let objects = objects.clone();
                                let mut excludes = excludes;
                                let mut pathspec = walk_pathspec.expect("a directory walk needs a pathspec");
                                let mut pathspec_attr_stack = pathspec
                                    .patterns()
                                    .any(|p| !p.attributes.is_empty())
                                    .then(|| ctx.resource_cache.attr_stack.clone());
                                move || {
                                    let lookup = ignore_case_index_lookup.map(|(lookup, mode)| {
                                        if dirwalk_options.ignore_case
                                            && mode == gix_index::accelerate::Mode::Eager
                                            && !interrupted()
                                        {
                                            lookup.prepare_all();
                                        }
                                        lookup
                                    });
                                    let prepared = if let Some((rx, prepare)) = stats_rx.zip(prepare_cached_listing) {
                                        let Ok(stats) = rx.recv() else { return Ok(None) };
                                        let prepared = prepare(&stats)?;
                                        if prepared.is_some() {
                                            collect.observer = None;
                                        }
                                        prepared
                                    } else {
                                        None
                                    };
                                    gix_dir::walk(
                                        worktree,
                                        gix_dir::walk::Context {
                                            git_dir_realpath,
                                            current_dir,
                                            index,
                                            ignore_case_index_lookup: lookup,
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
                                            cached_listing: prepared
                                                .as_deref()
                                                .or(cached_listing)
                                                .map(|cache| cache as &dyn DirectoryCache),
                                        },
                                        dirwalk_options,
                                        &mut collect,
                                    )
                                    .map(Some)
                                }
                            }),
                        )
                        .or_raise(|| message("Failed to spawn directory-walk thread"))
                })
                .transpose();

            let walk_outcome = match walk_outcome {
                Ok(handle) => handle,
                Err(err) => {
                    collector_stopped.store(true, Ordering::Relaxed);
                    drop(rx);
                    let tracked_error = tracked_modifications_outcome
                        .join()
                        .or_panic_error("Tracked-file status worker")
                        .err()
                        .filter(|error| !error.is_cancelled());
                    return Err(combine_scan_errors(
                        [Some(err), None, tracked_error],
                        should_interrupt(),
                    ));
                }
            };
            drop(tx);

            let rewrite_outcome = match collect_rewrites(
                index,
                worktree,
                rx.into_iter().map(|event| match event {
                    Event::EntryError(err) => Err(err),
                    Event::IndexEntry(record) => Ok(Entry::Modification {
                        entries,
                        entry: record.entry,
                        entry_index: record.entry_index,
                        rela_path: record.relative_path,
                        status: record.status,
                    }),
                    Event::DirEntry(entry, collapsed_directory_status) => Ok(Entry::DirectoryContents {
                        entry,
                        collapsed_directory_status,
                    }),
                }),
                collector,
                &mut ctx.resource_cache,
                &objects,
                interrupted,
                options.rewrites.is_none(),
                options.rewrites,
                options.rewrites_tracked_only,
                options.sorting,
            ) {
                Ok(ControlFlow::Continue(outcome)) => Ok(outcome),
                Ok(ControlFlow::Break(())) => {
                    collector_stopped.store(true, Ordering::Relaxed);
                    Err(cancelled("Interrupted").raise())
                }
                Err(err) => Err(err),
            };

            // Join both before returning an error so the scope cannot rethrow an unjoined worker panic.
            let walk_outcome = walk_outcome
                .map(|handle| handle.join().or_panic_error("Directory walk worker"))
                .transpose();
            let tracked_modifications_outcome = tracked_modifications_outcome
                .join()
                .or_panic_error("Tracked-file status worker");
            let (rewrite_outcome, walk_outcome, tracked_modifications_outcome) =
                match (rewrite_outcome, walk_outcome, tracked_modifications_outcome) {
                    (Ok(rewrite), Ok(walk), Ok(tracked)) => (rewrite, walk, tracked),
                    (rewrite, walk, tracked) => {
                        return Err(combine_scan_errors(
                            [rewrite.err(), walk.err(), tracked.err()],
                            interrupted(),
                        ));
                    }
                };

            if emit_sorted(rewrite_outcome.sorted, |entry| collector.visit_entry(entry)).is_break() {
                bail!(cancelled("Interrupted"));
            }

            Ok(Outcome {
                dirwalk: walk_outcome.flatten().map(|t| t.0),
                tracked_file_modification: tracked_modifications_outcome,
                rewrites: rewrite_outcome.rewrites,
            })
        })
    }

    /// Recompute worktree rewrites from already collected status `entries`.
    ///
    /// This performs no directory walk or tracked-file modification checks. The `entries` must contain
    /// only [`Entry::Modification`] and [`Entry::DirectoryContents`], borrowing from `index` where
    /// applicable. Expand any existing rewrites back to their underlying entries first.
    ///
    /// `rewrites` configures rename and copy detection; `None` disables both. Supply the complete
    /// candidate set required by these options, as only supplied sources can participate. Directory
    /// destinations are resolved relative to `worktree`, using the worktree filters, attributes, and
    /// blob diff resources from `resource_cache`, with `objects` providing access to stored objects
    /// and their headers. Rewrite detection uses the same tracker as streaming status.
    ///
    /// To avoid loading ignore rules during attribute lookups, this replaces a combined attribute
    /// and ignore stack in `resource_cache` with an attributes-only stack in place, even if `rewrites`
    /// is `None`. The ignore state is not restored, even if processing later fails.
    ///
    /// Results are delivered to `collector`, buffered and ordered by destination path if `sorting`
    /// is set. Failures to hash or score individual candidates are reported through
    /// [`VisitEntry::visit_entry_error`]. Return `true` from `should_interrupt` to request cancellation.
    /// Cancellation or errors may follow earlier visits, so `collector` must discard partial results.
    #[expect(
        clippy::too_many_arguments,
        reason = "entry recomputation borrows the existing index and diff resources"
    )]
    pub fn track_rewrites<'index, T: Clone, U: Clone>(
        index: &'index gix_index::State,
        worktree: &Path,
        entries: impl IntoIterator<Item = Entry<'index, T, U>>,
        collector: &mut impl VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>,
        resource_cache: &mut gix_diff::blob::Platform,
        objects: &(impl gix_object::Find + gix_object::FindHeader),
        should_interrupt: impl Fn() -> bool,
        rewrites: Option<gix_diff::Rewrites>,
        sorting: Option<super::Sorting>,
    ) -> Result<Option<gix_diff::rewrites::Outcome>> {
        if should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        // The supplied entries already define the candidate set, so there's no need to load ignore
        // rules during attribute lookups for worktree filters and blob comparisons.
        let state = resource_cache.attr_stack.state_mut();
        if let State::AttributesAndIgnoreStack { attributes, .. } = state {
            *state = State::AttributesStack(std::mem::take(attributes));
        }
        let ControlFlow::Continue(outcome) = collect_rewrites(
            index,
            worktree,
            entries.into_iter().map(Ok),
            collector,
            resource_cache,
            objects,
            &should_interrupt,
            false,
            rewrites,
            false,
            sorting,
        )?
        else {
            bail!(cancelled("Interrupted"));
        };
        if emit_sorted(outcome.sorted, |entry| {
            if should_interrupt() {
                ControlFlow::Break(())
            } else {
                collector.visit_entry(entry)
            }
        })
        .is_break()
            || should_interrupt()
        {
            bail!(cancelled("Interrupted"));
        }
        Ok(outcome.rewrites)
    }

    struct RewriteOutcome<'index, T, U> {
        rewrites: Option<gix_diff::rewrites::Outcome>,
        sorted: Vec<Entry<'index, T, U>>,
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "streaming and cached status share the same rewrite resources"
    )]
    fn collect_rewrites<'index, T: Clone, U: Clone>(
        index: &'index gix_index::State,
        worktree: &Path,
        entries: impl IntoIterator<Item = ExnResult<Entry<'index, T, U>, crate::EntryError>>,
        collector: &mut impl VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>,
        resource_cache: &mut gix_diff::blob::Platform,
        objects: &(impl gix_object::Find + gix_object::FindHeader),
        interrupted: impl Fn() -> bool,
        drain_entries_on_interrupt: bool,
        rewrites: Option<gix_diff::Rewrites>,
        rewrites_tracked_only: bool,
        sorting: Option<super::Sorting>,
    ) -> Result<ControlFlow<(), RewriteOutcome<'index, T, U>>> {
        let invalid_entry = || validation("rewrite tracking requires underlying entries, not existing rewrites");
        let stop_delivery = || !drain_entries_on_interrupt && interrupted();
        let visit_entry_error = |collector: &mut dyn VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>,
                                 err: Exn<crate::EntryError>| {
            if interrupted() || err.is_cancelled() {
                Err(err.raise(cancelled("Interrupted")).into())
            } else {
                collector.visit_entry_error(err)
            }
        };
        let mut sorted = Vec::new();
        let mut deliver = |collector: &mut dyn VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>, entry| {
            if sorting.is_some() {
                sorted.push(entry);
                ControlFlow::Continue(())
            } else if stop_delivery() {
                ControlFlow::Break(())
            } else {
                collector.visit_entry(entry)
            }
        };
        let Some(rewrites) = rewrites else {
            for entry in entries {
                let entry = match entry {
                    Ok(_) if stop_delivery() => return Ok(ControlFlow::Break(())),
                    Ok(entry) => entry,
                    Err(err) => {
                        visit_entry_error(collector, err)?;
                        continue;
                    }
                };
                if matches!(entry, Entry::Rewrite { .. }) {
                    bail!(invalid_entry());
                }
                if deliver(collector, entry).is_break() {
                    return Ok(ControlFlow::Break(()));
                }
            }
            return Ok(ControlFlow::Continue(RewriteOutcome { rewrites: None, sorted }));
        };
        let mut tracker = gix_diff::rewrites::Tracker::<ModificationOrDirwalkEntry<'index, T, U>>::new(rewrites);
        let mut filter = resource_cache.filter.worktree_filter.clone();
        let mut attrs = resource_cache.attr_stack.clone();
        let mut checked_paths = crate::SymlinkCheck::new(worktree.to_owned(), gix_fs::symlink::Junctions::Allow);
        let mut buf = Vec::new();
        let mut candidates = Vec::new();
        for entry in entries {
            let (mut change, location) = match entry {
                Ok(_) if interrupted() => return Ok(ControlFlow::Break(())),
                Ok(Entry::Modification {
                    entries,
                    entry,
                    entry_index,
                    rela_path,
                    status,
                }) => {
                    let record = crate::index_as_worktree::Record {
                        entry,
                        entry_index,
                        relative_path: rela_path,
                        status,
                    };
                    let change = if entry.flags.contains(gix_index::entry::Flags::INTENT_TO_ADD) {
                        use crate::index_as_worktree::EntryStatus;
                        let kind = if matches!(record.status, EntryStatus::IntentToAdd) {
                            rewrite::intent_to_add_disk_kind(&mut checked_paths, rela_path)?
                        } else {
                            None
                        };
                        let Some(kind) = kind else {
                            if deliver(
                                collector,
                                rewrite::change_to_entry(ModificationOrDirwalkEntry::Modification { entries, record }),
                            )
                            .is_break()
                            {
                                return Ok(ControlFlow::Break(()));
                            }
                            continue;
                        };
                        ModificationOrDirwalkEntry::DirwalkEntry {
                            id: None,
                            entry: gix_dir::Entry {
                                rela_path: rela_path.into(),
                                status: gix_dir::entry::Status::Untracked,
                                property: None,
                                disk_kind: Some(kind),
                                index_kind: None,
                                pathspec_match: None,
                            },
                            collapsed_directory_status: None,
                            intent_to_add: Some((entries, record)),
                        }
                    } else {
                        ModificationOrDirwalkEntry::Modification { entries, record }
                    };
                    (change, Cow::Borrowed(rela_path))
                }
                Ok(entry @ Entry::DirectoryContents { .. }) if rewrites_tracked_only => {
                    if deliver(collector, entry).is_break() {
                        return Ok(ControlFlow::Break(()));
                    }
                    continue;
                }
                Ok(Entry::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                }) => {
                    let location = Cow::Owned(entry.rela_path.clone());
                    (
                        ModificationOrDirwalkEntry::DirwalkEntry {
                            id: None,
                            entry,
                            collapsed_directory_status,
                            intent_to_add: None,
                        },
                        location,
                    )
                }
                Ok(Entry::Rewrite { .. }) => bail!(invalid_entry()),
                Err(err) => {
                    visit_entry_error(collector, err)?;
                    continue;
                }
            };
            if let ModificationOrDirwalkEntry::DirwalkEntry {
                id,
                entry,
                intent_to_add,
                ..
            } = &mut change
            {
                *id = match rewrite::calculate_worktree_id(
                    index.object_hash(),
                    worktree,
                    entry.disk_kind,
                    entry.rela_path.as_bstr(),
                    &mut filter,
                    &mut attrs,
                    objects,
                    &mut buf,
                    &interrupted,
                ) {
                    Ok(id) => id,
                    Err(err) => {
                        visit_entry_error(
                            collector,
                            err.and_raise_typed(crate::EntryError::at(
                                worktree,
                                entry.rela_path.as_bstr(),
                                intent_to_add.as_ref().map(|(_, record)| record.entry_index),
                                "hash rewrite candidate",
                            )),
                        )?;
                        continue;
                    }
                };
            }
            if sorting.is_some() {
                candidates.push((change, location));
            } else if let Some(change) = change.try_track(&mut tracker, location.as_ref())
                && deliver(collector, rewrite::change_to_entry(change)).is_break()
            {
                return Ok(ControlFlow::Break(()));
            }
        }
        if interrupted() {
            return Ok(ControlFlow::Break(()));
        }
        candidates.sort_by(|a, b| a.1.cmp(&b.1));
        for (change, location) in candidates {
            if let Some(change) = change.try_track(&mut tracker, location.as_ref()) {
                let _ = deliver(collector, rewrite::change_to_entry(change));
            }
        }

        // The tracker invokes both callbacks on this thread, one at a time.
        let visitor = gix_parallel::Mutable::new(collector);
        let mut stopped = false;
        let outcome = tracker
            .emit(
                |dest, src| {
                    let entry = match src {
                        None => rewrite::change_to_entry(dest.change),
                        Some(src) => {
                            let ModificationOrDirwalkEntry::DirwalkEntry {
                                id,
                                entry,
                                collapsed_directory_status,
                                ..
                            } = dest.change
                            else {
                                unreachable!("BUG: only possible destinations are dirwalk entries (additions)");
                            };
                            let source = match src.change {
                                ModificationOrDirwalkEntry::Modification { record, entries } => {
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
                                    ..
                                } => RewriteSource::CopyFromDirectoryEntry {
                                    source_dirwalk_entry: entry.clone(),
                                    source_dirwalk_entry_collapsed_directory_status: *collapsed_directory_status,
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
                    let action = deliver(*gix_parallel::lock(&visitor), entry);
                    stopped |= action.is_break();
                    action
                },
                resource_cache,
                objects,
                |_cb| {
                    // Full-tree copies would need the tracked files omitted by the status scan.
                    gix_trace::debug!("full-tree copy tracking isn't currently supported");
                    Ok::<_, std::io::Error>(())
                },
                Default::default(),
                None,
                |path, change, err| {
                    let entry_index = match change {
                        ModificationOrDirwalkEntry::Modification { record, .. } => Some(record.entry_index),
                        ModificationOrDirwalkEntry::DirwalkEntry { intent_to_add, .. } => {
                            intent_to_add.as_ref().map(|(_, record)| record.entry_index)
                        }
                    };
                    let err = err.and_raise_typed(crate::EntryError::at(
                        worktree,
                        path,
                        entry_index,
                        "score rewrite candidate",
                    ));
                    visit_entry_error(*gix_parallel::lock(&visitor), err)
                },
            )
            .or_raise(|| message("Could not track worktree rewrites"))?;
        if stopped {
            return Ok(ControlFlow::Break(()));
        }
        Ok(ControlFlow::Continue(RewriteOutcome {
            rewrites: Some(outcome),
            sorted,
        }))
    }

    fn emit_sorted<'index, T, U>(
        mut entries: Vec<Entry<'index, T, U>>,
        visit_entry: impl FnMut(Entry<'index, T, U>) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        entries.sort_by(|a, b| a.destination_rela_path().cmp(b.destination_rela_path()));
        entries.into_iter().try_for_each(visit_entry)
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
        EntryError(Exn<crate::EntryError>),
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

            fn visit_entry_error(&mut self, error: gix_error::Exn<crate::EntryError>) -> gix_error::Result<()> {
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

        pub(super) struct Delegate<'index, 'observer, T, U, Interrupt> {
            pub(super) tx: std::sync::mpsc::Sender<Event<'index, T, U>>,
            pub(super) interrupted: Interrupt,
            pub(super) observer: Option<&'observer mut (dyn gix_dir::walk::Delegate + Send)>,
        }

        impl<T, U, Interrupt: Fn() -> bool> gix_dir::walk::Delegate for Delegate<'_, '_, T, U, Interrupt> {
            fn should_interrupt(&self) -> bool {
                (self.interrupted)()
            }

            fn visit_error(
                &mut self,
                path: &std::path::Path,
                operation: gix_dir::walk::Operation<'_>,
                error: gix_error::Error,
            ) -> gix_error::Result<()> {
                use gix_error::ErrorExt;
                self.tx
                    .send(Event::EntryError(error.and_raise_typed(crate::EntryError {
                        path: path.to_owned(),
                        relative_path: operation.relative_path().map(ToOwned::to_owned),
                        entry_index: None,
                        operation: operation.as_str(),
                    })))
                    .ok();
                Ok(())
            }

            fn can_omit_ignored_directories(&self) -> bool {
                true
            }

            fn can_omit_tracked_directories(&self) -> bool {
                true
            }

            fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool {
                self.observer
                    .as_mut()
                    .map_or(default, |observer| observer.can_recurse(entry, default))
            }

            fn emit(&mut self, entry: EntryRef<'_>, collapsed_directory_status: Option<Status>) -> Action {
                // Status never shows untracked entries of untrackable type
                if entry.disk_kind != Some(gix_dir::entry::Kind::Untrackable) {
                    if let Some(observer) = self.observer.as_mut() {
                        observer.emit(entry.clone(), collapsed_directory_status)?;
                    }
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
        use gix_error::{Result, ResultExt, message};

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
        use std::{io::Read, path::Path};

        #[derive(Clone)]
        pub enum ModificationOrDirwalkEntry<'index, T, U>
        where
            T: Clone,
            U: Clone,
        {
            Modification {
                record: crate::index_as_worktree::Record<'index, T, U>,
                entries: &'index [gix_index::Entry],
            },
            DirwalkEntry {
                /// The blob ID of the file's filtered contents or the symlink target. The blob need not exist
                /// in the object database. Entries without an ID bypass rewrite tracking.
                id: Option<gix_hash::ObjectId>,
                entry: gix_dir::Entry,
                collapsed_directory_status: Option<gix_dir::entry::Status>,
                intent_to_add: Option<(
                    &'index [gix_index::Entry],
                    crate::index_as_worktree::Record<'index, T, U>,
                )>,
            },
        }

        impl<T: Clone, U: Clone> ModificationOrDirwalkEntry<'_, T, U> {
            pub(super) fn try_track(
                self,
                tracker: &mut gix_diff::rewrites::Tracker<Self>,
                location: &BStr,
            ) -> Option<Self> {
                if matches!(self, Self::DirwalkEntry { id: None, .. }) {
                    // Similarity scoring could reopen a candidate without an ID.
                    return Some(self);
                }
                tracker.try_push_change(self, location)
            }
        }

        pub(super) fn intent_to_add_disk_kind(check: &mut crate::SymlinkCheck, path: &BStr) -> Result<Option<Kind>> {
            match check
                .verified_path(gix_path::from_bstr(path)?.as_ref())
                .and_then(std::fs::symlink_metadata)
            {
                Ok(metadata) if metadata.is_symlink() => Ok(Some(Kind::Symlink)),
                Ok(metadata) if metadata.is_file() => Ok(Some(Kind::File)),
                Ok(_) => Ok(None),
                Err(err)
                    if crate::stack::is_symlink_step_error(&err)
                        || gix_fs::io_err::is_not_found(err.kind(), err.raw_os_error()) =>
                {
                    Ok(None)
                }
                Err(err) => Err(err).or_raise(|| message!("Could not inspect intent-to-add path {path:?}")),
            }
        }

        impl<T, U> gix_diff::rewrites::tracker::Change for ModificationOrDirwalkEntry<'_, T, U>
        where
            T: Clone,
            U: Clone,
        {
            fn id(&self) -> Option<&oid> {
                match self {
                    ModificationOrDirwalkEntry::Modification { record: m, .. } => {
                        (!m.entry.id.is_null()).then_some(m.entry.id.as_ref())
                    }
                    ModificationOrDirwalkEntry::DirwalkEntry { id, .. } => id.as_deref(),
                }
            }

            fn kind(&self) -> ChangeKind {
                match self {
                    ModificationOrDirwalkEntry::Modification { record: m, .. } => match &m.status {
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
                    ModificationOrDirwalkEntry::Modification { record: c, .. } => c.entry.mode.to_tree_entry_mode(),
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

        /// Return `None` for entries that must be reported without rewrite tracking.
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

            // Windows can enumerate a real file but resolve its name to a DOS device on open.
            #[cfg(windows)]
            if rela_path
                .split(|byte| *byte == b'/')
                .any(|component| gix_worktree::validate::path::component_is_windows_device(component.into()))
            {
                return Ok(None);
            }

            Ok(Some(match kind {
                Kind::File => {
                    let platform = attrs.at_entry(rela_path, None, objects).or_raise(|| {
                        message!("Failed to change the attribute context for worktree path {rela_path:?}")
                    })?;
                    let rela_path = gix_path::from_bstr(rela_path)?;
                    let file_path = worktree_root.join(rela_path.as_ref());
                    let file = std::fs::File::open(&file_path).or_raise(|| message("Could not open worktree file"))?;
                    let out = filter
                        .convert_to_git_with_crlf_check(
                            file,
                            rela_path.as_ref(),
                            &mut |_path, attrs| {
                                platform.matching_attributes(attrs);
                            },
                            &mut |_buf| Ok(None),
                            gix_filter::pipeline::CrlfRoundTripCheck::Skip,
                        )
                        .or_raise(|| message!("Could not convert worktree file {rela_path:?} to Git format"))?;
                    match out {
                        ToGitOutcome::Unchanged(mut file) => {
                            // The path may have been removed or replaced since opening the file.
                            let file_size = file
                                .metadata()
                                .or_raise(|| {
                                    message!("Could not read metadata for worktree file \"{}\"", file_path.display())
                                })?
                                .len();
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
                Kind::Directory | Kind::Repository | Kind::Untrackable => return Ok(None),
            }))
        }

        #[inline]
        pub(super) fn change_to_entry<T, U>(change: ModificationOrDirwalkEntry<'_, T, U>) -> Entry<'_, T, U>
        where
            T: Clone,
            U: Clone,
        {
            match change {
                ModificationOrDirwalkEntry::Modification { record: r, entries }
                | ModificationOrDirwalkEntry::DirwalkEntry {
                    intent_to_add: Some((entries, r)),
                    ..
                } => Entry::Modification {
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
                    intent_to_add: None,
                } => Entry::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                },
            }
        }
    }
}
