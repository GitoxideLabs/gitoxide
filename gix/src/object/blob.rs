use crate::{Blob, ObjectDetached};

///
#[cfg(feature = "blob-diff")]
pub mod diff {
    use gix_diff::blob::platform::prepare_diff::Operation;

    use crate::{Result, bstr::ByteSlice};

    /// A platform to keep temporary information to perform line diffs on modified blobs.
    ///
    pub struct Platform<'a> {
        /// The cache holding diffable data related to our blobs.
        pub resource_cache: &'a mut gix_diff::blob::Platform,
    }

    ///
    pub mod lines {
        use crate::bstr::BStr;

        /// A change to a hunk of lines.
        pub enum Change<'a, 'data> {
            /// Lines were added.
            Addition {
                /// The lines themselves without terminator.
                lines: &'a [&'data BStr],
            },
            /// Lines were removed.
            Deletion {
                /// The lines themselves without terminator.
                lines: &'a [&'data BStr],
            },
            /// Lines have been replaced.
            Modification {
                /// The replaced lines without terminator.
                lines_before: &'a [&'data BStr],
                /// The new lines without terminator.
                lines_after: &'a [&'data BStr],
            },
        }
    }

    /// Remove the line terminator that interned lines keep to be diffed like Git does, as [`lines::Change`] documents.
    fn without_terminator(mut line: &crate::bstr::BStr) -> &crate::bstr::BStr {
        if let Some(stripped) = line.strip_suffix(b"\n") {
            line = stripped.as_bstr();
            if let Some(stripped) = line.strip_suffix(b"\r") {
                line = stripped.as_bstr();
            }
        }
        line
    }

    impl Platform<'_> {
        /// Perform a diff on lines between the old and the new version of a blob, passing each hunk of lines to `process_hunk`.
        /// The diffing algorithm is determined by the `diff.algorithm` configuration, or individual diff drivers.
        /// Note that `process_hunk` is not called if one of the involved resources is binary or both are missing,
        /// but that can be determined by introspecting the outcome.
        pub fn lines<FnH>(
            &mut self,
            mut process_hunk: FnH,
        ) -> Result<gix_diff::blob::platform::prepare_diff::Outcome<'_>>
        where
            FnH: FnMut(lines::Change<'_, '_>) -> Result,
        {
            self.resource_cache.options.skip_internal_diff_if_external_is_configured = false;

            let prep = self.resource_cache.prepare_diff()?;
            match prep.operation {
                Operation::InternalDiff { algorithm, change } => {
                    let input = change.patch_input();
                    let diff = gix_diff::blob::diff_with_slider_heuristics(algorithm, &input);
                    let mut err = None;
                    let mut lines = Vec::new();

                    for hunk in diff.hunks() {
                        if err.is_some() {
                            break;
                        }
                        let before = hunk.before;
                        let after = hunk.after;
                        lines.clear();
                        lines.extend(
                            input.before[before.start as usize..before.end as usize]
                                .iter()
                                .map(|&line| without_terminator(input.interner[line].as_bstr())),
                        );
                        let end_of_before = lines.len();
                        lines.extend(
                            input.after[after.start as usize..after.end as usize]
                                .iter()
                                .map(|&line| without_terminator(input.interner[line].as_bstr())),
                        );
                        let hunk_before = &lines[..end_of_before];
                        let hunk_after = &lines[end_of_before..];
                        if hunk_after.is_empty() {
                            err = process_hunk(lines::Change::Deletion { lines: hunk_before }).err();
                        } else if hunk_before.is_empty() {
                            err = process_hunk(lines::Change::Addition { lines: hunk_after }).err();
                        } else {
                            err = process_hunk(lines::Change::Modification {
                                lines_before: hunk_before,
                                lines_after: hunk_after,
                            })
                            .err();
                        }
                    }

                    if let Some(err) = err {
                        return Err(err);
                    }
                }
                Operation::ExternalCommand { .. } => {
                    unreachable!("we disabled that")
                }
                Operation::SourceOrDestinationIsBinary | Operation::NeitherExists => {}
            }
            Ok(prep)
        }

        /// Count the amount of removed and inserted lines efficiently.
        /// Histogram counts use the same slider postprocessing as [`Self::lines`].
        /// If one of the inputs is binary or both are missing, `None` will be returned.
        pub fn line_counts(&mut self) -> Result<Option<gix_diff::blob::DiffLineStats>> {
            self.resource_cache.options.skip_internal_diff_if_external_is_configured = false;

            let prep = self.resource_cache.prepare_diff()?;
            match prep.operation {
                Operation::InternalDiff { algorithm, change } => {
                    let input = change.patch_input();
                    let diff = if algorithm == gix_diff::blob::Algorithm::Histogram {
                        gix_diff::blob::diff_with_slider_heuristics(algorithm, &input)
                    } else {
                        gix_diff::blob::Diff::compute(algorithm, &input)
                    };
                    Ok(Some(gix_diff::blob::DiffLineStats {
                        removals: diff.count_removals(),
                        insertions: diff.count_additions(),
                        before: input.before.len(),
                        after: input.after.len(),
                    }))
                }
                Operation::ExternalCommand { .. } => {
                    unreachable!("we disabled that")
                }
                Operation::SourceOrDestinationIsBinary | Operation::NeitherExists => Ok(None),
            }
        }
    }
}

impl<'repo> Blob<'repo> {
    /// Return the owning repository.
    pub fn repo(&self) -> &'repo crate::Repository {
        self.repo
    }
}

/// Remove Lifetime
impl Blob<'_> {
    /// Create an owned instance of this object, copying our data in the process.
    pub fn detached(&self) -> ObjectDetached {
        ObjectDetached {
            id: self.id,
            kind: gix_object::Kind::Blob,
            data: self.data.clone(),
        }
    }

    /// Sever the connection to the `Repository` and turn this instance into a standalone object.
    pub fn detach(self) -> ObjectDetached {
        self.into()
    }

    /// Retrieve this instance's data, leaving its own data empty.
    ///
    /// This method works around the immovability of members of this type.
    pub fn take_data(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.data)
    }
}
