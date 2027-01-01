use gix_error::{ResourceExhaustionKind, Result, ResultExt, bail};
use gix_parallel::{self as threading, Mutable};

/// The amount of consecutive items guarded by one lock.
///
/// Siblings are often close to each other in the pack, and workers usually operate on different parts of it. This makes it
/// unlikely that two workers need the same lock, while the locks themselves take a negligible amount of memory.
const ITEMS_PER_LOCK: usize = 1024;

/// Exclusive references to all items of a slice, each of which can be taken once by any thread.
///
/// This is what allows workers to obtain mutable access to individual items of a shared slice by index. An index that is
/// used more than once, or is out of bounds, is an error, so the traversal doesn't rely on the tree being well-formed.
pub(super) struct TakeOnce<'a, T> {
    /// Locks are only held while taking a reference, never while using the item.
    chunks: Vec<Mutable<Vec<Option<&'a mut T>>>>,
}

impl<'a, T> TakeOnce<'a, T> {
    pub(super) fn new(items: &'a mut [T]) -> Result<Self> {
        let allocation_error = || {
            gix_error::resource_exhaustion(
                ResourceExhaustionKind::AllocationFailure,
                "The pack delta tree is too large to traverse in memory",
            )
        };
        let mut chunks = Vec::new();
        chunks
            .try_reserve_exact(items.len().div_ceil(ITEMS_PER_LOCK))
            .or_raise(allocation_error)?;
        for items in items.chunks_mut(ITEMS_PER_LOCK) {
            let mut chunk = Vec::new();
            chunk.try_reserve_exact(items.len()).or_raise(allocation_error)?;
            chunk.extend(items.iter_mut().map(Some));
            chunks.push(Mutable::new(chunk));
        }
        Ok(TakeOnce { chunks })
    }

    /// Return the item at `index`, or an error if there is no such item or if it was taken before.
    pub(super) fn take(&self, index: usize) -> Result<&'a mut T> {
        let item = self
            .chunks
            .get(index / ITEMS_PER_LOCK)
            .and_then(|chunk| threading::lock(chunk).get_mut(index % ITEMS_PER_LOCK)?.take());
        match item {
            Some(item) => Ok(item),
            None => bail!(gix_error::corruption(format!(
                "Delta tree item {index} doesn't exist or has more than one parent"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ITEMS_PER_LOCK, TakeOnce};

    #[test]
    fn each_item_can_be_taken_once() -> gix_testtools::TestResult {
        let len = ITEMS_PER_LOCK + 1;
        let mut items: Vec<_> = (0..len).collect();
        let slots = TakeOnce::new(&mut items)?;
        for index in [0, ITEMS_PER_LOCK - 1, ITEMS_PER_LOCK] {
            let item = slots.take(index)?;
            assert_eq!(*item, index, "the index selects the item across chunk boundaries");
            *item = usize::MAX;
            assert!(
                slots.take(index).expect_err("it was taken already").is_corrupted(),
                "a second reference to the same item is never handed out"
            );
        }
        for index in [len, 2 * ITEMS_PER_LOCK, usize::MAX] {
            assert!(
                slots.take(index).expect_err("it is out of bounds").is_corrupted(),
                "invalid indices don't panic"
            );
        }
        assert_eq!(items[1], 1, "other items are unchanged");
        assert_eq!(items[ITEMS_PER_LOCK], usize::MAX, "changes are made in place");
        Ok(())
    }

    #[test]
    fn no_items() -> gix_testtools::TestResult {
        assert!(TakeOnce::<()>::new(&mut [])?.take(0).is_err());
        Ok(())
    }
}
