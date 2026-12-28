use std::{borrow::Cow, io::Write, path::Path};

use gix_error::{Message, Result, ResultExt, bail, message, not_found};
use gix_lock::tempfile::{
    self, AutoRemove, ContainingDirectory, Handle,
    handle::{Closed, Writable},
};

use crate::{
    FullNameRef, Target, file,
    store_impl::packed::{self, Edit, decode::Peeled},
    transaction::{Change, RefEdit},
};

/// Access and instantiation
impl<'s> packed::Transaction<'s> {
    pub(crate) fn new_from_pack_and_lock(
        store: &'s file::Store,
        buffer: Option<file::packed::SharedBufferSnapshot>,
        lock: gix_lock::Marker,
    ) -> Self {
        packed::Transaction { store, buffer, lock }
    }
}

/// The original snapshot for loose-ref checks and the closed lock held until commit or rollback.
#[derive(Debug)]
pub(crate) struct Prepared {
    buffer: Option<file::packed::SharedBufferSnapshot>,
    // On rollback remove the staged file before releasing the lock to the next writer.
    staged: Option<Handle<Closed>>,
    lock: gix_lock::Marker,
}

impl Prepared {
    /// Return the packed references as they were before staging the edits.
    pub fn buffer(&self) -> Option<&packed::Buffer> {
        self.buffer.as_ref().map(|b| &***b)
    }

    /// Publish any staged replacement and return the lock to hold until loose deletions finish.
    pub fn commit(self) -> Result<gix_lock::Marker> {
        if let Some(staged) = self.staged {
            staged
                .persist(self.lock.resource_path())
                // Drop the recoverable staging handle before unlocking, not when the caller drops the error.
                .map_err(|err| err.error)
                .or_raise(|| message("Could not commit packed refs"))?;
        }
        Ok(self.lock)
    }
}

/// Lifecycle
impl packed::Transaction<'_> {
    /// Stage applicable `edits`, using `objects` to peel new targets and the store's sync policy
    /// to synchronize the replacement before closing it.
    /// Object lookup failures include [metadata](gix_error::Error::metadata()) `object_id` (hex text) and `reference`
    /// (name bytes).
    /// Missing objects are classified as not found; lookup errors retain their own classifications.
    pub fn prepare(self, edits: &mut dyn Iterator<Item = RefEdit>, objects: &dyn gix_object::Find) -> Result<Prepared> {
        self.prepare_with(edits, objects, Self::create_staging_file)
    }

    fn prepare_with(
        self,
        edits: &mut dyn Iterator<Item = RefEdit>,
        objects: &dyn gix_object::Find,
        create_staging_file: impl FnOnce(&Self) -> Result<Handle<Writable>>,
    ) -> Result<Prepared> {
        let buffer = &self.buffer;
        let mut prepared_edits = Vec::new();
        for mut edit in edits {
            use gix_object::bstr::ByteSlice;
            if self.store.precompose_unicode {
                let precomposed = edit
                    .name
                    .0
                    .to_str()
                    .ok()
                    .map(|name| gix_utils::str::precompose_path(Path::new(name).into()));
                if let Some(Cow::Owned(precomposed)) = precomposed {
                    edit.name.0 = gix_path::into_bstr(precomposed)?.into_owned();
                }
            }
            if let Some(namespace) = &self.store.namespace {
                edit.name = namespace.clone().into_namespaced_name(edit.name.as_ref());
            }
            if matches!(edit.change, Change::Delete { .. })
                && buffer.as_ref().is_none_or(|b| b.find(edit.name.as_ref()).is_err())
            {
                continue;
            }
            prepared_edits.push(Edit {
                inner: edit,
                peeled: None,
            });
        }
        let mut edits = prepared_edits;

        let mut buf = Vec::new();
        for edit in &mut edits {
            if let Change::Update {
                new: Target::Object(new),
                ..
            } = edit.inner.change
            {
                let mut next_id = new;
                edit.peeled = loop {
                    let data = objects
                        .try_find(&next_id, &mut buf)
                        .or_raise(|| peel_reference_error(&next_id, edit.inner.name.as_ref()))?;
                    match data {
                        Some(gix_object::Data {
                            kind: gix_object::Kind::Tag,
                            data,
                            object_hash: hash_kind,
                        }) => {
                            next_id = gix_object::TagRefIter::from_bytes(data, hash_kind)
                                .target_id()
                                .or_raise(|| gix_error::message!("Couldn't get target object id from tag {next_id}"))
                                .or_raise(|| peel_reference_error(&next_id, edit.inner.name.as_ref()))?;
                        }
                        Some(_) => {
                            break if next_id == new { None } else { Some(next_id) };
                        }
                        None => {
                            bail!(
                                not_found("Could not peel packed reference: object could not be found")
                                    .with("object_id", next_id.to_string())
                                    .with("reference", edit.inner.name.as_bstr())
                            );
                        }
                    }
                };
            }
        }

        // Deleting the last packed ref still publishes a header-only file. Only a no-op skips the write.
        let staged = if edits.is_empty() {
            None
        } else {
            let mut staged = create_staging_file(&self)?;
            self.write(&mut staged, &mut edits)?;
            if let Some(method) = self.store.sync_method {
                staged
                    .with_mut(|file| gix_fs::sync(file.as_file(), method))
                    .flatten()
                    .or_raise(|| message("Could not sync packed refs"))?;
            }
            Some(
                staged
                    .close()
                    .or_raise(|| message("Could not close staged packed refs"))?,
            )
        };
        Ok(Prepared {
            buffer: self.buffer,
            staged,
            lock: self.lock,
        })
    }

    fn create_staging_file(&self) -> Result<Handle<Writable>> {
        let path = self.lock.resource_path().with_added_extension("new");
        #[cfg(unix)]
        let staged = {
            use std::os::unix::fs::PermissionsExt;
            tempfile::writable_at_with_permissions(
                &path,
                ContainingDirectory::Exists,
                AutoRemove::Tempfile,
                std::fs::Permissions::from_mode(0o666),
            )
        };
        #[cfg(not(unix))]
        let staged = tempfile::writable_at(&path, ContainingDirectory::Exists, AutoRemove::Tempfile);
        let staged = staged.or_raise(|| Message::new("Could not stage packed refs").with("path", path.as_path()))?;
        gix_fs::set_shared_repository_permissions(&path, self.store.shared_repository_permissions)
            .or_raise(|| Message::new("Could not set staged packed refs permissions").with("path", path.as_path()))?;
        Ok(staged)
    }

    fn write(&self, staged: &mut Handle<Writable>, edits: &mut [Edit]) -> Result {
        // Buffer writes to avoid a syscall (and tempfile registry round-trip) per record.
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, staged);
        let mut packed_iter = self.buffer.as_ref().map(|buffer| buffer.iter()).transpose()?;
        // Unchanged LF records are copied verbatim, which avoids re-encoding them.
        let mut refs_sorted = std::iter::from_fn(|| packed_iter.as_mut()?.next_with_record()).peekable();

        edits.sort_by(|l, r| l.inner.name.as_bstr().cmp(r.inner.name.as_bstr()));
        let mut peekable_sorted_edits = edits.iter().peekable();

        // Only new and updated refs are peeled during preparation.
        let header: &[u8] = match self.buffer.as_ref().map(|buffer| &buffer.peeled) {
            Some(Peeled::Unspecified) => b"# pack-refs with: sorted \n",
            Some(Peeled::Partial) => b"# pack-refs with: peeled sorted \n",
            Some(Peeled::Fully) | None => b"# pack-refs with: peeled fully-peeled sorted \n",
        };
        out.write_all(header)
            .or_raise(|| message("Could not write packed refs header"))?;

        loop {
            match (refs_sorted.peek(), peekable_sorted_edits.peek()) {
                (Some(Err(_)), _) => {
                    let err = refs_sorted.next().expect("next").expect_err("err");
                    return Err(err);
                }
                (None, None) => {
                    break;
                }
                (Some(Ok(_)), None) => {
                    let (pref, record) = refs_sorted.next().expect("next").expect("no err");
                    write_packed_ref(&mut out, pref, record)
                        .or_raise(|| message("Could not write packed reference"))?;
                }
                (Some(Ok((pref, _))), Some(edit)) => {
                    use std::cmp::Ordering::*;
                    match pref.name.as_bstr().cmp(edit.inner.name.as_bstr()) {
                        Less => {
                            let (pref, record) = refs_sorted.next().expect("next").expect("valid");
                            write_packed_ref(&mut out, pref, record)
                                .or_raise(|| message("Could not write packed reference"))?;
                        }
                        Greater => {
                            let edit = peekable_sorted_edits.next().expect("next");
                            write_edit(&mut out, edit).or_raise(|| message("Could not write packed reference edit"))?;
                        }
                        Equal => {
                            let _pref = refs_sorted.next().expect("next").expect("valid");
                            let edit = peekable_sorted_edits.next().expect("next");
                            write_edit(&mut out, edit).or_raise(|| message("Could not write packed reference edit"))?;
                        }
                    }
                }
                (None, Some(_)) => {
                    let edit = peekable_sorted_edits.next().expect("next");
                    write_edit(&mut out, edit).or_raise(|| message("Could not write packed reference edit"))?;
                }
            }
        }

        out.flush().or_raise(|| message("Could not flush packed refs"))
    }
}

/// The raised error's [metadata](gix_error::Error::metadata()) `object_id` (hex text) and `reference` (name bytes)
/// identify the object and packed reference being peeled.
fn peel_reference_error(object_id: &gix_hash::oid, reference: &FullNameRef) -> Message {
    Message::new("Could not peel packed reference")
        .with("object_id", object_id.to_string())
        .with("reference", reference.as_bstr())
}

fn write_packed_ref(out: &mut dyn std::io::Write, pref: packed::Reference<'_>, record: &[u8]) -> std::io::Result<()> {
    if !record.contains(&b'\r') {
        return out.write_all(record);
    }
    // Git requires LF endings for both reference and peeled lines.
    write!(out, "{} ", pref.target)?;
    out.write_all(pref.name.as_bstr())?;
    out.write_all(b"\n")?;
    if let Some(object) = pref.object {
        writeln!(out, "^{object}")?;
    }
    Ok(())
}

fn write_edit(out: &mut dyn std::io::Write, edit: &Edit) -> std::io::Result<()> {
    match edit.inner.change {
        Change::Delete { .. } => {}
        Change::Update {
            new: Target::Object(target_oid),
            ..
        } => {
            write!(out, "{target_oid} ")?;
            out.write_all(edit.inner.name.as_bstr())?;
            out.write_all(b"\n")?;
            if let Some(object) = edit.peeled {
                writeln!(out, "^{object}")?;
            }
        }
        Change::Update {
            new: Target::Symbolic(_),
            ..
        } => unreachable!("BUG: packed refs cannot contain symbolic refs, catch that in prepare(…)"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use gix_lock::acquire::Fail;

    use crate::{
        file,
        transaction::{PreviousValue, RefEdit},
    };

    #[cfg(unix)]
    #[test]
    fn sync_failure_aborts_preparation_even_when_deleting_the_last_ref() -> gix_error::TestResult {
        use std::{fs::File, os::fd::OwnedFd, os::unix::net::UnixStream};

        let dir = gix_testtools::tempfile::tempdir()?;
        let mut store = file::Store::at(dir.path().to_owned(), gix_hash::Kind::Sha1);
        store.sync_method = Some(gix_fs::FsyncMethod::Fsync { best_effort: false });
        let original = "1111111111111111111111111111111111111111 refs/heads/topic\n";
        std::fs::write(store.packed_refs_path(), original)?;
        let transaction = store.packed_transaction(Fail::Immediately)?;
        // A socket accepts the staged contents but rejects fsync.
        let (socket, _peer) = UnixStream::pair()?;
        let mut edits = std::iter::once(RefEdit::delete("refs/heads/topic".try_into()?, PreviousValue::Any));
        let err = transaction
            .prepare_with(&mut edits, &gix_object::find::Never, |transaction| {
                use gix_error::ResultExt;
                let mut staged = transaction.create_staging_file()?;
                staged
                    .with_mut(|file| *file.as_file_mut() = File::from(OwnedFd::from(socket)))
                    .or_error()?;
                Ok(staged)
            })
            .expect_err("a failed sync must not leave a committable transaction");
        assert_eq!(
            err.to_string(),
            "Could not sync packed refs",
            "the write succeeded but sync failed"
        );
        assert_eq!(
            std::fs::read_to_string(store.packed_refs_path())?,
            original,
            "the old file survives"
        );
        assert!(
            !store.packed_refs_lock_path().try_exists()?,
            "the failed preparation releases its lock"
        );
        assert!(
            !dir.path().join("packed-refs.new").try_exists()?,
            "a failed sync discards the staging file"
        );
        Ok(())
    }

    #[test]
    fn publication_keeps_the_packed_lock_until_loose_deletions_are_done() -> gix_error::TestResult {
        let dir = gix_testtools::tempfile::tempdir()?;
        let store = file::Store::at(dir.path().to_owned(), gix_hash::Kind::Sha1);
        std::fs::write(
            store.packed_refs_path(),
            "1111111111111111111111111111111111111111 refs/heads/topic\n",
        )?;
        let cached = store.cached_packed_buffer()?.expect("packed file exists");
        let mut edits = std::iter::once(RefEdit::delete("refs/heads/topic".try_into()?, PreviousValue::Any));
        let transaction = store
            .packed_transaction(Fail::Immediately)?
            .prepare(&mut edits, &gix_object::find::Never)?;
        assert!(
            !std::ptr::eq(transaction.buffer().expect("locked snapshot"), &**cached),
            "locking reloads even a matching cached snapshot"
        );
        let lock = transaction.commit()?;
        assert!(
            store.try_find("refs/heads/topic")?.is_none(),
            "the packed deletion is published"
        );
        assert!(
            store.packed_transaction(Fail::Immediately).is_err(),
            "another packer cannot restore the loose copy before it is deleted"
        );
        drop(lock);
        assert!(
            !store.packed_refs_lock_path().try_exists()?,
            "finishing the outer transaction releases the lock"
        );
        Ok(())
    }

    #[test]
    fn deletion_without_packed_refs_succeeds_after_lock_acquisition() -> gix_error::TestResult {
        let dir = gix_testtools::tempfile::tempdir()?;
        let store = file::Store::at(dir.path().to_owned(), gix_hash::Kind::Sha1);
        let mut edits = std::iter::once(RefEdit::delete("refs/heads/topic".try_into()?, PreviousValue::Any));

        let transaction = store
            .packed_transaction(Fail::Immediately)?
            .prepare(&mut edits, &gix_object::find::Never)?;
        assert!(
            store.packed_refs_lock_path().is_file(),
            "the transaction keeps the lock after preparing the deletion"
        );
        let lock = transaction.commit()?;
        assert!(
            store.packed_refs_lock_path().is_file(),
            "a no-op publication still excludes packers"
        );
        drop(lock);
        assert!(
            !store.packed_refs_path().try_exists()?,
            "the deletion leaves packed-refs absent"
        );
        assert!(
            !store.packed_refs_lock_path().try_exists()?,
            "the transaction releases the lock"
        );
        Ok(())
    }
}
