use std::{borrow::Cow, io::Write, path::Path};

use gix_error::{Message, Result, ResultExt, bail, message, not_found};

use crate::{
    FullNameRef, Namespace, Target, file,
    store_impl::packed::{self, Edit, decode::Peeled},
    transaction::{Change, RefEdit},
};

/// Access and instantiation
impl packed::Transaction {
    pub(crate) fn new_from_pack_and_lock(
        buffer: Option<file::packed::SharedBufferSnapshot>,
        lock: gix_lock::File,
        precompose_unicode: bool,
        namespace: Option<Namespace>,
    ) -> Self {
        packed::Transaction {
            buffer,
            lock,
            precompose_unicode,
            namespace,
        }
    }
}

/// The original snapshot for loose-ref checks and the closed lock held until commit or rollback.
#[derive(Debug)]
pub(crate) struct Prepared {
    buffer: Option<file::packed::SharedBufferSnapshot>,
    lock: gix_lock::Marker,
    publish: bool,
}

impl Prepared {
    /// Return the packed references as they were before staging the edits.
    pub fn buffer(&self) -> Option<&packed::Buffer> {
        self.buffer.as_ref().map(|b| &***b)
    }

    /// Publish the staged replacement, or just release the lock for a lookup-only transaction.
    pub fn commit(self) -> Result {
        if self.publish {
            self.lock
                .commit()
                .or_raise(|| message("Could not commit packed refs"))?;
        }
        Ok(())
    }
}

/// Lifecycle
impl packed::Transaction {
    /// Stage applicable `edits`, using `objects` to peel new targets and `sync_method` to sync the
    /// replacement before closing it, if configured.
    /// Object lookup failures include [metadata](gix_error::Error::metadata()) `object_id` (hex text) and `reference`
    /// (name bytes).
    /// Missing objects are classified as not found; lookup errors retain their own classifications.
    pub fn prepare(
        mut self,
        edits: &mut dyn Iterator<Item = RefEdit>,
        objects: &dyn gix_object::Find,
        sync_method: Option<gix_fs::FsyncMethod>,
    ) -> Result<Prepared> {
        let buffer = &self.buffer;
        let mut prepared_edits = Vec::new();
        for mut edit in edits {
            use gix_object::bstr::ByteSlice;
            if self.precompose_unicode {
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
            if let Some(namespace) = &self.namespace {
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
        let publish = !edits.is_empty();
        if publish {
            self.write(&mut edits)?;
            if let Some(method) = sync_method {
                self.lock
                    .with_mut(|file| gix_fs::sync(file, method))
                    .or_raise(|| message("Could not sync packed refs"))?;
            }
        }
        Ok(Prepared {
            buffer: self.buffer,
            lock: self
                .lock
                .close()
                .or_raise(|| message("Could not close packed reference lock"))?,
            publish,
        })
    }

    fn write(&mut self, edits: &mut [Edit]) -> Result {
        // Buffer writes to avoid a syscall (and tempfile registry round-trip) per record.
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, &mut self.lock);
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

/// Convert this buffer to be used as the basis for a transaction.
pub(crate) fn buffer_into_transaction(
    buffer: file::packed::SharedBufferSnapshot,
    lock_mode: gix_lock::acquire::Fail,
    precompose_unicode: bool,
    namespace: Option<Namespace>,
    shared_repository_permissions: gix_fs::SharedPermissions,
) -> Result<packed::Transaction> {
    let lock = gix_lock::File::acquire(&buffer.path, lock_mode, None, shared_repository_permissions, None)?;
    Ok(packed::Transaction::new_from_pack_and_lock(
        Some(buffer),
        lock,
        precompose_unicode,
        namespace,
    ))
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
        let mut transaction = store.packed_transaction(Fail::Immediately)?;
        // A socket accepts the staged contents but rejects fsync.
        let (socket, _peer) = UnixStream::pair()?;
        transaction.lock.with_mut(|file| {
            *file = File::from(OwnedFd::from(socket));
            Ok(())
        })?;
        let mut edits = std::iter::once(RefEdit::delete("refs/heads/topic".try_into()?, PreviousValue::Any));
        let err = transaction
            .prepare(&mut edits, &gix_object::find::Never, store.sync_method)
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
        Ok(())
    }

    #[test]
    fn deletion_without_packed_refs_succeeds_after_lock_acquisition() -> gix_error::TestResult {
        let dir = gix_testtools::tempfile::tempdir()?;
        let store = file::Store::at(dir.path().to_owned(), gix_hash::Kind::Sha1);
        let mut edits = std::iter::once(RefEdit::delete("refs/heads/topic".try_into()?, PreviousValue::Any));

        let transaction = store.packed_transaction(Fail::Immediately)?.prepare(
            &mut edits,
            &gix_object::find::Never,
            store.sync_method,
        )?;
        assert!(
            store.packed_refs_lock_path().is_file(),
            "the transaction keeps the lock after preparing the deletion"
        );
        transaction.commit()?;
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
