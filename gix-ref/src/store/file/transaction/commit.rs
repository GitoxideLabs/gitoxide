use gix_error::{ErrorExt, Message, Result, ResultExt, message};

use crate::{
    Target,
    store_impl::file::{
        Store, Transaction,
        transaction::{Edit, PackedRefs},
    },
    transaction::{Change, LogChange, RefEdit, RefLog},
};

impl Transaction<'_, '_> {
    /// Make all [prepared][Transaction::prepare()] permanent and return the performed edits which represent the current
    /// state of the affected refs in the ref store in that instant. Please note that the obtained edits may have been
    /// adjusted to contain more dependent edits or additional information.
    /// `committer` is used in the reflog and only if the reflog is actually written, which is why it is optional. Please note
    /// that if `None` is passed and the reflog needs to be written, the operation will be aborted late and a few refs may have been
    /// successfully committed already, making clear the non-atomic nature of multi-file edits.
    ///
    /// On error the transaction may have been performed partially, depending on the nature of the error, and no attempt to roll back
    /// partial changes is made.
    ///
    /// In this stage, we perform the following operations:
    ///
    /// * update the reflog, resolving symbolic targets just before publication and skipping dangling targets
    /// * move updated refs into place
    /// * delete reflogs and empty parent directories
    /// * publish the prepared `packed-refs` file if it changed
    /// * delete their corresponding reference (if applicable)
    ///   along with empty parent directories
    ///
    /// Note that transactions will be prepared automatically as needed.
    /// Per-reference failures include [metadata](gix_error::Error::metadata()) `reference` (bytes), the affected name.
    /// A missing reflog identity is identifiable as [`file::log::create_or_update::MissingCommitter`](crate::file::log::create_or_update::MissingCommitter).
    pub fn commit<'a>(self, committer: impl Into<Option<gix_actor::SignatureRef<'a>>>) -> Result<Vec<RefEdit>> {
        self.commit_inner(committer.into())
    }

    /// Per-reference failures include [metadata](gix_error::Error::metadata()) `reference` (bytes), the affected name.
    fn commit_inner(self, committer: Option<gix_actor::SignatureRef<'_>>) -> Result<Vec<RefEdit>> {
        let mut updates = self.updates.expect("BUG: must call prepare before commit");
        let delete_loose_refs = matches!(
            self.packed_refs,
            PackedRefs::DeletionsAndNonSymbolicUpdatesRemoveLooseSourceReference(_)
        );

        // Perform updates first so live commits remain referenced
        for change in &mut updates {
            assert!(!change.update.deref, "Deref mode is turned into splits and turned off");
            match &change.update.change {
                // reflog first, then reference
                Change::Update { log, new, .. } => {
                    if change.needs_reflog {
                        self.store.write_reflog_entry(change, new, log, committer)?;
                    }
                    // Keep the lock until packed refs are published and the loose source can be deleted.
                    if log.mode == RefLog::Only || (delete_loose_refs && matches!(new, Target::Object(_))) {
                        continue;
                    }
                    if let Some(Err(err)) = change.lock.take().map(gix_lock::Marker::commit) {
                        // TODO: when Kind::IsADirectory becomes stable, use that.
                        let err = if err.instance.resource_path().is_dir() {
                            gix_fs::dir::remove::empty_depth_first(err.instance.resource_path())
                                .map_err(std::io::Error::other)
                                .and_then(|_| err.instance.commit().map_err(|err| err.error))
                                .err()
                        } else {
                            Some(err.error)
                        };

                        if let Some(err) = err {
                            return Err(err.and_raise(
                                Message::new("Could not commit reference").with("reference", change.name()),
                            ));
                        }
                    }
                }
                Change::Delete { .. } => {}
            }
        }

        for change in &mut updates {
            let (reflog_root, relative_name) = self.store.reflog_base_and_relative_path(change.update.name.as_ref())?;
            match &change.update.change {
                Change::Update { .. } => {}
                Change::Delete { .. } => {
                    // Reflog deletion happens first in case it fails a ref without log is less terrible than
                    // a log without a reference.
                    let reflog_path = reflog_root.join(relative_name);
                    if let Err(err) = std::fs::remove_file(&reflog_path) {
                        if err.kind() != std::io::ErrorKind::NotFound {
                            return Err(
                                err.and_raise(Message::new("Could not delete reflog").with("reference", change.name()))
                            );
                        }
                    } else {
                        gix_fs::dir::remove::empty_upward_until_boundary(
                            reflog_path.parent().expect("never without parent"),
                            &reflog_root,
                        )
                        .ok();
                    }
                }
            }
        }

        // A concurrent packer must not re-pack a loose reference between publication and deletion.
        let _packed_refs_lock = if let Some(t) = self.packed_transaction {
            let lock = t
                .commit()
                .or_raise(|| message("Could not commit packed-ref transaction"))?;
            // Always refresh ourselves right away to avoid races. We ignore errors as there may be many reasons this fails, and it's not
            // critical to be done here. In other words, the pack may be refreshed at a later time and then it might work.
            self.store.force_refresh_packed_buffer().ok();
            Some(lock)
        } else {
            None
        };

        for change in &mut updates {
            let take_lock_and_delete = match &change.update.change {
                Change::Update {
                    log: LogChange { mode, .. },
                    new,
                    ..
                } => delete_loose_refs && *mode == RefLog::AndReference && matches!(new, Target::Object(_)),
                Change::Delete { log: mode, .. } => *mode == RefLog::AndReference,
            };
            if take_lock_and_delete {
                let lock = change.lock.take();
                let reference_path = self.store.reference_path(change.update.name.as_ref())?;
                if let Err(err) = std::fs::remove_file(reference_path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(
                        err.and_raise(Message::new("Could not delete reference").with("reference", change.name()))
                    );
                }
                drop(lock);
            }
        }
        Ok(updates.into_iter().map(|edit| edit.update).collect())
    }
}

impl Store {
    fn write_reflog_entry(
        &self,
        edit: &Edit,
        new: &Target,
        log: &LogChange,
        committer: Option<gix_actor::SignatureRef<'_>>,
    ) -> Result {
        let Some(new_oid) = self.reflog_oid(new).or_raise(|| {
            Message::new("Could not resolve new reference for reflog").with("reference", edit.update.name.as_bstr())
        })?
        else {
            return Ok(());
        };
        self.reflog_create_or_append(
            edit.update.name.as_ref(),
            edit.previous_oid,
            &new_oid,
            committer,
            log.message.as_ref(),
            log.force_create_reflog,
        )
        .or_raise(|| Message::new("Could not update reflog").with("reference", edit.update.name.as_bstr()))
    }
}
