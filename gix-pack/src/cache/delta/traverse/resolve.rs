use gix_error::Result;
#[cfg(feature = "parallel")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use gix_error::{OptionExt, ResultExt, bail, corruption, message};
use gix_parallel::{self as threading, OwnShared};
use gix_utils::progress::Progress;

use crate::{
    cache::delta::{
        traverse::{Context, interrupted, util::ItemSliceSync},
        tree::Item,
    },
    data::{
        self, DecodeLimits, EntryRange,
        decode::{decompress_into_vec, try_resize},
    },
};

#[derive(Clone, Copy)]
pub(super) struct DecodeOptions {
    pub(super) object_hash: gix_hash::Kind,
    pub(super) limits: DecodeLimits,
    pub(super) exact_entry_ranges: bool,
}

mod node {
    use crate::cache::delta::{traverse::util::ItemSliceSync, tree::Item};

    /// A node in a delta tree, with exclusive access to its item data.
    pub(crate) struct Node<'a, T: Send> {
        // SAFETY INVARIANT: see Node::new(). That function is the only one used
        // to create or modify these fields.
        item: &'a mut Item<T>,
        child_items: &'a ItemSliceSync<'a, Item<T>>,
    }

    impl<'a, T: Send> Node<'a, T> {
        /// SAFETY: `item.children` must uniquely reference elements in `child_items` that no other live item does.
        /// All child items must uphold the same invariant.
        #[expect(unsafe_code)]
        pub(super) unsafe fn new(item: &'a mut Item<T>, child_items: &'a ItemSliceSync<'a, Item<T>>) -> Self {
            Node { item, child_items }
        }

        /// Return the pack byte range used to resolve this entry's header and compressed data.
        pub fn entry_slice(&self) -> crate::data::EntryRange {
            self.item.offset..self.item.next_offset
        }

        /// Return the data associated with this node.
        pub fn data(&mut self) -> &mut T {
            &mut self.item.data
        }

        /// Return true if this node is a base for other deltas.
        pub fn has_children(&self) -> bool {
            !self.item.children().is_empty()
        }

        pub fn add_children(&mut self, children: impl IntoIterator<Item = u32>) {
            self.item.extend_children(children);
        }

        /// Transform this node into an iterator over its children.
        pub fn into_child_iter(self) -> impl Iterator<Item = Node<'a, T>> + 'a {
            let children = self.child_items;
            #[expect(unsafe_code)]
            self.item.children().iter().map(move |&index| {
                // SAFETY: Tree guarantees that each child index belongs to exactly one parent.
                let item = unsafe { children.get_mut(index as usize) };
                // SAFETY: The child inherits the same uniqueness guarantee.
                unsafe { Node::new(item, children) }
            })
        }
    }
}

use node::Node;

fn attach_ref_delta_children<T: Send>(
    node: &mut Node<'_, T>,
    entry: &data::Entry,
    decompressed: &[u8],
    ref_delta_children: Option<&super::SharedRefDeltaChildren>,
    object_hash: gix_hash::Kind,
) -> Result {
    let Some(ref_delta_children) = ref_delta_children else {
        return Ok(());
    };
    // Avoid hashing every remaining object once all pending ref-deltas have found their bases.
    if threading::lock(ref_delta_children).is_empty() {
        return Ok(());
    }

    let kind = entry.header.as_kind().expect("a fully resolved object has a base kind");
    let id = gix_object::compute_hash(object_hash, kind, decompressed)
        .or_raise(|| message("Failed to hash an object while resolving in-pack ref-deltas"))?;
    if let Some(children) = threading::lock(ref_delta_children).remove(&id) {
        node.add_children(children);
    }
    Ok(())
}

/// A parsed entry and its decompressed bytes, ready to serve as a delta base.
struct ResolvedBase {
    /// The pack entry, with a delta header replaced by its resolved object kind.
    entry: data::Entry,
    /// The pack offset immediately after the entry.
    entry_end: u64,
    /// The fully resolved object bytes.
    bytes: Vec<u8>,
}

/// A resolved base shared by sibling work items.
///
/// [`OwnShared`] uses an `Arc` for parallel builds and an `Rc` otherwise. Once all siblings have released their clones,
/// the task holding the sole reference can use [`OwnShared::try_unwrap()`] to recover the base and reuse its `Vec`
/// allocation as scratch space.
type SharedResolvedBase = OwnShared<ResolvedBase>;

/// A schedulable delta-tree node.
///
/// Work items can move between workers because each [`Node`] grants exclusive access to one item, while siblings
/// share their parent only through an immutable [`SharedResolvedBase`].
struct WorkItem<'a, T: Send> {
    /// The traversal level, with roots at level `0`.
    level: u16,
    /// The exclusive handle to the tree item being resolved.
    node: Node<'a, T>,
    /// The resolved parent's entry and bytes needed to apply this node's delta, or `None` for roots.
    parent: Option<SharedResolvedBase>,
}

/// Resolve all delta trees from a shared, lock-free work-stealing pool.
/// It's `unsafe` as there is safety-constraints on `items` and `child_items`.
///
/// SAFETY: `items` and `child_items` must originate from the same [`crate::cache::delta::Tree`].
#[expect(clippy::too_many_arguments, unsafe_code)]
#[deny(unsafe_op_in_unsafe_fn)]
pub(super) unsafe fn all<T, F, MBFN, R>(
    items: &mut [Item<T>],
    child_items: &ItemSliceSync<'_, Item<T>>,
    thread_limit: Option<usize>,
    num_objects: usize,
    objects: gix_utils::progress::StepShared,
    size: gix_utils::progress::StepShared,
    progress: &dyn Progress,
    resolve: F,
    resolve_data: &R,
    modify_base: MBFN,
    ref_delta_children: Option<super::SharedRefDeltaChildren>,
    decode: DecodeOptions,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result
where
    T: Send,
    R: Send + Sync,
    F: for<'r> Fn(EntryRange, &'r R) -> Option<&'r [u8]> + Send + Clone,
    MBFN: FnMut(&mut T, &dyn Progress, Context<'_>) -> Result + Send + Clone,
{
    let work = items
        .iter_mut()
        .map(|item| {
            // SAFETY: Required from the caller, and each root item is unique.
            #[expect(unsafe_code)]
            let node = unsafe { Node::new(item, child_items) };
            WorkItem {
                level: 0,
                node,
                parent: None,
            }
        })
        .collect::<Vec<_>>();

    #[cfg(feature = "parallel")]
    {
        resolve_parallel(
            gix_parallel::num_threads(thread_limit).min(num_objects),
            work,
            objects,
            size,
            progress,
            resolve,
            resolve_data,
            modify_base,
            ref_delta_children,
            decode,
            should_interrupt,
        )
    }
    #[cfg(not(feature = "parallel"))]
    {
        let _ = thread_limit;
        let _ = num_objects;
        resolve_serial(
            work,
            objects,
            size,
            progress,
            resolve,
            resolve_data,
            modify_base,
            ref_delta_children,
            decode,
            should_interrupt,
        )
    }
}

/// Resolve all work on the current thread using `work` as a LIFO stack.
///
/// `work` initially contains only roots. Resolving a node adds a [`WorkItem`] for each child to the same stack consumed by
/// the loop, so processing continues through dynamically scheduled descendants, including ref-delta children attached
/// during resolution, until both they and the remaining roots are exhausted. LIFO order makes children of the current
/// node run before roots that were already waiting.
#[cfg(not(feature = "parallel"))]
#[expect(clippy::too_many_arguments)]
fn resolve_serial<T, F, MBFN, R>(
    mut work: Vec<WorkItem<'_, T>>,
    objects: gix_utils::progress::StepShared,
    size: gix_utils::progress::StepShared,
    progress: &dyn Progress,
    resolve: F,
    resolve_data: &R,
    mut modify_base: MBFN,
    ref_delta_children: Option<super::SharedRefDeltaChildren>,
    decode: DecodeOptions,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result
where
    T: Send,
    R: Send + Sync,
    F: for<'r> Fn(EntryRange, &'r R) -> Option<&'r [u8]> + Send + Clone,
    MBFN: FnMut(&mut T, &dyn Progress, Context<'_>) -> Result + Send + Clone,
{
    let mut delta_bytes = Vec::new();
    let mut fully_resolved_delta_bytes = Vec::new();
    let mut inflate = gix_zlib::Inflate::default();
    while let Some(task) = work.pop() {
        if should_interrupt() {
            return Err(interrupted());
        }
        resolve_task(
            task,
            &mut delta_bytes,
            &mut fully_resolved_delta_bytes,
            &mut inflate,
            progress,
            &resolve,
            resolve_data,
            &mut modify_base,
            ref_delta_children.as_ref(),
            decode,
            &objects,
            &size,
            |child| work.push(child),
        )?;
    }
    Ok(())
}

/// Resolve work in parallel with per-worker LIFO queues and work stealing.
///
/// Roots start in a shared queue. Each worker prefers children on its own queue, then steals from peer queues, and finally
/// takes another root. This favors completing active trees before starting more roots.
///
/// Newly discovered children are scheduled on the current worker, where idle peers can steal them and help with an active
/// tree. A worker that temporarily finds no task yields while other work is queued or in progress, since it may expose
/// more descendants, and exits only when no work remains.
#[cfg(feature = "parallel")]
#[expect(clippy::too_many_arguments)]
fn resolve_parallel<T, F, MBFN, R>(
    num_threads: usize,
    work: Vec<WorkItem<'_, T>>,
    objects: gix_utils::progress::StepShared,
    size: gix_utils::progress::StepShared,
    progress: &dyn Progress,
    resolve: F,
    resolve_data: &R,
    modify_base: MBFN,
    ref_delta_children: Option<super::SharedRefDeltaChildren>,
    decode: DecodeOptions,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result
where
    T: Send,
    R: Send + Sync,
    F: for<'r> Fn(EntryRange, &'r R) -> Option<&'r [u8]> + Send + Clone,
    MBFN: FnMut(&mut T, &dyn Progress, Context<'_>) -> Result + Send + Clone,
{
    use gix_error::ErrorExt;
    use std::sync::atomic::AtomicUsize;

    if num_threads == 0 {
        return Ok(());
    }
    let roots = crossbeam_deque::Injector::new();
    let remaining = AtomicUsize::new(work.len());
    for task in work {
        roots.push(task);
    }
    let workers: Vec<_> = (0..num_threads).map(|_| crossbeam_deque::Worker::new_lifo()).collect();
    let stealers: Vec<_> = workers.iter().map(crossbeam_deque::Worker::stealer).collect();
    let abort = AtomicBool::new(false);

    gix_parallel::threads(|scope| {
        let mut handles = Vec::with_capacity(num_threads);
        for (tid, worker) in workers.into_iter().enumerate() {
            let result = gix_parallel::build_thread()
                .name(format!("gix-pack.traverse_deltas.{tid}"))
                .spawn_scoped(
                    scope,
                    gix_trace::in_thread({
                        let stealers = &stealers;
                        let roots = &roots;
                        let remaining = &remaining;
                        let abort = &abort;
                        let objects = &objects;
                        let size = &size;
                        let resolve = resolve.clone();
                        let mut modify_base = modify_base.clone();
                        let ref_delta_children = ref_delta_children.clone();
                        move || {
                            // Make sure we never deadlock because a panicking worker can't update `remaining` anymore.
                            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let mut delta_bytes = Vec::new();
                                let mut fully_resolved_delta_bytes = Vec::new();
                                let mut inflate = gix_zlib::Inflate::default();
                                loop {
                                    if abort.load(Ordering::Relaxed) {
                                        return Ok(());
                                    }
                                    if should_interrupt() {
                                        abort.store(true, Ordering::Relaxed);
                                        return Err(interrupted());
                                    }
                                    let Some(task) = steal(&worker, stealers, roots) else {
                                        if remaining.load(Ordering::Acquire) == 0 {
                                            return Ok(());
                                        }
                                        std::thread::yield_now();
                                        continue;
                                    };

                                    let task_result = resolve_task(
                                        task,
                                        &mut delta_bytes,
                                        &mut fully_resolved_delta_bytes,
                                        &mut inflate,
                                        progress,
                                        &resolve,
                                        resolve_data,
                                        &mut modify_base,
                                        ref_delta_children.as_ref(),
                                        decode,
                                        objects,
                                        size,
                                        |child| {
                                            remaining.fetch_add(1, Ordering::Release);
                                            worker.push(child);
                                        },
                                    );
                                    remaining.fetch_sub(1, Ordering::AcqRel);
                                    if let Err(err) = task_result {
                                        abort.store(true, Ordering::Relaxed);
                                        return Err(err);
                                    }
                                }
                            }));
                            if result.is_err() {
                                abort.store(true, Ordering::Relaxed);
                            }
                            result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
                        }
                    }),
                );
            match result {
                Ok(handle) => handles.push(handle),
                Err(err) => {
                    abort.store(true, Ordering::Relaxed);
                    for handle in handles {
                        if let Err(payload) = handle.join() {
                            std::panic::resume_unwind(payload);
                        }
                    }
                    return Err(err.and_raise(message("Failed to spawn thread when switching to work-stealing mode")));
                }
            }
        }

        let mut error = None;
        for handle in handles {
            match handle.join() {
                Ok(Err(err)) if error.is_none() => error = Some(err),
                Ok(_) => {}
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        error.map_or(Ok(()), Err)
    })
}

/// Take local work or steal it from another worker or the shared root queue, in that order.
///
/// Work in peer queues belongs to already active trees and retains shared base buffers. Preferring it advances those
/// trees toward completion and releases their buffers before another root starts a new tree.
#[cfg(feature = "parallel")]
fn steal<T>(
    worker: &crossbeam_deque::Worker<T>,
    stealers: &[crossbeam_deque::Stealer<T>],
    roots: &crossbeam_deque::Injector<T>,
) -> Option<T> {
    if let Some(task) = worker.pop() {
        return Some(task);
    }
    loop {
        let mut retry = false;
        for stealer in stealers {
            match stealer.steal() {
                crossbeam_deque::Steal::Success(task) => return Some(task),
                crossbeam_deque::Steal::Retry => retry = true,
                crossbeam_deque::Steal::Empty => {}
            }
        }
        match roots.steal() {
            crossbeam_deque::Steal::Success(task) => return Some(task),
            crossbeam_deque::Steal::Retry => retry = true,
            crossbeam_deque::Steal::Empty => {}
        }
        if !retry {
            return None;
        }
    }
}

/// Resolve one work item using scratch buffers owned by the calling worker.
///
/// `delta_bytes` holds inflated delta instructions, while `fully_resolved_delta_bytes` receives the object produced by
/// applying them. Passing both by mutable reference preserves their allocations across tasks handled by the same worker.
///
/// A resolved delta that has children moves its output buffer into [`SharedResolvedBase`]. Once the last sibling releases
/// that base, [`OwnShared::try_unwrap()`] can recover its allocation; the largest available delta buffer is retained as
/// `fully_resolved_delta_bytes` for a later task. Root objects deliberately use a task-local buffer instead.
///
/// `push` separates discovering children from scheduling them. This function calls it with each child [`WorkItem`];
/// serial traversal pushes that item onto its `Vec`, while parallel traversal pushes it onto the current worker's deque
/// and updates the shared count of unfinished work.
#[expect(clippy::too_many_arguments)]
fn resolve_task<'a, T, F, MBFN, R>(
    WorkItem {
        level,
        mut node,
        parent,
    }: WorkItem<'a, T>,
    delta_bytes: &mut Vec<u8>,
    fully_resolved_delta_bytes: &mut Vec<u8>,
    inflate: &mut gix_zlib::Inflate,
    progress: &dyn Progress,
    resolve: &F,
    resolve_data: &R,
    modify_base: &mut MBFN,
    ref_delta_children: Option<&super::SharedRefDeltaChildren>,
    decode: DecodeOptions,
    objects: &gix_utils::progress::StepShared,
    size: &gix_utils::progress::StepShared,
    mut push: impl FnMut(WorkItem<'a, T>),
) -> Result
where
    T: Send,
    R: Send + Sync,
    F: for<'r> Fn(EntryRange, &'r R) -> Option<&'r [u8]> + Send,
    MBFN: FnMut(&mut T, &dyn Progress, Context<'_>) -> Result + Send,
{
    let is_root = parent.is_none();
    // Root buffers either become shared bases or are dropped after inspection. Keeping leaf-root allocations out of
    // worker scratch avoids retaining an occasionally huge capacity for the worker's lifetime.
    let mut root_bytes = Vec::new();
    let (entry, entry_end) = if let Some(parent) = parent.as_ref() {
        let base_size = parent.bytes.len();
        let (mut entry, entry_end) = decompress_from_resolver(
            node.entry_slice(),
            base_size,
            delta_bytes,
            inflate,
            resolve,
            resolve_data,
            decode,
        )?;
        let (result_size, instructions) = data::delta::instructions(delta_bytes, base_size)?;
        decode
            .limits
            .workspace_size(&[base_size, delta_bytes.len(), result_size])?;
        try_resize(fully_resolved_delta_bytes, result_size)?;
        data::delta::apply(&parent.bytes, fully_resolved_delta_bytes, instructions)?;
        entry.header = parent.entry.header;
        (entry, entry_end)
    } else {
        decompress_from_resolver(
            node.entry_slice(),
            0,
            &mut root_bytes,
            inflate,
            resolve,
            resolve_data,
            decode,
        )?
    };

    let resolved = ResolvedBase {
        entry,
        entry_end,
        bytes: if is_root {
            root_bytes
        } else {
            std::mem::take(fully_resolved_delta_bytes)
        },
    };
    attach_ref_delta_children(
        &mut node,
        &resolved.entry,
        &resolved.bytes,
        ref_delta_children,
        decode.object_hash,
    )?;
    let has_children = node.has_children();
    inspect(&mut node, level, &resolved, progress, modify_base, objects, size)?;
    let mut reusable = if has_children {
        let resolved = OwnShared::new(resolved);
        for child in node.into_child_iter() {
            push(WorkItem {
                level: level + 1,
                node: child,
                parent: Some(OwnShared::clone(&resolved)),
            });
        }
        None
    } else if is_root {
        None
    } else {
        Some(resolved.bytes)
    };

    // This might be a leaf, while its base buffer now is also exclusively available,
    // and if so, keep the larger buffer.
    if let Some(parent) = parent
        && let Ok(parent) = OwnShared::try_unwrap(parent)
        && reusable
            .as_ref()
            .is_none_or(|reusable| parent.bytes.capacity() > reusable.capacity())
    {
        reusable = Some(parent.bytes);
    }
    if let Some(reusable) = reusable {
        *fully_resolved_delta_bytes = reusable;
    }
    fully_resolved_delta_bytes.clear();
    Ok(())
}

/// Hand one fully resolved node to the caller's inspector and record its progress.
///
/// `modify_base` receives mutable access to the node's associated data and a [`Context`] containing the parsed entry,
/// its end offset, the resolved object bytes, and its delta-tree level. Only a successful inspection increments the
/// object counter and the total number of resolved bytes; inspector errors abort traversal.
fn inspect<T, MBFN>(
    node: &mut Node<'_, T>,
    level: u16,
    resolved: &ResolvedBase,
    progress: &dyn Progress,
    modify_base: &mut MBFN,
    objects: &gix_utils::progress::StepShared,
    size: &gix_utils::progress::StepShared,
) -> Result
where
    T: Send,
    MBFN: FnMut(&mut T, &dyn Progress, Context<'_>) -> Result + Send,
{
    modify_base(
        node.data(),
        progress,
        Context {
            entry: &resolved.entry,
            entry_end: resolved.entry_end,
            decompressed: &resolved.bytes,
            level,
        },
    )
    .or_raise(|| message("One of the object inspectors failed"))?;
    objects.fetch_add(1, Ordering::Relaxed);
    size.fetch_add(resolved.bytes.len(), Ordering::Relaxed);
    Ok(())
}

/// Resolve and decompress one pack entry into `out`, returning its parsed metadata and end offset.
///
/// `resolve` keeps traversal independent of pack storage by borrowing the bytes for `slice` from caller-owned
/// `resolve_data`, such as an in-memory buffer or mapped file. For roots, `base_size` is zero.
fn decompress_from_resolver<F, R>(
    slice: EntryRange,
    base_size: usize,
    out: &mut Vec<u8>,
    inflate: &mut gix_zlib::Inflate,
    resolve: &F,
    resolve_data: &R,
    decode: DecodeOptions,
) -> Result<(data::Entry, u64)>
where
    F: for<'r> Fn(EntryRange, &'r R) -> Option<&'r [u8]> + Send,
{
    let bytes = resolve(slice.clone(), resolve_data).ok_or_raise(|| {
        gix_error::message!(
            "The resolver failed to obtain the pack entry bytes for the entry at {}",
            slice.start
        )
    })?;
    if bytes.len() as u64 > slice.end - slice.start {
        bail!(corruption(
            "Pack entry resolver returned bytes beyond the requested range"
        ));
    }
    let entry = data::Entry::from_bytes(bytes, slice.start, decode.object_hash)?;
    let entry_size = decode.limits.entry_size(&entry)?;
    decode.limits.workspace_size(&[base_size, entry_size])?;
    let consumed = decompress_into_vec(&bytes[entry.header_size()..], inflate, entry_size, out)?;
    let entry_end = entry.data_offset + consumed as u64;
    if decode.exact_entry_ranges && entry_end != slice.end {
        bail!(corruption("The zlib stream ends before the pack entry does"));
    }
    Ok((entry, entry_end))
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use gix_error::Result;

    use gix_utils::progress;

    use crate::{
        cache::delta::{Tree, traverse},
        data,
    };

    #[test]
    fn traversal_buffer_can_be_reused() -> gix_testtools::TestResult {
        let mut out = Vec::new();
        let mut inflate = gix_zlib::Inflate::default();
        for size in [64, 65] {
            let payload = vec![b'A'; size];
            super::decompress_into_vec(&deflate(&payload), &mut inflate, size, &mut out)?;
            assert_eq!(out, payload, "each entry replaces the previous output");
        }
        Ok(())
    }

    #[test]
    fn complete_traversal_rejects_bytes_past_the_stream_end() -> gix_testtools::TestResult {
        let mut pack = Vec::new();
        let offset = append_entry(&mut pack, data::entry::Header::Blob, 1, b"A");
        pack.push(0);
        let mut tree = Tree::with_capacity(1)?;
        tree.add_root(offset, ())?;

        let err = traverse(
            tree,
            &pack,
            Some(1),
            |slice, pack| pack.get(slice.start as usize..slice.end as usize),
            |(), _, _| panic!("an entry with a mismatched boundary must never reach the inspector"),
        )
        .expect_err("a complete traversal requires the stream to fill the entry range");
        assert!(
            err.is_corrupted(),
            "an incorrect boundary in a complete pack is corruption"
        );
        Ok(())
    }

    #[test]
    fn tree_delta_workers_check_limits_before_reserving() -> gix_testtools::TestResult {
        const LARGE_SIZE: u64 = 128;
        let normal = [1, 1, 0x90, 1];
        let large_result = [1, 0x80, 1, 0x90, 1];
        for (declared_size, instructions) in [(LARGE_SIZE, &normal[..]), (large_result.len() as u64, &large_result)] {
            let mut pack = Vec::new();
            let base_offset = append_entry(&mut pack, data::entry::Header::Blob, 1, b"A");
            let distance = pack.len() as u64 - base_offset;
            let delta_offset = append_entry(
                &mut pack,
                data::entry::Header::OfsDelta {
                    base_distance: distance,
                },
                declared_size,
                instructions,
            );
            let mut tree = Tree::with_capacity(2)?;
            tree.add_root(base_offset, ())?;
            tree.add_child(base_offset, delta_offset, ())?;
            tree.set_pack_entries_end_and_resolve_ref_offsets(pack.len() as u64)?;
            let (_, mut children, _) = tree.take_root_child_and_refs();
            let mut child = children.pop().expect("the tree has one leaf delta");
            let children = super::ItemSliceSync::new(&mut children);
            // SAFETY: The leaf delta has no child indices.
            #[expect(unsafe_code)]
            let node = unsafe { super::Node::new(&mut child, &children) };
            let object_hash = gix_hash::Kind::Sha1;
            let parent = super::OwnShared::new(super::ResolvedBase {
                entry: data::Entry::from_bytes(&pack, base_offset, object_hash)?,
                entry_end: delta_offset,
                bytes: vec![b'A'],
            });
            let mut delta_bytes = Vec::new();
            let mut result = Vec::new();
            let err = super::resolve_task(
                super::WorkItem {
                    level: 1,
                    node,
                    parent: Some(parent),
                },
                &mut delta_bytes,
                &mut result,
                &mut Default::default(),
                &progress::Discard,
                &|slice, pack: &Vec<u8>| pack.get(slice.start as usize..slice.end as usize),
                &pack,
                &mut |(), _, _| panic!("oversized output must not reach the inspector"),
                None,
                super::DecodeOptions {
                    object_hash,
                    limits: data::DecodeLimits {
                        max_entry_bytes: Some(16),
                        max_decode_workspace_bytes: Some(16),
                    },
                    exact_entry_ranges: true,
                },
                &Default::default(),
                &Default::default(),
                |_| panic!("a leaf has no children"),
            )
            .expect_err("entry and workspace limits apply during tree traversal");

            assert_eq!(
                err.dominant_class(),
                Some(gix_error::Class::ResourceExhaustion(
                    gix_error::ResourceExhaustionKind::AllocationLimit
                )),
                "the oversized buffer is rejected before allocating"
            );
            assert!(
                delta_bytes.capacity() <= 64,
                "an oversized entry cannot grow the instruction buffer"
            );
            assert!(
                result.capacity() <= 64,
                "an oversized result cannot grow the result buffer"
            );
        }
        Ok(())
    }

    #[test]
    fn tree_root_workspace_limit_checks_inflated_size_before_reserving() -> gix_error::TestResult {
        let mut pack = Vec::new();
        let root = append_entry(&mut pack, data::entry::Header::Blob, 4, b"root");
        let mut out = Vec::new();
        let mut inflate = gix_zlib::Inflate::default();
        for limit in [3, 4] {
            let outcome = super::decompress_from_resolver(
                root..pack.len() as u64,
                0,
                &mut out,
                &mut inflate,
                &|slice, pack: &Vec<u8>| pack.get(slice.start as usize..slice.end as usize),
                &pack,
                super::DecodeOptions {
                    object_hash: gix_hash::Kind::Sha1,
                    limits: data::DecodeLimits {
                        max_decode_workspace_bytes: Some(limit),
                        ..Default::default()
                    },
                    exact_entry_ranges: true,
                },
            );
            if limit == 4 {
                outcome?;
                assert_eq!(out.as_slice(), b"root", "the root fits exactly at its inflated size");
            } else {
                let err = outcome.expect_err("the root does not fit below its inflated size");
                assert_eq!(
                    err.dominant_class(),
                    Some(gix_error::Class::ResourceExhaustion(
                        gix_error::ResourceExhaustionKind::AllocationLimit
                    )),
                    "the root workspace rejection is an allocation limit"
                );
                assert_eq!(out.capacity(), 0, "the root buffer must not grow");
            }
        }
        Ok(())
    }

    #[test]
    fn tree_delta_workspace_limit_checks_both_growth_stages() -> gix_error::TestResult {
        let mut pack = Vec::new();
        let base_offset = append_entry(&mut pack, data::entry::Header::Blob, 1, b"A");
        let delta_offset = append_delta(&mut pack, base_offset, b'B');
        let mut tree = Tree::with_capacity(2)?;
        tree.add_root(base_offset, ())?;
        tree.add_child(base_offset, delta_offset, ())?;
        tree.set_pack_entries_end_and_resolve_ref_offsets(pack.len() as u64)?;
        let (_, mut children, _) = tree.take_root_child_and_refs();
        let mut child = children.pop().expect("the tree has one leaf delta");
        let children = super::ItemSliceSync::new(&mut children);
        let object_hash = gix_hash::Kind::Sha1;
        let parent = super::OwnShared::new(super::ResolvedBase {
            entry: data::Entry::from_bytes(&pack, base_offset, object_hash)?,
            entry_end: delta_offset,
            bytes: vec![b'A'],
        });

        // One byte for the base, four for the full instruction entry, and one for the result.
        for (limit, expected_instruction_len) in [(4, 0), (5, 4), (6, 4)] {
            // SAFETY: The leaf delta has no child indices.
            #[expect(unsafe_code)]
            let node = unsafe { super::Node::new(&mut child, &children) };
            let mut delta_bytes = Vec::new();
            let mut result = Vec::new();
            let mut inspected = false;
            let outcome = super::resolve_task(
                super::WorkItem {
                    level: 1,
                    node,
                    parent: Some(super::OwnShared::clone(&parent)),
                },
                &mut delta_bytes,
                &mut result,
                &mut Default::default(),
                &progress::Discard,
                &|slice, pack: &Vec<u8>| pack.get(slice.start as usize..slice.end as usize),
                &pack,
                &mut |(), _, context| {
                    assert_eq!(context.decompressed, b"B", "the delta result is decoded");
                    inspected = true;
                    Ok(())
                },
                None,
                super::DecodeOptions {
                    object_hash,
                    limits: data::DecodeLimits {
                        max_decode_workspace_bytes: Some(limit),
                        ..Default::default()
                    },
                    exact_entry_ranges: true,
                },
                &Default::default(),
                &Default::default(),
                |_| panic!("a leaf has no children"),
            );

            assert_eq!(delta_bytes.len(), expected_instruction_len, "workspace limit: {limit}");
            if limit == 6 {
                outcome?;
                assert!(inspected, "a delta that fits exactly must reach the inspector");
            } else {
                let err = outcome.expect_err("the delta workspace does not fit");
                assert_eq!(
                    err.dominant_class(),
                    Some(gix_error::Class::ResourceExhaustion(
                        gix_error::ResourceExhaustionKind::AllocationLimit
                    )),
                    "both delta workspace rejections are allocation limits"
                );
                if limit == 4 {
                    assert_eq!(delta_bytes.capacity(), 0, "the instruction buffer must not grow");
                }
                assert_eq!(result.capacity(), 0, "the result buffer must not grow");
                assert!(
                    !inspected,
                    "a delta that exceeds the limit must not reach the inspector"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn traversal_rejects_unreachable_delta_cycles() -> gix_testtools::TestResult {
        for has_root in [false, true] {
            for cycle_len in [1, 2, 3] {
                let mut pack = Vec::new();
                let mut tree = Tree::with_capacity(cycle_len + usize::from(has_root))?;
                if has_root {
                    let root = append_entry(&mut pack, data::entry::Header::Blob, 0, b"");
                    tree.add_root(root, ())?;
                }
                let offsets: Vec<_> = (0..cycle_len)
                    .map(|_| {
                        append_entry(
                            &mut pack,
                            data::entry::Header::RefDelta {
                                base_id: gix_hash::Kind::Sha1.null(),
                            },
                            2,
                            &[0, 0],
                        )
                    })
                    .collect();
                for (index, &offset) in offsets.iter().enumerate() {
                    tree.add_child(offsets[(index + 1) % cycle_len], offset, ())?;
                }
                let err = traverse(
                    tree,
                    &pack,
                    Some(2),
                    |slice, pack| pack.get(slice.start as usize..slice.end as usize),
                    |(), _, _| Ok(()),
                )
                .expect_err("every delta must be inspected, including components without a root");
                assert!(err.is_corrupted(), "an unreachable delta cycle is corrupt pack data");
            }
        }
        Ok(())
    }

    #[test]
    fn traversal_accepts_forward_delta_bases() -> gix_testtools::TestResult {
        let mut pack = Vec::new();
        let child = append_entry(
            &mut pack,
            data::entry::Header::RefDelta {
                base_id: gix_hash::Kind::Sha1.null(),
            },
            2,
            &[0, 0],
        );
        let root = append_entry(&mut pack, data::entry::Header::Blob, 0, b"");
        let mut tree = Tree::with_capacity(2)?;
        tree.add_child(root, child, ())?;
        tree.add_root(root, ())?;
        traverse(
            tree,
            &pack,
            Some(1),
            |slice, pack| pack.get(slice.start as usize..slice.end as usize),
            |(), _, _| Ok(()),
        )?;
        Ok(())
    }

    #[test]
    fn traversal_accepts_reused_progress() -> gix_testtools::TestResult {
        use progress::Count;

        let mut pack = Vec::new();
        let root = append_entry(&mut pack, data::entry::Header::Blob, 0, b"");
        let mut tree = Tree::with_capacity(1)?;
        tree.add_root(root, ())?;
        let object_progress = prodash::progress::Log::new("reused", Some(0));
        object_progress.set(3); // A previous indexing or traversal operation already counted objects.
        let counter = object_progress.counter();
        tree.traverse(
            |slice, pack: &Vec<u8>| pack.get(slice.start as usize..slice.end as usize),
            &pack,
            pack.len() as u64,
            |(), _, _| Ok(()),
            traverse::Options {
                object_progress: Box::new(object_progress),
                size_progress: &mut progress::Discard,
                thread_limit: Some(1),
                should_interrupt: &|| false,
                object_hash: gix_hash::Kind::Sha1,
            },
        )?;
        assert_eq!(
            counter.load(Ordering::Relaxed),
            1,
            "only this traversal's objects are counted"
        );
        Ok(())
    }

    #[test]
    fn traversal_resolves_children_lazily() -> gix_testtools::TestResult {
        let mut pack = Vec::new();
        let root_offset = append_entry(&mut pack, data::entry::Header::Blob, 1, b"A");
        let first_child = append_delta(&mut pack, root_offset, b'B');
        let second_child = append_delta(&mut pack, root_offset, b'C');
        let first_leaf = append_delta(&mut pack, first_child, b'D');
        let second_leaf = append_delta(&mut pack, second_child, b'E');

        let mut tree = Tree::with_capacity(5)?;
        tree.add_root(root_offset, ())?;
        tree.add_child(root_offset, first_child, ())?;
        tree.add_child(root_offset, second_child, ())?;
        tree.add_child(first_child, first_leaf, ())?;
        tree.add_child(second_child, second_leaf, ())?;

        let resolve_calls = AtomicUsize::new(0);
        let calls_at_first_child = AtomicUsize::new(usize::MAX);
        traverse(
            tree,
            &pack,
            Some(1),
            |slice, pack| {
                resolve_calls.fetch_add(1, Ordering::Relaxed);
                pack.get(slice.start as usize..slice.end as usize)
            },
            |(), _progress, context| {
                if context.level == 1 {
                    calls_at_first_child.fetch_min(resolve_calls.load(Ordering::Relaxed), Ordering::Relaxed);
                }
                Ok(())
            },
        )?;

        assert_eq!(
            calls_at_first_child.load(Ordering::Relaxed),
            2,
            "the first child must be inspected before its siblings are materialized"
        );
        Ok(())
    }

    #[test]
    fn traversal_parallelizes_children_of_one_root() -> gix_testtools::TestResult {
        let mut pack = Vec::new();
        let root_offset = append_entry(&mut pack, data::entry::Header::Blob, 1, b"A");
        let child_offsets: Vec<_> = (b'B'..=b'I')
            .map(|byte| append_delta(&mut pack, root_offset, byte))
            .collect();

        let mut tree = Tree::with_capacity(1 + child_offsets.len())?;
        tree.add_root(root_offset, ())?;
        for child_offset in child_offsets {
            tree.add_child(root_offset, child_offset, ())?;
        }

        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);
        traverse(
            tree,
            &pack,
            Some(2),
            |slice, pack| pack.get(slice.start as usize..slice.end as usize),
            |(), _progress, context| {
                if context.level > 0 {
                    let now_active = active.fetch_add(1, Ordering::Relaxed) + 1;
                    max_active.fetch_max(now_active, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(20));
                    active.fetch_sub(1, Ordering::Relaxed);
                }
                Ok(())
            },
        )?;

        let expected = if cfg!(feature = "parallel") { 1 } else { 0 };
        assert!(
            max_active.load(Ordering::Relaxed) > expected,
            "idle workers must help with children of the last remaining root (if in parallel mode)"
        );
        Ok(())
    }

    fn traverse<F, MBFN>(
        tree: Tree<()>,
        pack: &Vec<u8>,
        thread_limit: Option<usize>,
        resolve: F,
        inspect: MBFN,
    ) -> Result
    where
        F: for<'r> Fn(data::EntryRange, &'r Vec<u8>) -> Option<&'r [u8]> + Send + Clone,
        MBFN: FnMut(&mut (), &dyn progress::Progress, traverse::Context<'_>) -> Result + Send + Clone,
    {
        let mut size_progress = progress::Discard;
        tree.traverse(
            resolve,
            pack,
            pack.len() as u64,
            inspect,
            traverse::Options {
                object_progress: Box::new(progress::Discard),
                size_progress: &mut size_progress,
                thread_limit,
                should_interrupt: &|| false,
                object_hash: gix_hash::Kind::Sha1,
            },
        )
        .map(|_| ())
    }

    fn append_delta(pack: &mut Vec<u8>, base_offset: data::Offset, byte: u8) -> data::Offset {
        let delta = [1, 1, 1, byte];
        let offset = pack.len() as data::Offset;
        append_entry(
            pack,
            data::entry::Header::OfsDelta {
                base_distance: offset - base_offset,
            },
            delta.len() as u64,
            &delta,
        )
    }

    fn append_entry(
        pack: &mut Vec<u8>,
        header: data::entry::Header,
        decompressed_size: u64,
        payload: &[u8],
    ) -> data::Offset {
        let offset = pack.len() as data::Offset;
        header
            .write_to(decompressed_size, pack)
            .expect("writing an entry header to memory succeeds");
        pack.extend(deflate(payload));
        offset
    }

    fn deflate(bytes: &[u8]) -> Vec<u8> {
        let mut out = gix_zlib::stream::deflate::Write::new(Vec::new(), gix_zlib::Compression::BEST_SPEED);
        out.write_all(bytes).expect("writing to deflater succeeds");
        out.flush().expect("flushing deflater succeeds");
        out.into_inner()
    }
}
